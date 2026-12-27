use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::{
    application::web_access::WebAccess,
    domain::{
        path::CanonicalPath,
        sync::{
            EntityId, LogGenerationId, OperationId, SyncChangeEvent, SyncEntityRecord,
            SyncOperationReceipt, SyncVaultId,
        },
    },
    infrastructure::{
        index_sync::SearchIndexSynchronizer,
        sync_store::{ConflictResolution, LocalConflictRecord, LocalOutboxEntry, LocalSyncCursor},
    },
    state::AppState,
};

use super::{error::ApiError, web_session::AuthenticatedWebRequest};

const LOCAL_SYNC_BODY_LIMIT: usize = 32 * 1024 * 1024;

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/sync/v1/local/status", get(local_status))
        .route("/sync/v1/local/scan-outbox", post(scan_outbox))
        .route(
            "/sync/v1/local/apply-snapshot",
            post(apply_snapshot).layer(DefaultBodyLimit::max(LOCAL_SYNC_BODY_LIMIT)),
        )
        .route(
            "/sync/v1/local/apply-changes",
            post(apply_changes).layer(DefaultBodyLimit::max(LOCAL_SYNC_BODY_LIMIT)),
        )
        .route("/sync/v1/local/record-receipt", post(record_receipt))
        .route("/sync/v1/local/record-conflict", post(record_conflict))
        .route("/sync/v1/local/reset-cursor", post(reset_cursor))
        .route(
            "/sync/v1/local/conflicts/{entity_id}/resolve",
            post(resolve_conflict),
        )
}

#[derive(Serialize)]
struct LocalSyncStatusResponse {
    cursor: Option<LocalSyncCursor>,
    pending_outbox_count: usize,
    unresolved_conflicts_count: usize,
    conflicts: Vec<LocalConflictRecord>,
}

fn ensure_local_sync_enabled(state: &AppState) -> Result<(), ApiError> {
    if state.config.enable_local_sync_api {
        Ok(())
    } else {
        Err(ApiError::web_access_denied())
    }
}

fn ensure_path_in_scope(access: &WebAccess, raw_path: &str) -> Result<(), ApiError> {
    let canonical = CanonicalPath::parse(raw_path).map_err(|_| ApiError::invalid_sync_request())?;
    if access.includes_canonical(&canonical) {
        Ok(())
    } else {
        Err(ApiError::web_access_denied())
    }
}

fn path_in_scope(access: &WebAccess, raw_path: &str) -> bool {
    CanonicalPath::parse(raw_path).is_ok_and(|path| access.includes_canonical(&path))
}

async fn local_status(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<LocalSyncStatusResponse>, ApiError> {
    ensure_local_sync_enabled(&state)?;
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let resp = tokio::task::spawn_blocking(move || {
        let cursor = store.load_local_cursor()?;
        let outbox_count = store
            .list_local_outbox()?
            .into_iter()
            .filter(|entry| {
                entry
                    .payload
                    .primary_path()
                    .is_none_or(|path| path_in_scope(&access, path))
            })
            .count();
        let conflicts: Vec<LocalConflictRecord> = store
            .list_local_conflicts()?
            .into_iter()
            .filter(|c| !c.resolved && path_in_scope(&access, &c.path))
            .collect();
        Ok::<_, crate::infrastructure::sync_store::SyncStoreError>(LocalSyncStatusResponse {
            cursor,
            pending_outbox_count: outbox_count,
            unresolved_conflicts_count: conflicts.len(),
            conflicts,
        })
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(resp))
}

#[derive(Serialize)]
struct ScanOutboxResponse {
    entries: Vec<LocalOutboxEntry>,
}

async fn scan_outbox(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<ScanOutboxResponse>, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() || access.root.is_some() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let vault = state.vault.clone();
    let max_bytes = state.config.max_markdown_bytes;

    let entries = tokio::task::spawn_blocking(move || {
        let _ = store.scan_local_disk_into_outbox(&vault, max_bytes)?;
        store.list_local_outbox()
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(ScanOutboxResponse { entries }))
}

const fn default_commit_cursor() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplySnapshotBody {
    sync_vault_id: SyncVaultId,
    log_generation: LogGenerationId,
    snapshot_cursor: u64,
    entities: Vec<SyncEntityRecord>,
    #[serde(default)]
    contents: HashMap<EntityId, String>,
    #[serde(default = "default_commit_cursor")]
    commit_cursor: bool,
}

async fn apply_snapshot(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<ApplySnapshotBody>, JsonRejection>,
) -> Result<Json<ApplyChangesResponse>, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    for entity in &payload.entities {
        ensure_path_in_scope(&access, &entity.path)?;
    }
    let vault = state.vault.clone();
    let max_bytes = state.config.max_markdown_bytes;
    let search_index = state.search_index.clone();

    let conflicts_recorded = tokio::task::spawn_blocking(move || {
        let conflicts = store.apply_snapshot_page_to_local(
            &vault,
            payload.sync_vault_id,
            payload.log_generation,
            payload.snapshot_cursor,
            &payload.entities,
            payload.commit_cursor,
            |entity| {
                payload
                    .contents
                    .get(&entity.entity_id)
                    .cloned()
                    .ok_or_else(|| {
                        crate::infrastructure::sync_store::SyncStoreError::Integrity(format!(
                            "missing snapshot content for {}",
                            entity.entity_id
                        ))
                    })
            },
        )?;
        if payload.commit_cursor
            && let Some(index) = search_index
        {
            let sync = SearchIndexSynchronizer::new(vault, max_bytes, index);
            let _ = sync.reconcile();
        }
        Ok::<_, crate::infrastructure::sync_store::SyncStoreError>(conflicts)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(ApplyChangesResponse { conflicts_recorded }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyChangesBody {
    sync_vault_id: SyncVaultId,
    log_generation: LogGenerationId,
    next_cursor: u64,
    events: Vec<SyncChangeEvent>,
    #[serde(default)]
    contents: HashMap<u64, String>,
}

#[derive(Serialize)]
struct ApplyChangesResponse {
    conflicts_recorded: usize,
}

async fn apply_changes(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<ApplyChangesBody>, JsonRejection>,
) -> Result<Json<ApplyChangesResponse>, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    for event in &payload.events {
        ensure_path_in_scope(&access, &event.path)?;
    }
    let vault = state.vault.clone();
    let max_bytes = state.config.max_markdown_bytes;
    let search_index = state.search_index.clone();

    let conflicts_recorded = tokio::task::spawn_blocking(move || {
        let conflicts = store.apply_remote_events_to_local(
            &vault,
            payload.sync_vault_id,
            payload.log_generation,
            payload.next_cursor,
            &payload.events,
            |event| {
                payload.contents.get(&event.seq).cloned().ok_or_else(|| {
                    crate::infrastructure::sync_store::SyncStoreError::Integrity(format!(
                        "missing change content for seq {}",
                        event.seq
                    ))
                })
            },
        )?;
        if let Some(index) = search_index {
            let sync = SearchIndexSynchronizer::new(vault.clone(), max_bytes, index);
            let reader = crate::infrastructure::markdown::MarkdownReader::new(vault, max_bytes);
            for event in &payload.events {
                if event.kind != crate::domain::sync::EntityKind::Markdown {
                    continue;
                }
                if let Ok(md_path) = crate::domain::path::MarkdownPath::parse(&event.path) {
                    if event.deleted {
                        let _ = sync.delete_path(&md_path);
                    } else if let Ok(doc) = reader.read(&md_path) {
                        let _ = sync.upsert_document(&doc);
                    }
                }
            }
        }
        Ok::<_, crate::infrastructure::sync_store::SyncStoreError>(conflicts)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(ApplyChangesResponse { conflicts_recorded }))
}

async fn record_receipt(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<SyncOperationReceipt>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(receipt) = body.map_err(|_| ApiError::invalid_sync_request())?;
    ensure_path_in_scope(&access, &receipt.path)?;
    tokio::task::spawn_blocking(move || store.record_push_receipt(&receipt))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_sync_store)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordConflictBody {
    operation_id: OperationId,
    entity_id: EntityId,
    path: String,
    reason: String,
    #[serde(default)]
    local_content: Option<String>,
    #[serde(default)]
    server_revision: Option<u64>,
    #[serde(default)]
    server_hash: Option<String>,
    #[serde(default)]
    server_content: Option<String>,
}

async fn record_conflict(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<RecordConflictBody>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    ensure_path_in_scope(&access, &payload.path)?;
    tokio::task::spawn_blocking(move || {
        store.record_push_conflict(
            payload.operation_id,
            payload.entity_id,
            &payload.path,
            &payload.reason,
            payload.local_content.as_deref(),
            payload.server_revision,
            payload.server_hash.as_deref(),
            payload.server_content.as_deref(),
        )
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_cursor(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() || access.root.is_some() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    tokio::task::spawn_blocking(move || store.reset_local_cursor_for_resnapshot())
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_sync_store)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveConflictBody {
    resolution: ConflictResolution,
}

async fn resolve_conflict(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(raw_entity_id): Path<String>,
    body: Result<Json<ResolveConflictBody>, JsonRejection>,
) -> Result<Json<LocalConflictRecord>, ApiError> {
    ensure_local_sync_enabled(&state)?;
    if !access.can_edit() {
        return Err(ApiError::web_access_denied());
    }
    let store = state
        .sync_store
        .clone()
        .ok_or_else(ApiError::sync_store_unavailable)?;
    let entity_id =
        EntityId::parse(&raw_entity_id).map_err(|_| ApiError::invalid_sync_request())?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_sync_request())?;
    let vault = state.vault.clone();
    let max_bytes = state.config.max_markdown_bytes;
    let search_index = state.search_index.clone();

    let resolved = tokio::task::spawn_blocking(move || {
        let conflicts = store.list_local_conflicts()?;
        if let Some(target) = conflicts
            .iter()
            .find(|item| !item.resolved && item.entity_id == entity_id)
            && !path_in_scope(&access, &target.path)
        {
            return Err(crate::infrastructure::sync_store::SyncStoreError::Forbidden);
        }
        let record = store.resolve_local_conflict(&vault, entity_id, payload.resolution)?;
        if let Some(index) = search_index {
            let sync = SearchIndexSynchronizer::new(vault.clone(), max_bytes, index);
            if let Ok(md_path) = crate::domain::path::MarkdownPath::parse(&record.path) {
                let reader = crate::infrastructure::markdown::MarkdownReader::new(vault, max_bytes);
                if let Ok(doc) = reader.read(&md_path) {
                    let _ = sync.upsert_document(&doc);
                } else {
                    let _ = sync.delete_path(&md_path);
                }
            }
        }
        Ok::<_, crate::infrastructure::sync_store::SyncStoreError>(record)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_sync_store)?;
    Ok(Json(resolved))
}
