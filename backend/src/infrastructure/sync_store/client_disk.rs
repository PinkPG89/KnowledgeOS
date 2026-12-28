use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::Path,
};

use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{
    domain::{
        path::{CanonicalPath, MarkdownPath},
        sync::{EntityId, EntityKind, OperationId, SyncChangeEvent, SyncOperationPayload},
    },
    infrastructure::vault::{VaultError, VaultRoot},
};

use super::{
    LocalOutboxEntry, SyncStoreError,
    client_db::{
        LocalEntityRow, insert_outbox_tx, load_local_entity_tx, load_outbox_for_entity_tx,
        record_conflict_tx, replace_outbox_entry_tx,
    },
    sha256_prefixed,
};

#[allow(clippy::too_many_lines)]
pub(super) fn enqueue_disk_file_change(
    tx: &Connection,
    by_path: &mut BTreeMap<String, LocalEntityRow>,
    pending_entities: &HashSet<EntityId>,
    conflicted_entities: &HashSet<EntityId>,
    path: &str,
    content: &str,
    now: &str,
) -> Result<Option<LocalOutboxEntry>, SyncStoreError> {
    let hash = sha256_prefixed(content.as_bytes());
    match by_path.remove(path) {
        Some(local) if local.working_hash.as_deref() == Some(hash.as_str()) => Ok(None),
        Some(local) => {
            if conflicted_entities.contains(&local.entity_id) {
                // Keep the latest local edit reflected in the unresolved conflict without queueing a premature push.
                tx.execute(
                    "UPDATE local_conflicts
                     SET local_content = ?1
                     WHERE entity_id = ?2 AND resolved = 0",
                    params![content, local.entity_id.to_string()],
                )
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                tx.execute(
                    "UPDATE local_entities SET working_hash = ?1, updated_at = ?2 WHERE entity_id = ?3",
                    params![hash, now, local.entity_id.to_string()],
                )
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                return Ok(None);
            }

            if pending_entities.contains(&local.entity_id) {
                let pending_ops = load_outbox_for_entity_tx(tx, local.entity_id)?;
                if let Some(latest_unsubmitted) =
                    pending_ops.iter().rev().find(|entry| !entry.submitted)
                {
                    if latest_unsubmitted.submitted_content.as_deref() == Some(content) {
                        tx.execute(
                            "UPDATE local_entities SET working_hash = ?1, updated_at = ?2 WHERE entity_id = ?3",
                            params![hash, now, local.entity_id.to_string()],
                        )
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        return Ok(None);
                    }
                    let updated_payload = match &latest_unsubmitted.payload {
                        SyncOperationPayload::Create {
                            entity_id,
                            kind,
                            path: orig_path,
                            ..
                        } => SyncOperationPayload::Create {
                            entity_id: *entity_id,
                            kind: *kind,
                            path: orig_path.clone(),
                            content_utf8: Some(content.to_owned()),
                            blob_id: None,
                        },
                        SyncOperationPayload::Replace {
                            entity_id,
                            base_revision,
                            base_hash,
                            ..
                        } => SyncOperationPayload::Replace {
                            entity_id: *entity_id,
                            base_revision: *base_revision,
                            base_hash: base_hash.clone(),
                            content_utf8: content.to_owned(),
                        },
                        _ => SyncOperationPayload::Replace {
                            entity_id: local.entity_id,
                            base_revision: local.base_revision,
                            base_hash: local.base_hash.clone().unwrap_or_default(),
                            content_utf8: content.to_owned(),
                        },
                    };
                    // Preserve the earlier unsent copy in base_content if none was recorded yet.
                    let preserved_base = latest_unsubmitted
                        .base_content
                        .clone()
                        .or_else(|| latest_unsubmitted.submitted_content.clone());
                    let updated = LocalOutboxEntry {
                        operation_id: OperationId::generate(),
                        entity_id: local.entity_id,
                        payload: updated_payload,
                        base_content: preserved_base,
                        submitted_content: Some(content.to_owned()),
                        submitted: false,
                    };
                    replace_outbox_entry_tx(tx, latest_unsubmitted.operation_id, &updated, now)?;
                    tx.execute(
                        "UPDATE local_entities SET working_hash = ?1, updated_at = ?2 WHERE entity_id = ?3",
                        params![hash, now, local.entity_id.to_string()],
                    )
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    return Ok(Some(updated));
                }
            }

            let entry = LocalOutboxEntry {
                operation_id: OperationId::generate(),
                entity_id: local.entity_id,
                payload: SyncOperationPayload::Replace {
                    entity_id: local.entity_id,
                    base_revision: local.base_revision,
                    base_hash: local.base_hash.unwrap_or_default(),
                    content_utf8: content.to_owned(),
                },
                base_content: None,
                submitted_content: Some(content.to_owned()),
                submitted: false,
            };
            insert_outbox_tx(tx, &entry, now)?;
            tx.execute(
                "UPDATE local_entities SET working_hash = ?1, updated_at = ?2 WHERE entity_id = ?3",
                params![hash, now, local.entity_id.to_string()],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            Ok(Some(entry))
        }
        None => {
            let entity_id = EntityId::generate();
            let entry = LocalOutboxEntry {
                operation_id: OperationId::generate(),
                entity_id,
                payload: SyncOperationPayload::Create {
                    entity_id,
                    kind: EntityKind::Markdown,
                    path: path.to_owned(),
                    content_utf8: Some(content.to_owned()),
                    blob_id: None,
                },
                base_content: None,
                submitted_content: Some(content.to_owned()),
                submitted: false,
            };
            insert_outbox_tx(tx, &entry, now)?;
            tx.execute(
                "INSERT INTO local_entities (
                    entity_id, kind, path, base_revision, base_hash, working_hash, deleted, updated_at
                 ) VALUES (?1, 'markdown', ?2, 0, NULL, ?3, 0, ?4)",
                params![entity_id.to_string(), path, hash, now],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            Ok(Some(entry))
        }
    }
}

pub(super) fn enqueue_missing_trash(
    tx: &Connection,
    missing: &LocalEntityRow,
    now: &str,
) -> Result<LocalOutboxEntry, SyncStoreError> {
    let entry = LocalOutboxEntry {
        operation_id: OperationId::generate(),
        entity_id: missing.entity_id,
        payload: SyncOperationPayload::Trash {
            entity_id: missing.entity_id,
            base_revision: missing.base_revision,
            expected_path: missing.path.clone(),
        },
        base_content: None,
        submitted_content: None,
        submitted: false,
    };
    insert_outbox_tx(tx, &entry, now)?;
    tx.execute(
        "UPDATE local_entities SET deleted = 1, updated_at = ?1 WHERE entity_id = ?2",
        params![now, missing.entity_id.to_string()],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(entry)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum LocalDiskFile {
    /// 경로에 파일이 존재하지 않음.
    Missing,
    /// 유효한 UTF-8 일반 파일로 읽힘.
    Utf8(String),
    /// 파일이 존재하지만 UTF-8로 해석할 수 없거나(예: CP949) 읽기·유형 오류가 발생함.
    Unreadable {
        reason: String,
        raw_hash: Option<String>,
    },
}

impl LocalDiskFile {
    pub(super) fn as_utf8(&self) -> Option<&str> {
        match self {
            Self::Utf8(text) => Some(text.as_str()),
            Self::Missing | Self::Unreadable { .. } => None,
        }
    }

    pub(super) fn utf8_hash(&self) -> Option<String> {
        self.as_utf8().map(|text| sha256_prefixed(text.as_bytes()))
    }
}

pub(super) struct RemoteWritePlan {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub previous_path: Option<String>,
    pub previous_expected_hash: Option<String>,
    pub revision: u64,
    pub server_hash: String,
    pub server_content: String,
}

pub(super) struct RemoteDeletePlan {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub disk_path: String,
    pub expected_hash: Option<String>,
    pub backup_content: Option<String>,
    pub revision: u64,
    pub server_hash: Option<String>,
}

pub(super) enum RemoteEventOutcome {
    Conflict,
    NoOp,
    Write(RemoteWritePlan),
    Delete(RemoteDeletePlan),
}

pub(super) fn prepare_single_remote_event<F>(
    tx: &Connection,
    vault: &VaultRoot,
    event: &SyncChangeEvent,
    now: &str,
    fetch_content: &mut F,
) -> Result<RemoteEventOutcome, SyncStoreError>
where
    F: FnMut(&SyncChangeEvent) -> Result<String, SyncStoreError>,
{
    let local = load_local_entity_tx(tx, event.entity_id)?;
    let pending_ops = load_outbox_for_entity_tx(tx, event.entity_id)?;

    if event.deleted {
        return prepare_remote_delete_event(tx, vault, event, local.as_ref(), &pending_ops, now);
    }
    if event.kind != EntityKind::Markdown {
        return Ok(RemoteEventOutcome::NoOp);
    }
    prepare_remote_write_event(tx, vault, event, local, &pending_ops, now, fetch_content)
}

fn prepare_remote_delete_event(
    tx: &Connection,
    vault: &VaultRoot,
    event: &SyncChangeEvent,
    local: Option<&LocalEntityRow>,
    pending_ops: &[LocalOutboxEntry],
    now: &str,
) -> Result<RemoteEventOutcome, SyncStoreError> {
    let has_local_pending = !pending_ops.is_empty();
    let base_rev = local.map(|l| l.base_revision);
    let base_content = pending_ops.last().and_then(|o| o.base_content.as_deref());
    let disk_path = local.map_or_else(|| event.path.clone(), |row| row.path.clone());
    let disk_state = read_local_disk_file(vault, &disk_path);
    let alt_disk_state = if disk_path == event.path {
        LocalDiskFile::Missing
    } else {
        read_local_disk_file(vault, &event.path)
    };

    if let Some((path, reason)) =
        first_unreadable_delete_path(&disk_path, &disk_state, &event.path, &alt_disk_state)
    {
        record_conflict_tx(
            tx,
            event.entity_id,
            path,
            &format!("remote deleted unreadable local file: {reason}"),
            base_rev,
            base_content,
            None,
            Some(event.revision),
            event.content_hash.as_deref(),
            None,
            now,
        )?;
        return Ok(RemoteEventOutcome::Conflict);
    }

    let (active_path, active_text) = match (&disk_state, &alt_disk_state) {
        (LocalDiskFile::Utf8(text), _) => (disk_path.as_str(), Some(text.as_str())),
        (_, LocalDiskFile::Utf8(text)) => (event.path.as_str(), Some(text.as_str())),
        _ => (disk_path.as_str(), None),
    };
    let disk_hash = active_text.map(|text| sha256_prefixed(text.as_bytes()));
    let disk_diverged = match (&disk_hash, local) {
        (Some(hash), Some(loc)) => loc.base_hash.as_deref() != Some(hash.as_str()),
        (Some(_), None) => true,
        (None, _) => false,
    };

    if has_local_pending || disk_diverged {
        let local_content = active_text
            .map(str::to_owned)
            .or_else(|| pending_ops.last().and_then(|o| o.submitted_content.clone()));
        let reason = if has_local_pending {
            "remote deleted while local edits pending"
        } else {
            "remote deleted while local file has unsynced edits"
        };
        record_conflict_tx(
            tx,
            event.entity_id,
            active_path,
            reason,
            base_rev,
            base_content,
            local_content.as_deref(),
            Some(event.revision),
            event.content_hash.as_deref(),
            None,
            now,
        )?;
        return Ok(RemoteEventOutcome::Conflict);
    }

    Ok(RemoteEventOutcome::Delete(RemoteDeletePlan {
        entity_id: event.entity_id,
        kind: event.kind,
        path: event.path.clone(),
        disk_path: active_path.to_owned(),
        expected_hash: disk_hash,
        backup_content: active_text.map(str::to_owned),
        revision: event.revision,
        server_hash: event.content_hash.clone(),
    }))
}

fn first_unreadable_delete_path<'a>(
    disk_path: &'a str,
    disk_state: &'a LocalDiskFile,
    event_path: &'a str,
    alt_disk_state: &'a LocalDiskFile,
) -> Option<(&'a str, &'a str)> {
    if let LocalDiskFile::Unreadable { reason, .. } = disk_state {
        return Some((disk_path, reason.as_str()));
    }
    if let LocalDiskFile::Unreadable { reason, .. } = alt_disk_state {
        return Some((event_path, reason.as_str()));
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn check_moved_source_conflict(
    tx: &Connection,
    vault: &VaultRoot,
    event: &SyncChangeEvent,
    prev_path: &str,
    local: Option<&LocalEntityRow>,
    pending_ops: &[LocalOutboxEntry],
    server_hash: &str,
    server_content: &str,
    now: &str,
) -> Result<bool, SyncStoreError> {
    let base_rev = local.map(|l| l.base_revision);
    let base_content = pending_ops.last().and_then(|o| o.base_content.as_deref());
    match read_local_disk_file(vault, prev_path) {
        LocalDiskFile::Missing => Ok(false),
        LocalDiskFile::Unreadable { reason, .. } => {
            record_conflict_tx(
                tx,
                event.entity_id,
                prev_path,
                &format!(
                    "remote moved to {} while unreadable local file exists: {reason}",
                    event.path
                ),
                base_rev,
                base_content,
                None,
                Some(event.revision),
                Some(server_hash),
                Some(server_content),
                now,
            )?;
            Ok(true)
        }
        LocalDiskFile::Utf8(prev_text) => {
            let prev_hash = sha256_prefixed(prev_text.as_bytes());
            let prev_diverged =
                local.is_none_or(|loc| loc.base_hash.as_deref() != Some(prev_hash.as_str()));
            if pending_ops.is_empty() && !prev_diverged {
                return Ok(false);
            }
            record_conflict_tx(
                tx,
                event.entity_id,
                prev_path,
                &format!("remote moved to {} while local edits exist", event.path),
                base_rev,
                base_content,
                Some(&prev_text),
                Some(event.revision),
                Some(server_hash),
                Some(server_content),
                now,
            )?;
            Ok(true)
        }
    }
}

fn prepare_remote_write_event<F>(
    tx: &Connection,
    vault: &VaultRoot,
    event: &SyncChangeEvent,
    local: Option<LocalEntityRow>,
    pending_ops: &[LocalOutboxEntry],
    now: &str,
    fetch_content: &mut F,
) -> Result<RemoteEventOutcome, SyncStoreError>
where
    F: FnMut(&SyncChangeEvent) -> Result<String, SyncStoreError>,
{
    let server_content = fetch_content(event)?;
    let server_hash = sha256_prefixed(server_content.as_bytes());
    if event.content_hash.as_deref() != Some(server_hash.as_str()) {
        return Err(SyncStoreError::Integrity(format!(
            "remote event hash mismatch for {}",
            event.path
        )));
    }

    let previous_path = local
        .as_ref()
        .filter(|prev| !prev.deleted && prev.path != event.path)
        .map(|prev| prev.path.clone());

    if let Some(prev_path) = previous_path.as_deref()
        && check_moved_source_conflict(
            tx,
            vault,
            event,
            prev_path,
            local.as_ref(),
            pending_ops,
            &server_hash,
            &server_content,
            now,
        )?
    {
        return Ok(RemoteEventOutcome::Conflict);
    }

    let dest_disk = read_local_disk_file(vault, &event.path);
    if let LocalDiskFile::Unreadable { reason, .. } = &dest_disk {
        record_conflict_tx(
            tx,
            event.entity_id,
            &event.path,
            &format!("remote event conflicts with unreadable local file: {reason}"),
            local.as_ref().map(|l| l.base_revision),
            pending_ops.last().and_then(|o| o.base_content.as_deref()),
            None,
            Some(event.revision),
            Some(&server_hash),
            Some(&server_content),
            now,
        )?;
        return Ok(RemoteEventOutcome::Conflict);
    }

    let disk_content = dest_disk.as_utf8().map(str::to_owned);
    let disk_diverged = is_destination_diverged(
        disk_content.as_deref(),
        local.as_ref(),
        previous_path.is_some(),
        &server_content,
    );
    if !pending_ops.is_empty() || disk_diverged {
        let local_content =
            disk_content.or_else(|| pending_ops.last().and_then(|o| o.submitted_content.clone()));
        if local_content.as_deref() != Some(server_content.as_str()) {
            record_conflict_tx(
                tx,
                event.entity_id,
                &event.path,
                "concurrent offline edit conflict",
                local.as_ref().map(|l| l.base_revision),
                pending_ops.last().and_then(|o| o.base_content.as_deref()),
                local_content.as_deref(),
                Some(event.revision),
                Some(&server_hash),
                Some(&server_content),
                now,
            )?;
            return Ok(RemoteEventOutcome::Conflict);
        }
    }

    Ok(RemoteEventOutcome::Write(RemoteWritePlan {
        entity_id: event.entity_id,
        kind: event.kind,
        path: event.path.clone(),
        previous_path,
        previous_expected_hash: local.and_then(|prev| prev.base_hash),
        revision: event.revision,
        server_hash,
        server_content,
    }))
}

fn is_destination_diverged(
    disk_content: Option<&str>,
    local: Option<&LocalEntityRow>,
    is_move: bool,
    server_content: &str,
) -> bool {
    let Some(disk) = disk_content else {
        return false;
    };
    if is_move {
        return disk != server_content;
    }
    match local {
        Some(loc) => {
            let disk_hash = sha256_prefixed(disk.as_bytes());
            loc.base_hash.as_deref() != Some(disk_hash.as_str()) && disk != server_content
        }
        None => disk != server_content,
    }
}

pub(super) fn write_local_markdown(
    vault: &VaultRoot,
    canonical: &CanonicalPath,
    bytes: &[u8],
) -> Result<(), SyncStoreError> {
    let segments: Vec<&str> = canonical.segments().collect();
    if let Some((_, parents)) = segments.split_last() {
        let mut dir = vault.canonical_path().to_path_buf();
        for seg in parents {
            dir.push(seg);
            if !dir.exists() {
                fs::create_dir(&dir)?;
            }
        }
    }
    let target = vault
        .resolve_parent_for_create(canonical)
        .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    let parent = target
        .parent()
        .ok_or_else(|| SyncStoreError::Integrity("missing parent".into()))?;
    let temp = parent.join(format!(
        ".sync-local-{}-{}.tmp",
        std::process::id(),
        Uuid::now_v7()
    ));
    let res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &target)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    res?;
    Ok(())
}

/// Vault 내 지정 경로의 일반 파일을 삭제합니다.
///
/// 파일이 이미 없는 경우(`TargetNotFound` / `io::ErrorKind::NotFound`)만 `Ok(false)`로
/// 정상 간주하며, 권한 거부·I/O 오류·심볼릭 링크 등 실제 삭제 실패는 반드시 오류를 반환합니다.
pub(super) fn remove_local_file_if_present(
    vault: &VaultRoot,
    relative_path: &str,
) -> Result<bool, SyncStoreError> {
    let canonical = CanonicalPath::parse(relative_path)?;
    let disk_file = match vault.resolve_existing(&canonical) {
        Ok(path) => path,
        Err(VaultError::TargetNotFound(_)) => return Ok(false),
        Err(VaultError::Io { source, .. }) => return Err(SyncStoreError::Io(source)),
        Err(err) => return Err(SyncStoreError::Integrity(err.to_string())),
    };
    match fs::remove_file(&disk_file) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(SyncStoreError::Io(err)),
    }
}

/// 디스크 경로의 실제 상태를 미존재(`Missing`), UTF-8 텍스트(`Utf8`),
/// 해석 불가·읽기 실패(`Unreadable`)로 엄격히 분리해 반환합니다.
pub(super) fn read_local_disk_file(vault: &VaultRoot, path: &str) -> LocalDiskFile {
    let Ok(canonical) = CanonicalPath::parse(path) else {
        return LocalDiskFile::Unreadable {
            reason: "invalid canonical path".to_owned(),
            raw_hash: None,
        };
    };
    let resolved = match vault.resolve_existing(&canonical) {
        Ok(resolved) => resolved,
        Err(VaultError::TargetNotFound(_)) => return LocalDiskFile::Missing,
        Err(error) => {
            return LocalDiskFile::Unreadable {
                reason: error.to_string(),
                raw_hash: None,
            };
        }
    };
    match fs::symlink_metadata(&resolved) {
        Ok(meta) if !meta.is_file() => {
            return LocalDiskFile::Unreadable {
                reason: "target path is not a regular file".to_owned(),
                raw_hash: None,
            };
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return LocalDiskFile::Missing,
        Err(err) => {
            return LocalDiskFile::Unreadable {
                reason: err.to_string(),
                raw_hash: None,
            };
        }
    }
    match fs::read(&resolved) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => LocalDiskFile::Utf8(text),
            Err(utf8_err) => LocalDiskFile::Unreadable {
                reason: "local file is not valid UTF-8".to_owned(),
                raw_hash: Some(sha256_prefixed(utf8_err.as_bytes())),
            },
        },
        Err(err) if err.kind() == io::ErrorKind::NotFound => LocalDiskFile::Missing,
        Err(err) => LocalDiskFile::Unreadable {
            reason: err.to_string(),
            raw_hash: None,
        },
    }
}

pub(super) fn scan_local_markdown(
    dir: &Path,
    segments: &mut Vec<String>,
    max_bytes: u64,
    out: &mut BTreeMap<String, String>,
    unreadable_paths: &mut HashSet<String>,
) -> Result<(), SyncStoreError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || (segments.is_empty() && name == "_trash") {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        segments.push(name.clone());
        if meta.is_dir() {
            scan_local_markdown(&entry.path(), segments, max_bytes, out, unreadable_paths)?;
        } else if meta.is_file() {
            record_scanned_markdown(
                &entry.path(),
                &name,
                meta.len(),
                max_bytes,
                segments,
                out,
                unreadable_paths,
            );
        }
        segments.pop();
    }
    Ok(())
}

fn record_scanned_markdown(
    path: &Path,
    name: &str,
    size_bytes: u64,
    max_bytes: u64,
    segments: &[String],
    out: &mut BTreeMap<String, String>,
    unreadable_paths: &mut HashSet<String>,
) {
    if Path::new(name).extension().is_none_or(|ext| ext != "md") {
        return;
    }
    let rel = segments.join("/");
    if MarkdownPath::parse(&rel).is_err() {
        return;
    }
    if size_bytes <= max_bytes
        && let Ok(text) = fs::read_to_string(path)
    {
        out.insert(rel, text);
    } else {
        // Preserve unreadable / oversized / non-UTF-8 files without mistaking them for deleted.
        unreadable_paths.insert(rel);
    }
}
