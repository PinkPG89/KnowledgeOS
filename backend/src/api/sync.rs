use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::Response,
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};

use crate::{
    application::web_access::{Role, WebAccess},
    domain::{
        knowledge_object::identity::{BlobId, ObjectId},
        path::MarkdownPath,
        sync::{
            DeviceId, EntityId, EntityKind, LogGenerationId, OperationId, SyncOperationPayload,
            SyncOperationReceipt,
        },
    },
    infrastructure::{
        index_sync::SearchIndexSynchronizer,
        markdown::MarkdownReader,
        sync_store::{ChangesPage, SnapshotPage},
        vault::VaultRoot,
    },
    state::AppState,
};

use super::{error::ApiError, sync_local, web_session::AuthenticatedWebRequest};

const DEFAULT_PAGE_LIMIT: usize = 100;
const BLOB_UPLOAD_BODY_LIMIT: usize = 26 * 1024 * 1024;

pub fn router(enable_local_sync_api: bool) -> Router<AppState> {
    let router = Router::new()
        .route("/sync/v1/devices", post(register_device))
        .route("/sync/v1/devices/{device_id}", delete(revoke_device))
        .route("/sync/v1/snapshot", get(get_snapshot))
        .route("/sync/v1/changes", get(get_changes))
        .route("/sync/v1/operations", post(submit_operation))
        .route(
            "/sync/v1/blobs",
            post(upload_blob).layer(DefaultBodyLimit::max(BLOB_UPLOAD_BODY_LIMIT)),
        )
        .route("/sync/v1/blobs/{blob_id}", get(get_blob))
        .route("/sync/v1/objects/{object_id}", get(get_sync_object));
    if enable_local_sync_api {
        router.merge(sync_local::router())
    } else {
        router
    }
}

struct AuthenticatedSyncDevice {
    device_id: DeviceId,
    access: WebAccess,
}

const DEVICE_ID_HEADER: &str = "x-knowledgeos-device-id";

impl FromRequestParts<AppState> for AuthenticatedSyncDevice {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let store = state
            .sync_store
            .clone()
            .ok_or_else(ApiError::sync_store_unavailable)?;

        if let Some(raw_auth) = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
        {
            let token = raw_auth
                .strip_prefix("Bearer ")
                .or_else(|| raw_auth.strip_prefix("bearer "))
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(ApiError::sync_device_unauthorized)?
                .to_owned();

            let device = tokio::task::spawn_blocking(move || store.authenticate_device(&token))
                .await
                .map_err(|err| ApiError::task_failure(&err))?
                .map_err(ApiError::from_sync_store)?;

            let access = state
                .current_web_accounts()
                .await
                .resolve_access(&device.account_id)
                .ok_or_else(ApiError::sync_device_unauthorized)?;

            return Ok(Self {
                device_id: device.device_id,
                access,
            });
        }

        // 브라우저 PWA용 HttpOnly 웹 세션 쿠키 + X-KnowledgeOS-Device-Id 인증 경로
        if let Some(raw_device_id) = parts
            .headers
            .get(DEVICE_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let device_id =
                DeviceId::parse(raw_device_id).map_err(|_| ApiError::sync_device_unauthorized())?;
            let AuthenticatedWebRequest(access) =
                AuthenticatedWebRequest::from_request_parts(parts, state).await?;
            let account_id = access.id.clone();
            let device = tokio::task::spawn_blocking(move || {
                store.authenticate_session_device(&account_id, device_id)
            })
            .await
            .map_err(|err| ApiError::task_failure(&err))?
            .map_err(ApiError::from_sync_store)?;
            return Ok(Self {
                device_id: device.device_id,
                access,
            });
        }

        Err(ApiError::sync_device_unauthorized())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterDeviceBody {
    device_name: String,
}

#[derive(Serialize)]
struct RegisterDeviceResponse {
    sync_vault_id: String,
    log_generation: String,
    device_id: String,
    device_token: String,
    account_id: String,
    device_name: String,
    role: Role,
    scope_root: String,
}

async fn register_device(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<RegisterDeviceBody>, JsonRejection>,
) -> Result<(StatusCode, Json<RegisterDeviceResponse>), ApiError> {
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    let account_id = access.id.clone();
    let registered = tokio::task::spawn_blocking(move || {
        store.register_device(&account_id, &payload.device_name)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;

    Ok((
        StatusCode::CREATED,
        Json(RegisterDeviceResponse {
            sync_vault_id: registered.sync_vault_id.to_string(),
            log_generation: registered.log_generation.to_string(),
            device_id: registered.device_id.to_string(),
            device_token: registered.device_token.as_str().to_owned(),
            account_id: registered.account_id,
            device_name: registered.device_name,
            role: access.role,
            scope_root: access.root.map_or_else(String::new, |p| p.to_string()),
        }),
    ))
}

async fn revoke_device(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_device_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let device_id =
        DeviceId::parse(&raw_device_id).map_err(|_| ApiError::invalid_sync_request())?;
    let account_id = access.id;
    tokio::task::spawn_blocking(move || store.revoke_device(&account_id, device_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_sync_store)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct SnapshotQuery {
    #[serde(default)]
    after_entity_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn get_snapshot(
    AuthenticatedSyncDevice { access, .. }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    Query(query): Query<SnapshotQuery>,
) -> Result<Json<SnapshotPage>, ApiError> {
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let after_entity_id = query
        .after_entity_id
        .as_deref()
        .map(EntityId::parse)
        .transpose()
        .map_err(|_| ApiError::invalid_sync_request())?;
    let limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    let vault = state.vault.clone();
    let max_markdown_bytes = state.config.max_markdown_bytes;
    let max_attachment_bytes = state.config.max_attachment_bytes;
    let object_storage = state.object_storage.clone();
    let scope = access.root.clone();

    let page = tokio::task::spawn_blocking(move || {
        store.reconcile_vault_to_log(&vault, max_markdown_bytes, max_attachment_bytes)?;
        if let Some(storage) = object_storage.as_deref() {
            store.reconcile_objects_to_log(storage)?;
        }
        store.snapshot(scope.as_ref(), after_entity_id, limit)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(page))
}

#[derive(Debug, Deserialize)]
struct ChangesQuery {
    #[serde(default)]
    cursor: u64,
    #[serde(default)]
    log_generation: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn get_changes(
    AuthenticatedSyncDevice { access, .. }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    Query(query): Query<ChangesQuery>,
) -> Result<Json<ChangesPage>, ApiError> {
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let expected_generation = query
        .log_generation
        .as_deref()
        .map(LogGenerationId::parse)
        .transpose()
        .map_err(|_| ApiError::invalid_sync_request())?;
    let limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    let vault = state.vault.clone();
    let max_markdown_bytes = state.config.max_markdown_bytes;
    let max_attachment_bytes = state.config.max_attachment_bytes;
    let object_storage = state.object_storage.clone();
    let scope = access.root.clone();

    let page = tokio::task::spawn_blocking(move || {
        store.reconcile_vault_to_log(&vault, max_markdown_bytes, max_attachment_bytes)?;
        if let Some(storage) = object_storage.as_deref() {
            store.reconcile_objects_to_log(storage)?;
        }
        store.changes(scope.as_ref(), query.cursor, expected_generation, limit)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(page))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitOperationBody {
    operation_id: String,
    operation: SyncOperationPayload,
}

async fn submit_operation(
    AuthenticatedSyncDevice { device_id, access }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    body: Result<Json<SubmitOperationBody>, JsonRejection>,
) -> Result<(StatusCode, Json<SyncOperationReceipt>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    let operation_id =
        OperationId::parse(&payload.operation_id).map_err(|_| ApiError::invalid_sync_request())?;
    let vault = state.vault.clone();
    let max_markdown_bytes = state.config.max_markdown_bytes;
    let max_attachment_bytes = state.config.max_attachment_bytes;
    let object_storage = state.object_storage.clone();
    let account_id = access.id.clone();
    let scope = access.root.clone();
    let search_index = state.search_index.clone();

    let receipt = tokio::task::spawn_blocking(move || {
        store.reconcile_vault_to_log(&vault, max_markdown_bytes, max_attachment_bytes)?;
        if let Some(storage) = object_storage.as_deref() {
            store.reconcile_objects_to_log(storage)?;
        }
        let receipt = store.apply_operation(
            &vault,
            object_storage.as_ref(),
            max_markdown_bytes,
            max_attachment_bytes,
            &account_id,
            device_id,
            scope.as_ref(),
            operation_id,
            &payload.operation,
        )?;
        if !receipt.replayed
            && let Some(index) = search_index
        {
            update_search_index_for_operation(
                &vault,
                max_markdown_bytes,
                index,
                &payload.operation,
                &receipt,
            );
        }
        Ok(receipt)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;

    let status = if receipt.replayed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(receipt)))
}

fn update_search_index_for_operation(
    vault: &VaultRoot,
    max_markdown_bytes: u64,
    index: crate::infrastructure::search_index::SearchIndex,
    operation: &SyncOperationPayload,
    receipt: &SyncOperationReceipt,
) {
    let sync = SearchIndexSynchronizer::new(vault.clone(), max_markdown_bytes, index);
    if receipt.kind == EntityKind::Folder
        || matches!(operation, SyncOperationPayload::MoveWithLinks { .. })
    {
        let _ = sync.reconcile();
        return;
    }
    if receipt.kind != EntityKind::Markdown {
        return;
    }
    let reader = MarkdownReader::new(vault.clone(), max_markdown_bytes);
    if let SyncOperationPayload::Move { from_path, .. } = operation
        && let Ok(old_md) = MarkdownPath::parse(from_path)
    {
        let _ = sync.delete_path(&old_md);
    }
    if let Ok(md_path) = MarkdownPath::parse(&receipt.path) {
        if receipt.deleted {
            let _ = sync.delete_path(&md_path);
        } else if let Ok(doc) = reader.read(&md_path) {
            let _ = sync.upsert_document(&doc);
        }
    }
}

#[derive(Debug, Deserialize)]
struct BlobQuery {
    entity_id: String,
}

async fn get_blob(
    AuthenticatedSyncDevice { access, .. }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    Path(raw_blob_id): Path<String>,
    Query(query): Query<BlobQuery>,
) -> Result<Response, ApiError> {
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let blob_id = BlobId::parse(&raw_blob_id).map_err(|_| ApiError::invalid_sync_request())?;
    let entity_id =
        EntityId::parse(&query.entity_id).map_err(|_| ApiError::invalid_sync_request())?;
    let scope = access.root.clone();

    let bytes = tokio::task::spawn_blocking(move || {
        store.read_scoped_blob(scope.as_ref(), entity_id, blob_id)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;

    let etag =
        HeaderValue::from_str(&format!("\"{blob_id}\"")).map_err(|_| ApiError::internal())?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ETAG, etag)
        .body(Body::from(bytes))
        .map_err(|_| ApiError::internal())
}

#[derive(Serialize)]
struct UploadBlobResponse {
    blob_id: String,
    size_bytes: u64,
}

async fn upload_blob(
    AuthenticatedSyncDevice { access, .. }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<(StatusCode, Json<UploadBlobResponse>), ApiError> {
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let expected_sha256 = headers
        .get("x-content-sha256")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let max_bytes = state.config.max_attachment_bytes;

    let (blob_id, size_bytes) = tokio::task::spawn_blocking(move || {
        store.store_uploaded_blob(expected_sha256.as_deref(), max_bytes, &bytes)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;

    Ok((
        StatusCode::CREATED,
        Json(UploadBlobResponse {
            blob_id: blob_id.to_string(),
            size_bytes,
        }),
    ))
}

#[derive(Serialize)]
struct SyncObjectResponse {
    object_id: String,
    revision: u64,
    title: String,
    tags: Vec<String>,
    scope_root: String,
    manifest_hash: String,
    original_blob_id: String,
    original_size_bytes: u64,
    ink_document: Option<serde_json::Value>,
}

async fn get_sync_object(
    AuthenticatedSyncDevice { access, .. }: AuthenticatedSyncDevice,
    State(state): State<AppState>,
    Path(raw_object_id): Path<String>,
) -> Result<Json<SyncObjectResponse>, ApiError> {
    let storage = state
        .object_storage
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let object_id =
        ObjectId::parse(&raw_object_id).map_err(|_| ApiError::invalid_sync_request())?;
    let scope = access.root.clone();

    let detail = tokio::task::spawn_blocking(move || storage.get_object(object_id, scope.as_ref()))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_object_storage)?;
    let ink_document = detail
        .ink_document
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ApiError::internal())?;

    Ok(Json(SyncObjectResponse {
        object_id: detail.summary.object_id.to_string(),
        revision: detail.summary.revision,
        title: detail.summary.title,
        tags: detail.summary.tags,
        scope_root: detail.summary.scope_root,
        manifest_hash: detail.summary.manifest_hash,
        original_blob_id: detail.summary.original_blob_id,
        original_size_bytes: detail.summary.original_size_bytes,
        ink_document,
    }))
}
