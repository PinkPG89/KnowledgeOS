use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};

use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{
    domain::{
        path::{CanonicalPath, MarkdownPath},
        sync::{EntityId, EntityKind, OperationId, SyncChangeEvent, SyncOperationPayload},
    },
    infrastructure::vault::VaultRoot,
};

use super::{
    LocalOutboxEntry, SyncStoreError,
    client_db::{
        LocalEntityRow, insert_outbox_tx, load_local_entity_tx, load_outbox_for_entity_tx,
        record_conflict_tx, replace_outbox_entry_tx, upsert_local_entity_tx,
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

pub(super) struct RemoteWritePlan {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub previous_path: Option<String>,
    pub revision: u64,
    pub server_hash: String,
    pub server_content: String,
}

pub(super) enum RemoteEventOutcome {
    Conflict,
    NoOp,
    Write(RemoteWritePlan),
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
    let has_local_pending = !pending_ops.is_empty();

    if event.deleted {
        if has_local_pending {
            let local_content = read_local_disk_text(vault, &event.path)
                .or_else(|| pending_ops.last().and_then(|o| o.submitted_content.clone()));
            record_conflict_tx(
                tx,
                event.entity_id,
                &event.path,
                "remote deleted while local edits pending",
                local.as_ref().map(|l| l.base_revision),
                pending_ops.last().and_then(|o| o.base_content.as_deref()),
                local_content.as_deref(),
                Some(event.revision),
                event.content_hash.as_deref(),
                None,
                now,
            )?;
            return Ok(RemoteEventOutcome::Conflict);
        }
        if let Ok(canon) = CanonicalPath::parse(&event.path)
            && let Ok(disk_path) = vault.resolve_existing(&canon)
        {
            let _ = fs::remove_file(disk_path);
        }
        upsert_local_entity_tx(
            tx,
            event.entity_id,
            event.kind,
            &event.path,
            event.revision,
            event.content_hash.as_deref(),
            event.content_hash.as_deref(),
            true,
            now,
        )?;
        return Ok(RemoteEventOutcome::NoOp);
    }

    if event.kind != EntityKind::Markdown {
        return Ok(RemoteEventOutcome::NoOp);
    }

    let server_content = fetch_content(event)?;
    let server_hash = sha256_prefixed(server_content.as_bytes());
    if event.content_hash.as_deref() != Some(server_hash.as_str()) {
        return Err(SyncStoreError::Integrity(format!(
            "remote event hash mismatch for {}",
            event.path
        )));
    }

    let disk_content = read_local_disk_text(vault, &event.path);
    let disk_diverged_from_base = match (&disk_content, local.as_ref()) {
        (Some(disk), Some(loc)) => {
            let disk_hash = sha256_prefixed(disk.as_bytes());
            loc.base_hash.as_deref() != Some(disk_hash.as_str()) && disk != &server_content
        }
        (Some(disk), None) => disk != &server_content,
        (None, _) => false,
    };

    if has_local_pending || disk_diverged_from_base {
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

    let previous_path = local
        .as_ref()
        .filter(|prev| prev.path != event.path)
        .map(|prev| prev.path.clone());

    Ok(RemoteEventOutcome::Write(RemoteWritePlan {
        entity_id: event.entity_id,
        kind: event.kind,
        path: event.path.clone(),
        previous_path,
        revision: event.revision,
        server_hash,
        server_content,
    }))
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

pub(super) fn read_local_disk_text(vault: &VaultRoot, path: &str) -> Option<String> {
    let canonical = CanonicalPath::parse(path).ok()?;
    let resolved = vault.resolve_existing(&canonical).ok()?;
    fs::read_to_string(resolved).ok()
}

pub(super) fn scan_local_markdown(
    dir: &Path,
    segments: &mut Vec<String>,
    max_bytes: u64,
    out: &mut BTreeMap<String, String>,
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
            scan_local_markdown(&entry.path(), segments, max_bytes, out)?;
        } else if meta.is_file()
            && Path::new(&name).extension().is_some_and(|ext| ext == "md")
            && meta.len() <= max_bytes
        {
            let rel = segments.join("/");
            if MarkdownPath::parse(&rel).is_ok()
                && let Ok(text) = fs::read_to_string(entry.path())
            {
                out.insert(rel, text);
            }
        }
        segments.pop();
    }
    Ok(())
}
