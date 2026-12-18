use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use serde::Serialize;

use crate::{
    domain::{
        links::{
            Backlink, DocumentHeading, DocumentMetadata, LinkKind, LinkResolutionStatus,
            LinkTargetKind, ResolvedLink,
        },
        path::MarkdownPath,
    },
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

pub fn router() -> Router<AppState> {
    Router::new().route("/{*path}", get(read_metadata))
}

async fn read_metadata(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
) -> Result<Json<MetadataResponse>, ApiError> {
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let scope = access.root.clone();
    let resolver = state.link_resolver.clone();
    let metadata =
        tokio::task::spawn_blocking(move || resolver.resolve_document(&path, scope.as_ref()))
            .await
            .map_err(|error| ApiError::task_failure(&error))?
            .map_err(ApiError::from_read)?;
    Ok(Json(MetadataResponse::from(metadata)))
}

#[derive(Debug, Serialize)]
struct MetadataResponse {
    path: String,
    title: String,
    tags: Vec<String>,
    headings: Vec<HeadingResponse>,
    links: Vec<LinkResponse>,
    backlinks: Vec<BacklinkResponse>,
}

#[derive(Debug, Serialize)]
struct HeadingResponse {
    level: u8,
    text: String,
    anchor: String,
    line: usize,
}

#[derive(Debug, Serialize)]
struct LinkResponse {
    kind: &'static str,
    raw: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor: Option<String>,
    label: String,
    target_kind: &'static str,
    status: &'static str,
    candidates: Vec<String>,
}

#[derive(Debug, Serialize)]
struct BacklinkResponse {
    path: String,
    title: String,
    raw: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor: Option<String>,
    ambiguous: bool,
}

impl From<DocumentMetadata> for MetadataResponse {
    fn from(meta: DocumentMetadata) -> Self {
        Self {
            path: meta.path.to_string(),
            title: meta.title,
            tags: meta.tags,
            headings: meta.headings.into_iter().map(Into::into).collect(),
            links: meta.links.into_iter().map(Into::into).collect(),
            backlinks: meta.backlinks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<DocumentHeading> for HeadingResponse {
    fn from(heading: DocumentHeading) -> Self {
        Self {
            level: heading.level,
            text: heading.text,
            anchor: heading.anchor,
            line: heading.line,
        }
    }
}

impl From<ResolvedLink> for LinkResponse {
    fn from(link: ResolvedLink) -> Self {
        let kind = match link.kind {
            LinkKind::Markdown => "markdown",
            LinkKind::MarkdownImage => "markdown_image",
            LinkKind::Wiki => "wiki",
            LinkKind::WikiEmbed => "wiki_embed",
        };
        let target_kind = match link.target_kind {
            LinkTargetKind::Note => "note",
            LinkTargetKind::Attachment => "attachment",
        };
        let status = match link.status {
            LinkResolutionStatus::Resolved => "resolved",
            LinkResolutionStatus::Ambiguous => "ambiguous",
            LinkResolutionStatus::Unresolved => "unresolved",
        };
        Self {
            kind,
            raw: link.raw,
            target: link.target,
            anchor: link.anchor,
            label: link.label,
            target_kind,
            status,
            candidates: link.candidates,
        }
    }
}

impl From<Backlink> for BacklinkResponse {
    fn from(backlink: Backlink) -> Self {
        Self {
            path: backlink.path,
            title: backlink.title,
            raw: backlink.raw,
            anchor: backlink.anchor,
            ambiguous: backlink.ambiguous,
        }
    }
}
