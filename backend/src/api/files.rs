use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::{
    domain::{
        document::{MarkdownDocument, is_valid_sha256_hash},
        path::MarkdownPath,
    },
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

const RFC3339_MILLISECONDS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

pub fn router() -> Router<AppState> {
    Router::new().route(
        "/{*path}",
        get(read_file)
            .put(update_file)
            .delete(super::vault_ops::trash_file),
    )
}

#[derive(Debug, Deserialize)]
struct CreateFileRequest {
    path: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct UpdateFileRequest {
    content: String,
    base_hash: String,
}

pub(super) async fn create_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Body,
) -> Result<(StatusCode, Json<FileResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let maximum = state.config.max_markdown_bytes;
    let request: CreateFileRequest = parse_json_body(body, maximum).await?;
    let path = MarkdownPath::parse(&request.path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let writer = state.markdown_writer.clone();

    let document = tokio::task::spawn_blocking(move || writer.create(&path, request.content))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_write)?;

    Ok((StatusCode::CREATED, Json(FileResponse::try_from(document)?)))
}

async fn update_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
    body: Body,
) -> Result<Json<FileResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let maximum = state.config.max_markdown_bytes;
    let request: UpdateFileRequest = parse_json_body(body, maximum).await?;
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    if !is_valid_sha256_hash(&request.base_hash) {
        return Err(ApiError::invalid_base_hash());
    }
    let writer = state.markdown_writer.clone();

    let document = tokio::task::spawn_blocking(move || {
        writer.update(&path, request.content, &request.base_hash)
    })
    .await
    .map_err(|error| ApiError::task_failure(&error))?
    .map_err(ApiError::from_update)?;

    Ok(Json(FileResponse::try_from(document)?))
}

/// JSON 이스케이프 최악 배수(6x) + 64 KiB 헤더 여유로 요청 본문 버퍼 상한을 제한합니다.
async fn parse_json_body<T: DeserializeOwned>(body: Body, maximum: u64) -> Result<T, ApiError> {
    let body_limit = usize::try_from(maximum)
        .unwrap_or(usize::MAX)
        .saturating_mul(6)
        .saturating_add(64 * 1024);
    let bytes = to_bytes(body, body_limit)
        .await
        .map_err(|error| ApiError::request_too_large(&error, maximum))?;
    serde_json::from_slice(&bytes).map_err(|error| ApiError::invalid_request(&error))
}

async fn read_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
) -> Result<Json<FileResponse>, ApiError> {
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let reader = state.markdown_reader.clone();

    let document = tokio::task::spawn_blocking(move || reader.read(&path))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_read)?;

    Ok(Json(FileResponse::try_from(document)?))
}

#[derive(Debug, Serialize)]
pub(crate) struct FileResponse {
    path: String,
    content: String,
    hash: String,
    size: u64,
    modified_at: String,
}

impl TryFrom<MarkdownDocument> for FileResponse {
    type Error = ApiError;

    fn try_from(document: MarkdownDocument) -> Result<Self, Self::Error> {
        let modified_at = OffsetDateTime::from(document.modified_at)
            .format(RFC3339_MILLISECONDS)
            .map_err(|error| {
                tracing::error!(%error, "failed to format Markdown modified time");
                ApiError::internal()
            })?;

        Ok(Self {
            path: document.path.to_string(),
            content: document.content,
            hash: document.hash,
            size: document.size,
            modified_at,
        })
    }
}
