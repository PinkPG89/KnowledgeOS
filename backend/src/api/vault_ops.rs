use axum::{
    Json, Router,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::{
    domain::path::{CanonicalPath, MarkdownPath},
    infrastructure::vault_ops::{MoveResult, MovedKind, RestoreResult, TrashEntry, TrashResult},
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

const RFC3339_MILLISECONDS: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/directories", post(create_directory))
        .route("/move", post(move_entry))
        .route("/trash", get(list_trash))
        .route("/trash/restore", post(restore_trash))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateDirectoryRequest {
    path: String,
}

#[derive(Debug, Serialize)]
struct CreateDirectoryResponse {
    path: String,
}

async fn create_directory(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<CreateDirectoryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CreateDirectoryResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let Json(request) = body.map_err(|_| ApiError::invalid_vault_op_request())?;
    let path = CanonicalPath::parse(&request.path)?;
    if !access.includes_canonical(&path) {
        return Err(ApiError::web_access_denied());
    }
    let organizer = state.vault_organizer.clone();
    let created = tokio::task::spawn_blocking(move || organizer.create_directory(&path))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_vault_op)?;
    Ok((
        StatusCode::CREATED,
        Json(CreateDirectoryResponse {
            path: created.to_string(),
        }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveRequest {
    from: String,
    to: String,
}

#[derive(Debug, Serialize)]
struct MoveResponse {
    from: String,
    to: String,
    kind: &'static str,
    updated_links: Vec<UpdatedLinkResponse>,
}

#[derive(Debug, Serialize)]
struct UpdatedLinkResponse {
    path: String,
    rewrites: usize,
}

impl From<MoveResult> for MoveResponse {
    fn from(result: MoveResult) -> Self {
        Self {
            from: result.from,
            to: result.to,
            kind: match result.kind {
                MovedKind::File => "file",
                MovedKind::Directory => "directory",
            },
            updated_links: result
                .updated_links
                .into_iter()
                .map(|item| UpdatedLinkResponse {
                    path: item.path,
                    rewrites: item.rewrites,
                })
                .collect(),
        }
    }
}

async fn move_entry(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<MoveRequest>, JsonRejection>,
) -> Result<Json<MoveResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let Json(request) = body.map_err(|_| ApiError::invalid_vault_op_request())?;
    let from = CanonicalPath::parse(&request.from)?;
    let to = CanonicalPath::parse(&request.to)?;
    if !access.includes_canonical(&from) || !access.includes_canonical(&to) {
        return Err(ApiError::web_access_denied());
    }
    let scope = access.root.clone();
    let organizer = state.vault_organizer.clone();
    let moved =
        tokio::task::spawn_blocking(move || organizer.move_entry(&from, &to, scope.as_ref()))
            .await
            .map_err(|error| ApiError::task_failure(&error))?
            .map_err(ApiError::from_vault_op)?;
    Ok(Json(MoveResponse::from(moved)))
}

#[derive(Debug, Serialize)]
pub(super) struct TrashFileResponse {
    path: String,
    trashed_path: String,
}

impl From<TrashResult> for TrashFileResponse {
    fn from(result: TrashResult) -> Self {
        Self {
            path: result.path,
            trashed_path: result.trashed_path,
        }
    }
}

pub(super) async fn trash_file(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_path): Path<String>,
) -> Result<Json<TrashFileResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let path = MarkdownPath::parse(&raw_path)?;
    if !access.includes_file(&path) {
        return Err(ApiError::web_access_denied());
    }
    let organizer = state.vault_organizer.clone();
    let result = tokio::task::spawn_blocking(move || organizer.trash_file(&path))
        .await
        .map_err(|error| ApiError::task_failure(&error))?
        .map_err(ApiError::from_vault_op)?;
    Ok(Json(TrashFileResponse::from(result)))
}

#[derive(Debug, Serialize)]
struct TrashListResponse {
    entries: Vec<TrashEntryResponse>,
}

#[derive(Debug, Serialize)]
struct TrashEntryResponse {
    trashed_path: String,
    original_path: String,
    trashed_date: String,
    size: u64,
    modified_at: String,
}

impl TryFrom<TrashEntry> for TrashEntryResponse {
    type Error = ApiError;

    fn try_from(entry: TrashEntry) -> Result<Self, Self::Error> {
        let modified_at = OffsetDateTime::from(entry.modified_at)
            .format(RFC3339_MILLISECONDS)
            .map_err(|_| ApiError::internal())?;
        Ok(Self {
            trashed_path: entry.trashed_path,
            original_path: entry.original_path,
            trashed_date: entry.trashed_date,
            size: entry.size,
            modified_at,
        })
    }
}

async fn list_trash(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<TrashListResponse>, ApiError> {
    let scope = access.root.clone();
    let organizer = state.vault_organizer.clone();
    let entries = tokio::task::spawn_blocking(move || organizer.list_trash(scope.as_ref()))
        .await
        .map_err(|error| ApiError::task_failure(&error))?;
    let response_entries = entries
        .into_iter()
        .map(TrashEntryResponse::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(TrashListResponse {
        entries: response_entries,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreTrashRequest {
    trashed_path: String,
    #[serde(default)]
    target_path: Option<String>,
}

#[derive(Debug, Serialize)]
struct RestoreTrashResponse {
    trashed_path: String,
    restored_path: String,
}

impl From<RestoreResult> for RestoreTrashResponse {
    fn from(result: RestoreResult) -> Self {
        Self {
            trashed_path: result.trashed_path,
            restored_path: result.restored_path,
        }
    }
}

async fn restore_trash(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<RestoreTrashRequest>, JsonRejection>,
) -> Result<Json<RestoreTrashResponse>, ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let Json(request) = body.map_err(|_| ApiError::invalid_vault_op_request())?;
    let trashed_path = MarkdownPath::parse(&request.trashed_path)?;
    let target_override = request
        .target_path
        .as_deref()
        .map(MarkdownPath::parse)
        .transpose()?;
    let scope = access.root.clone();
    let organizer = state.vault_organizer.clone();
    let restored = tokio::task::spawn_blocking(move || {
        organizer.restore_trash(&trashed_path, target_override.as_ref(), scope.as_ref())
    })
    .await
    .map_err(|error| ApiError::task_failure(&error))?
    .map_err(ApiError::from_vault_op)?;
    Ok(Json(RestoreTrashResponse::from(restored)))
}
