use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};

use crate::{domain::path::AttachmentPath, state::AppState};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

const SHA256_HEADER: HeaderName = HeaderName::from_static("x-content-sha256");

pub fn router() -> Router<AppState> {
    Router::new().route("/{*path}", get(read_attachment))
}

async fn read_attachment(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
) -> Result<Response, ApiError> {
    let path = AttachmentPath::parse(&raw_path)?;
    if !access.includes_canonical(path.as_canonical()) {
        return Err(ApiError::web_access_denied());
    }
    let reader = state.attachment_reader.clone();
    let payload = tokio::task::spawn_blocking(move || reader.read(&path))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_attachment_read)?;

    let etag = HeaderValue::from_str(&format!("\"{}\"", payload.hash))
        .map_err(|_| ApiError::internal())?;
    let sha256 = HeaderValue::from_str(&payload.hash).map_err(|_| ApiError::internal())?;

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static(payload.kind.content_type()),
        )
        .header(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("inline"),
        )
        .header(header::ETAG, etag)
        .header(SHA256_HEADER, sha256)
        .header(header::CONTENT_LENGTH, payload.size)
        .body(Body::from(payload.bytes))
        .map_err(|error| {
            tracing::error!(%error, "failed to build attachment HTTP response");
            ApiError::internal()
        })
}
