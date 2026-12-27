use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use serde::{Deserialize, Serialize};

use crate::{
    application::memory_governance::{govern_search_hit, mask_inline_credentials},
    domain::{path::MarkdownPath, search::SearchQuery},
    state::AppState,
};

use super::{error::ApiError, files::FileResponse, web_session::AuthenticatedWebRequest};

const DEFAULT_CITATION_LIMIT: u32 = 5;
const MAX_CITATION_LIMIT: u32 = 10;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ai/drafts", post(create_grounded_draft))
        .route("/ai/drafts/accept", post(accept_draft))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GroundedDraftRequest {
    query: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Debug, Serialize)]
struct CitationResponse {
    source_kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    object_id: Option<String>,
    title: String,
    snippet: String,
    hash: String,
}

#[derive(Debug, Serialize)]
struct GroundedDraftResponse {
    query: String,
    title: String,
    citations: Vec<CitationResponse>,
    draft_markdown: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptDraftRequest {
    path: String,
    content: String,
    #[serde(default)]
    citations: Vec<String>,
}

async fn create_grounded_draft(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<GroundedDraftRequest>, JsonRejection>,
) -> Result<Json<GroundedDraftResponse>, ApiError> {
    let Json(request) = body.map_err(|_| ApiError::invalid_search_query())?;
    let query_text = request.query.trim().to_owned();
    if query_text.is_empty() || query_text.len() > 512 {
        return Err(ApiError::invalid_search_query());
    }
    let limit = request
        .limit
        .unwrap_or(DEFAULT_CITATION_LIMIT)
        .clamp(1, MAX_CITATION_LIMIT);
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map_or_else(|| format!("{query_text} 정리 초안"), str::to_owned);

    if state.search_index.is_none() {
        return Err(ApiError::search_unavailable());
    }
    let state_for_search = state.clone();
    let reader = state.markdown_reader.clone();
    let object_storage = state.object_storage.clone();
    let scope = access.root.clone();
    let query_for_search = query_text.clone();

    let citations = tokio::task::spawn_blocking(move || {
        let search_query = SearchQuery {
            text: query_for_search.clone(),
            path_prefix: None,
            limit,
        };
        let hits = state_for_search.search_scoped_fresh(&search_query, scope.as_ref())?;
        let mut citations = Vec::new();
        for hit in hits {
            if let Ok(doc) = reader.read(&hit.path) {
                let (safe_title, safe_snippet, _) =
                    govern_search_hit(Some(&doc.content), &hit.title, &hit.snippet);
                citations.push(CitationResponse {
                    source_kind: "markdown",
                    path: Some(hit.path.to_string()),
                    object_id: None,
                    title: safe_title,
                    snippet: safe_snippet,
                    hash: doc.hash,
                });
            }
        }

        if let Some(storage) = object_storage
            && let Ok(objects) = storage.list_objects(scope.as_ref())
        {
            let needle = query_for_search.to_lowercase();
            for obj in objects {
                let matched = obj.title.to_lowercase().contains(&needle)
                    || obj
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase().contains(&needle));
                if matched {
                    let (safe_title, _) = mask_inline_credentials(&obj.title);
                    citations.push(CitationResponse {
                        source_kind: "ink_object",
                        path: None,
                        object_id: Some(obj.object_id.to_string()),
                        title: safe_title,
                        snippet: format!(
                            "Ink Object rev {} ({} bytes)",
                            obj.revision, obj.original_size_bytes
                        ),
                        hash: obj.manifest_hash,
                    });
                }
            }
        }
        Ok::<_, crate::infrastructure::search_index::SearchIndexError>(citations)
    })
    .await
    .map_err(|error| ApiError::task_failure(&error))?
    .map_err(|error| ApiError::from_search(&error))?;

    let draft_markdown = build_grounded_markdown(&title, &query_text, &citations);
    Ok(Json(GroundedDraftResponse {
        query: query_text,
        title,
        citations,
        draft_markdown,
    }))
}

async fn accept_draft(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<AcceptDraftRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<FileResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let Json(request) = body.map_err(|_| ApiError::invalid_vault_op_request())?;
    let path = MarkdownPath::parse(&request.path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    for cited in &request.citations {
        let cited_path = MarkdownPath::parse(cited)?;
        if !access.includes_file(&cited_path) {
            return Err(ApiError::web_access_denied());
        }
    }

    let writer = state.markdown_writer.clone();
    let document = tokio::task::spawn_blocking(move || writer.create(&path, request.content))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_write)?;

    Ok((StatusCode::CREATED, Json(FileResponse::try_from(document)?)))
}

fn build_grounded_markdown(title: &str, query: &str, citations: &[CitationResponse]) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(out, "---");
    let _ = writeln!(out, "title: {}", yaml_quote(title));
    let _ = writeln!(out, "status: draft");
    let _ = writeln!(out, "ai_grounded: true");
    let _ = writeln!(out, "query: {}", yaml_quote(query));
    if !citations.is_empty() {
        let _ = writeln!(out, "citations:");
        for citation in citations {
            let ref_id = citation
                .path
                .as_deref()
                .or(citation.object_id.as_deref())
                .unwrap_or(&citation.title);
            let _ = writeln!(out, "  - {}", yaml_quote(ref_id));
        }
    }
    let _ = writeln!(out, "---\n");
    let _ = writeln!(out, "# {title}\n");
    let _ = writeln!(out, "## 근거 요약\n");
    if citations.is_empty() {
        let _ = writeln!(
            out,
            "허용된 범위에서 '{query}'와 일치하는 원본 근거를 찾지 못했습니다.\n"
        );
    } else {
        for (idx, citation) in citations.iter().enumerate() {
            let short_hash: String = citation.hash.chars().take(19).collect();
            if let Some(path) = &citation.path {
                let stem = path.strip_suffix(".md").unwrap_or(path);
                let _ = writeln!(
                    out,
                    "{}. [[{stem}|{}]] (`{path}`, `{short_hash}…`): {}",
                    idx + 1,
                    citation.title,
                    citation.snippet
                );
            } else if let Some(object_id) = &citation.object_id {
                let _ = writeln!(
                    out,
                    "{}. Ink Object **{}** (`{object_id}`, `{short_hash}…`): {}",
                    idx + 1,
                    citation.title,
                    citation.snippet
                );
            }
        }
        out.push('\n');
    }
    let _ = writeln!(out, "## 채택 메모\n");
    let _ = writeln!(out, "- 검토 후 필요한 결정 사항을 정리하고 저장합니다.");
    out
}

fn yaml_quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}
