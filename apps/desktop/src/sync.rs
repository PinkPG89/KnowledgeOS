use std::{collections::HashMap, time::Duration};

use http_body_util::Full;
use hyper::{Method, StatusCode, body::Bytes, header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use zeroize::Zeroizing;

use crate::api::{Api, Error, endpoint, exchange_raw_with_timeout, request};

/// 벌크 동기화 요청(`snapshot`, `apply-snapshot`, `changes`, `apply-changes`, `scan-outbox`)은
/// 최대 100건/16 MiB 원자 파일 쓰기·SQLite 커밋·Tantivy 색인 정합을 단일 HTTP 호출에서 수행하므로
/// 단건 UI 요청(5초)과 분리된 타임아웃을 적용합니다.
const SYNC_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub(crate) struct SyncConnection {
    pub remote_address: Url,
    pub device_token: Zeroizing<String>,
    pub device_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct SyncConflictItem {
    pub entity_id: String,
    pub path: String,
    pub reason: String,
    #[serde(default)]
    pub local_content: Option<String>,
    #[serde(default)]
    pub server_revision: Option<u64>,
    #[serde(default)]
    pub server_content: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncStatusSnapshot {
    pub connected_address: Option<String>,
    pub device_name: Option<String>,
    pub last_seq: Option<u64>,
    pub pending_outbox: usize,
    pub conflicts: Vec<SyncConflictItem>,
    pub last_summary: Option<String>,
    pub auth_expired: bool,
}

#[derive(Deserialize)]
struct RegisterDeviceResponse {
    device_token: String,
    device_name: String,
}

#[derive(Deserialize)]
struct LocalCursor {
    log_generation: String,
    last_seq: u64,
}

#[derive(Deserialize)]
struct LocalStatusResponse {
    cursor: Option<LocalCursor>,
    pending_outbox_count: usize,
    conflicts: Vec<SyncConflictItem>,
}

/// 로컬 `apply-snapshot`/`apply-changes` 32 MiB 요청 본문 한도 대비 안전한 JSON 청크 상한입니다.
const LOCAL_SYNC_CHUNK_TARGET_BYTES: usize = 16 * 1024 * 1024;
const MAX_SNAPSHOT_GENERATION_RETRIES: usize = 3;

#[derive(Deserialize)]
struct SnapshotPage {
    sync_vault_id: String,
    log_generation: String,
    snapshot_cursor: u64,
    entities: Vec<SyncEntity>,
    #[serde(default)]
    next_after_entity_id: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SyncEntity {
    entity_id: String,
    kind: String,
    path: String,
    revision: u64,
    #[serde(default)]
    content_hash: Option<String>,
    size_bytes: u64,
    deleted: bool,
    #[serde(default)]
    trashed_path: Option<String>,
    updated_at: String,
}

#[derive(Deserialize)]
struct ChangesPage {
    sync_vault_id: String,
    log_generation: String,
    next_cursor: u64,
    #[serde(default)]
    has_more: bool,
    events: Vec<SyncChangeEvent>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SyncChangeEvent {
    seq: u64,
    entity_id: String,
    kind: String,
    path: String,
    revision: u64,
    #[serde(default)]
    content_hash: Option<String>,
    size_bytes: u64,
    deleted: bool,
    #[serde(default)]
    trashed_path: Option<String>,
    #[serde(default)]
    operation_id: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
    recorded_at: String,
}

#[derive(Deserialize)]
struct ScanOutboxResponse {
    entries: Vec<LocalOutboxEntry>,
}

#[derive(Deserialize)]
struct LocalOutboxEntry {
    operation_id: String,
    entity_id: String,
    payload: Value,
    #[serde(default)]
    submitted_content: Option<String>,
}

#[derive(Deserialize)]
struct ApplyChangesResponse {
    conflicts_recorded: usize,
}

pub(crate) async fn connect_device(
    remote_address: &str,
    account: &str,
    login_key: &str,
    device_name: &str,
) -> Result<SyncConnection, Error> {
    let remote_api = Api::login(remote_address, account, login_key).await?;
    let body = serde_json::to_vec(&json!({ "device_name": device_name.trim() }))
        .map_err(|_| Error::Response)?;
    let url = endpoint(remote_api.server_origin(), &["sync", "v1", "devices"]);
    let req = request(Method::POST, &url)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, url.origin().ascii_serialization())
        .header(header::COOKIE, remote_api.session_cookie().clone())
        .header("x-knowledgeos-account", remote_api.account_id())
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| Error::Response)?;
    let (status, _, resp_bytes) =
        exchange_raw_with_timeout(remote_api.server_origin(), req, SYNC_REQUEST_TIMEOUT).await?;
    let _ = remote_api.logout().await;
    if !status.is_success() {
        return Err(classify_status(status));
    }
    let reg: RegisterDeviceResponse =
        serde_json::from_slice(&resp_bytes).map_err(|_| Error::Response)?;
    Ok(SyncConnection {
        remote_address: remote_api.server_origin().clone(),
        device_token: Zeroizing::new(reg.device_token),
        device_name: reg.device_name,
    })
}

pub(crate) async fn fetch_local_status(
    local_api: &Api,
    conn: Option<&SyncConnection>,
    last_summary: Option<String>,
    auth_expired: bool,
) -> Result<SyncStatusSnapshot, Error> {
    let status = get_local_status(local_api).await?;
    Ok(SyncStatusSnapshot {
        connected_address: conn.map(|c| c.remote_address.to_string()),
        device_name: conn.map(|c| c.device_name.clone()),
        last_seq: status.cursor.map(|c| c.last_seq),
        pending_outbox: status.pending_outbox_count,
        conflicts: status.conflicts,
        last_summary,
        auth_expired,
    })
}

pub(crate) async fn run_sync_cycle(
    local_api: &Api,
    conn: &SyncConnection,
) -> Result<SyncStatusSnapshot, Error> {
    let mut pulled_conflicts = 0usize;
    let initial_status = get_local_status(local_api).await?;
    match initial_status.cursor {
        None => {
            pulled_conflicts += hydrate_from_snapshot(local_api, conn).await?;
            // Pull changes that occurred on other devices while multi-page snapshot was in progress.
            if let Some(cursor) = get_local_status(local_api).await?.cursor {
                pulled_conflicts += pull_changes_or_resnapshot(local_api, conn, &cursor).await?;
            }
        }
        Some(cursor) => {
            // Capture any offline/external edits into the durable outbox BEFORE pulling remote changes.
            let _ = scan_local_outbox(local_api).await?;
            pulled_conflicts += pull_changes_or_resnapshot(local_api, conn, &cursor).await?;
        }
    }

    let post_pull_status = get_local_status(local_api).await?;
    let conflicted_ids: std::collections::HashSet<&str> = post_pull_status
        .conflicts
        .iter()
        .map(|c| c.entity_id.as_str())
        .collect();
    let outbox = scan_local_outbox(local_api).await?;
    let mut pushed = 0usize;
    let mut push_conflicts = 0usize;
    for entry in outbox {
        if conflicted_ids.contains(entry.entity_id.as_str()) {
            continue;
        }
        let pushed_ok = push_single_outbox_entry(local_api, conn, &entry).await?;
        if pushed_ok {
            pushed += 1;
        } else {
            push_conflicts += 1;
        }
    }

    if let Some(cursor) = get_local_status(local_api).await?.cursor {
        pulled_conflicts += pull_changes_or_resnapshot(local_api, conn, &cursor).await?;
    }

    let total_conflicts = pulled_conflicts + push_conflicts;
    let summary = if total_conflicts > 0 {
        format!("동기화 완료 (전송 {pushed}건, 충돌 {total_conflicts}건 확인 필요)")
    } else if pushed > 0 {
        format!("동기화 완료 (전송 {pushed}건)")
    } else {
        "최신 상태로 동기화됨".to_owned()
    };
    fetch_local_status(local_api, Some(conn), Some(summary), false).await
}

pub(crate) async fn resolve_conflict(
    local_api: &Api,
    conn: Option<&SyncConnection>,
    entity_id: &str,
    keep_local: bool,
) -> Result<SyncStatusSnapshot, Error> {
    let resolution = if keep_local {
        "keep_local"
    } else {
        "accept_server"
    };
    let url = endpoint(
        local_api.server_origin(),
        &["sync", "v1", "local", "conflicts", entity_id, "resolve"],
    );
    post_local_json(local_api, &url, &json!({ "resolution": resolution })).await?;
    if let Some(conn) = conn {
        run_sync_cycle(local_api, conn).await
    } else {
        fetch_local_status(local_api, None, Some("충돌 해결 완료".into()), false).await
    }
}

async fn hydrate_from_snapshot(local_api: &Api, conn: &SyncConnection) -> Result<usize, Error> {
    hydrate_from_snapshot_with_chunk_limit(local_api, conn, LOCAL_SYNC_CHUNK_TARGET_BYTES).await
}

pub(crate) async fn hydrate_from_snapshot_with_chunk_limit(
    local_api: &Api,
    conn: &SyncConnection,
    chunk_limit_bytes: usize,
) -> Result<usize, Error> {
    let apply_url = endpoint(
        local_api.server_origin(),
        &["sync", "v1", "local", "apply-snapshot"],
    );
    let chunk_limit = chunk_limit_bytes.max(1024);

    for _attempt in 0..MAX_SNAPSHOT_GENERATION_RETRIES {
        let mut total_conflicts = 0usize;
        let mut after_entity_id: Option<String> = None;
        let mut base_vault_id: Option<String> = None;
        let mut base_generation: Option<String> = None;
        // Always commit the conservative cursor captured from the FIRST page so concurrent
        // changes written by other devices during pagination are replayed via /changes.
        let mut base_cursor: Option<u64> = None;

        loop {
            let mut url = endpoint(&conn.remote_address, &["sync", "v1", "snapshot"]);
            if let Some(after) = after_entity_id.as_deref() {
                url.query_pairs_mut().append_pair("after_entity_id", after);
            }
            let (status, _, bytes) = send_bearer(conn, Method::GET, &url, None).await?;
            if !status.is_success() {
                return Err(classify_status(status));
            }
            let page: SnapshotPage = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;

            match (&base_vault_id, &base_generation) {
                (None, None) => {
                    base_vault_id = Some(page.sync_vault_id.clone());
                    base_generation = Some(page.log_generation.clone());
                    base_cursor = Some(page.snapshot_cursor);
                }
                (Some(expected_vault), Some(expected_gen)) => {
                    if *expected_vault != page.sync_vault_id || *expected_gen != page.log_generation
                    {
                        break;
                    }
                    if let Some(cur) = base_cursor.as_mut() {
                        *cur = (*cur).min(page.snapshot_cursor);
                    }
                }
                _ => unreachable!(),
            }

            let is_last_page = page.next_after_entity_id.is_none();
            let vault_id = base_vault_id.as_deref().unwrap_or(&page.sync_vault_id);
            let log_gen = base_generation.as_deref().unwrap_or(&page.log_generation);
            let commit_seq = base_cursor.unwrap_or(page.snapshot_cursor);

            let mut chunk_entities: Vec<SyncEntity> = Vec::new();
            let mut chunk_contents: HashMap<String, String> = HashMap::new();
            let mut chunk_bytes = 0usize;

            for entity in page.entities {
                let mut text_opt = None;
                let mut entry_bytes = entity.path.len().saturating_add(256);
                if entity.kind == "markdown"
                    && let Some(hash) = &entity.content_hash
                {
                    let text = fetch_remote_blob_text(conn, &entity.entity_id, hash).await?;
                    // Account for JSON escaping overhead conservatively (~2x text length).
                    entry_bytes = entry_bytes.saturating_add(text.len().saturating_mul(2));
                    text_opt = Some(text);
                }

                if !chunk_entities.is_empty()
                    && chunk_bytes.saturating_add(entry_bytes) > chunk_limit
                {
                    total_conflicts += send_snapshot_chunk(
                        local_api,
                        &apply_url,
                        vault_id,
                        log_gen,
                        commit_seq,
                        &chunk_entities,
                        &chunk_contents,
                        false,
                    )
                    .await?;
                    chunk_entities.clear();
                    chunk_contents.clear();
                    chunk_bytes = 0;
                }

                if let Some(text) = text_opt {
                    chunk_contents.insert(entity.entity_id.clone(), text);
                }
                chunk_entities.push(entity);
                chunk_bytes = chunk_bytes.saturating_add(entry_bytes);
            }

            if !chunk_entities.is_empty() || is_last_page {
                total_conflicts += send_snapshot_chunk(
                    local_api,
                    &apply_url,
                    vault_id,
                    log_gen,
                    commit_seq,
                    &chunk_entities,
                    &chunk_contents,
                    is_last_page,
                )
                .await?;
            }

            match page.next_after_entity_id {
                None => return Ok(total_conflicts),
                Some(next_id) => {
                    if after_entity_id.as_deref() == Some(next_id.as_str()) {
                        return Err(Error::Response);
                    }
                    after_entity_id = Some(next_id);
                }
            }
        }
    }

    Err(Error::Response)
}

#[allow(clippy::too_many_arguments)]
async fn send_snapshot_chunk(
    local_api: &Api,
    apply_url: &Url,
    sync_vault_id: &str,
    log_generation: &str,
    snapshot_cursor: u64,
    entities: &[SyncEntity],
    contents: &HashMap<String, String>,
    commit_cursor: bool,
) -> Result<usize, Error> {
    let resp_bytes = post_local_json(
        local_api,
        apply_url,
        &json!({
            "sync_vault_id": sync_vault_id,
            "log_generation": log_generation,
            "snapshot_cursor": snapshot_cursor,
            "entities": entities,
            "contents": contents,
            "commit_cursor": commit_cursor,
        }),
    )
    .await?;
    let conflicts = serde_json::from_slice::<ApplyChangesResponse>(&resp_bytes)
        .map_or(0, |resp| resp.conflicts_recorded);
    Ok(conflicts)
}

async fn pull_changes_or_resnapshot(
    local_api: &Api,
    conn: &SyncConnection,
    cursor: &LocalCursor,
) -> Result<usize, Error> {
    let apply_url = endpoint(
        local_api.server_origin(),
        &["sync", "v1", "local", "apply-changes"],
    );
    let mut current_cursor = cursor.last_seq;
    let mut total_conflicts = 0usize;

    loop {
        let mut url = endpoint(&conn.remote_address, &["sync", "v1", "changes"]);
        url.query_pairs_mut()
            .append_pair("cursor", &current_cursor.to_string())
            .append_pair("log_generation", &cursor.log_generation);
        let (status, _, bytes) = send_bearer(conn, Method::GET, &url, None).await?;
        if status == StatusCode::CONFLICT
            && let Ok(val) = serde_json::from_slice::<Value>(&bytes)
            && val["error"]["code"].as_str() == Some("resnapshot_required")
        {
            // Capture latest local edits before resetting cursor and re-hydrating from snapshot.
            let _ = scan_local_outbox(local_api).await?;
            let reset_url = endpoint(
                local_api.server_origin(),
                &["sync", "v1", "local", "reset-cursor"],
            );
            post_local_json(local_api, &reset_url, &json!({})).await?;
            total_conflicts += hydrate_from_snapshot(local_api, conn).await?;
            if let Some(new_cursor) = get_local_status(local_api).await?.cursor {
                total_conflicts +=
                    Box::pin(pull_changes_or_resnapshot(local_api, conn, &new_cursor)).await?;
            }
            return Ok(total_conflicts);
        }
        if !status.is_success() {
            return Err(classify_status(status));
        }
        let page: ChangesPage = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;

        let mut chunk_events: Vec<SyncChangeEvent> = Vec::new();
        let mut chunk_contents: HashMap<u64, String> = HashMap::new();
        let mut chunk_bytes = 0usize;

        for ev in page.events {
            let mut text_opt = None;
            let mut entry_bytes = ev.path.len().saturating_add(256);
            if !ev.deleted
                && ev.kind == "markdown"
                && let Some(hash) = &ev.content_hash
            {
                let text = fetch_remote_blob_text(conn, &ev.entity_id, hash).await?;
                entry_bytes = entry_bytes.saturating_add(text.len().saturating_mul(2));
                text_opt = Some(text);
            }

            if !chunk_events.is_empty()
                && chunk_bytes.saturating_add(entry_bytes) > LOCAL_SYNC_CHUNK_TARGET_BYTES
            {
                let chunk_cursor = chunk_events.last().map_or(current_cursor, |last| last.seq);
                total_conflicts += send_changes_chunk(
                    local_api,
                    &apply_url,
                    &page.sync_vault_id,
                    &page.log_generation,
                    chunk_cursor,
                    &chunk_events,
                    &chunk_contents,
                )
                .await?;
                chunk_events.clear();
                chunk_contents.clear();
                chunk_bytes = 0;
            }

            if let Some(text) = text_opt {
                chunk_contents.insert(ev.seq, text);
            }
            chunk_events.push(ev);
            chunk_bytes = chunk_bytes.saturating_add(entry_bytes);
        }

        if !chunk_events.is_empty() || page.next_cursor > current_cursor {
            total_conflicts += send_changes_chunk(
                local_api,
                &apply_url,
                &page.sync_vault_id,
                &page.log_generation,
                page.next_cursor,
                &chunk_events,
                &chunk_contents,
            )
            .await?;
        }

        if !page.has_more || page.next_cursor <= current_cursor {
            break;
        }
        current_cursor = page.next_cursor;
    }

    Ok(total_conflicts)
}

async fn send_changes_chunk(
    local_api: &Api,
    apply_url: &Url,
    sync_vault_id: &str,
    log_generation: &str,
    next_cursor: u64,
    events: &[SyncChangeEvent],
    contents: &HashMap<u64, String>,
) -> Result<usize, Error> {
    let resp_bytes = post_local_json(
        local_api,
        apply_url,
        &json!({
            "sync_vault_id": sync_vault_id,
            "log_generation": log_generation,
            "next_cursor": next_cursor,
            "events": events,
            "contents": contents,
        }),
    )
    .await?;
    let applied: ApplyChangesResponse =
        serde_json::from_slice(&resp_bytes).map_err(|_| Error::Response)?;
    Ok(applied.conflicts_recorded)
}

async fn push_single_outbox_entry(
    local_api: &Api,
    conn: &SyncConnection,
    entry: &LocalOutboxEntry,
) -> Result<bool, Error> {
    let url = endpoint(&conn.remote_address, &["sync", "v1", "operations"]);
    let body = serde_json::to_vec(&json!({
        "operation_id": entry.operation_id,
        "operation": entry.payload,
    }))
    .map_err(|_| Error::Response)?;
    let (status, _, bytes) = send_bearer(conn, Method::POST, &url, Some(body)).await?;
    if status.is_success() {
        let receipt: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
        let receipt_url = endpoint(
            local_api.server_origin(),
            &["sync", "v1", "local", "record-receipt"],
        );
        post_local_json(local_api, &receipt_url, &receipt).await?;
        return Ok(true);
    }
    if status == StatusCode::CONFLICT {
        let err: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
        let details = &err["error"]["details"];
        let server_rev = details["current_revision"].as_u64();
        let server_hash = details["current_hash"].as_str().map(str::to_owned);
        let path = details["current_path"]
            .as_str()
            .or_else(|| entry.payload["path"].as_str())
            .unwrap_or("unknown.md")
            .to_owned();
        let server_content = match &server_hash {
            Some(hash) => fetch_remote_blob_text(conn, &entry.entity_id, hash)
                .await
                .ok(),
            None => None,
        };
        let conflict_url = endpoint(
            local_api.server_origin(),
            &["sync", "v1", "local", "record-conflict"],
        );
        post_local_json(
            local_api,
            &conflict_url,
            &json!({
                "operation_id": entry.operation_id,
                "entity_id": entry.entity_id,
                "path": path,
                "reason": details["reason"].as_str().unwrap_or("sync_conflict"),
                "local_content": entry.submitted_content,
                "server_revision": server_rev,
                "server_hash": server_hash,
                "server_content": server_content,
            }),
        )
        .await?;
        return Ok(false);
    }
    Err(classify_status(status))
}

async fn fetch_remote_blob_text(
    conn: &SyncConnection,
    entity_id: &str,
    blob_id: &str,
) -> Result<String, Error> {
    let mut url = endpoint(&conn.remote_address, &["sync", "v1", "blobs", blob_id]);
    url.query_pairs_mut().append_pair("entity_id", entity_id);
    let (status, _, bytes) = send_bearer(conn, Method::GET, &url, None).await?;
    if !status.is_success() {
        return Err(classify_status(status));
    }
    String::from_utf8(bytes.to_vec()).map_err(|_| Error::Response)
}

async fn get_local_status(local_api: &Api) -> Result<LocalStatusResponse, Error> {
    let url = endpoint(
        local_api.server_origin(),
        &["sync", "v1", "local", "status"],
    );
    let req = request(Method::GET, &url)
        .header(header::COOKIE, local_api.session_cookie().clone())
        .header("x-knowledgeos-account", local_api.account_id())
        .body(Full::new(Bytes::new()))
        .map_err(|_| Error::Response)?;
    let (status, _, bytes) =
        exchange_raw_with_timeout(local_api.server_origin(), req, SYNC_REQUEST_TIMEOUT).await?;
    if !status.is_success() {
        return Err(classify_status(status));
    }
    serde_json::from_slice(&bytes).map_err(|_| Error::Response)
}

async fn scan_local_outbox(local_api: &Api) -> Result<Vec<LocalOutboxEntry>, Error> {
    let url = endpoint(
        local_api.server_origin(),
        &["sync", "v1", "local", "scan-outbox"],
    );
    let bytes = post_local_json(local_api, &url, &json!({})).await?;
    let parsed: ScanOutboxResponse = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
    Ok(parsed.entries)
}

async fn post_local_json(local_api: &Api, url: &url::Url, payload: &Value) -> Result<Bytes, Error> {
    let body = serde_json::to_vec(payload).map_err(|_| Error::Response)?;
    let req = request(Method::POST, url)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, url.origin().ascii_serialization())
        .header(header::COOKIE, local_api.session_cookie().clone())
        .header("x-knowledgeos-account", local_api.account_id())
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| Error::Response)?;
    let (status, _, bytes) =
        exchange_raw_with_timeout(local_api.server_origin(), req, SYNC_REQUEST_TIMEOUT).await?;
    if !status.is_success() {
        return Err(classify_status(status));
    }
    Ok(bytes)
}

async fn send_bearer(
    conn: &SyncConnection,
    method: Method,
    url: &url::Url,
    body: Option<Vec<u8>>,
) -> Result<(StatusCode, hyper::HeaderMap, Bytes), Error> {
    let mut builder = request(method, url).header(
        header::AUTHORIZATION,
        format!("Bearer {}", conn.device_token.as_str()),
    );
    let payload = if let Some(bytes) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Bytes::from(bytes)
    } else {
        Bytes::new()
    };
    let req = builder
        .body(Full::new(payload))
        .map_err(|_| Error::Response)?;
    exchange_raw_with_timeout(&conn.remote_address, req, SYNC_REQUEST_TIMEOUT).await
}

fn classify_status(status: StatusCode) -> Error {
    match status {
        StatusCode::UNAUTHORIZED => Error::LoginRequired,
        StatusCode::FORBIDDEN => Error::Forbidden,
        _ => Error::Http(status),
    }
}
