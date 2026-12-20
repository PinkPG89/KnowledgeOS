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
        record_conflict_tx, upsert_local_entity_tx,
    },
    sha256_prefixed,
};

pub(super) fn enqueue_disk_file_change(
    tx: &Connection,
    by_path: &mut BTreeMap<String, LocalEntityRow>,
    pending_entities: &HashSet<EntityId>,
    path: &str,
    content: &str,
    now: &str,
) -> Result<Option<LocalOutboxEntry>, SyncStoreError> {
    let hash = sha256_prefixed(content.as_bytes());
    match by_path.remove(path) {
        Some(local) if local.working_hash.as_deref() == Some(hash.as_str()) => Ok(None),
        Some(local) => {
            if pending_entities.contains(&local.entity_id) {
                return Ok(None);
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

pub(super) fn apply_single_remote_event<F>(
    tx: &Connection,
    vault: &VaultRoot,
    event: &SyncChangeEvent,
    now: &str,
    fetch_content: &mut F,
) -> Result<bool, SyncStoreError>
where
    F: FnMut(&SyncChangeEvent) -> Result<String, SyncStoreError>,
{
    let local = load_local_entity_tx(tx, event.entity_id)?;
    let pending_ops = load_outbox_for_entity_tx(tx, event.entity_id)?;
    let has_local_pending = !pending_ops.is_empty();

    if event.deleted {
        if has_local_pending {
            let local_content = pending_ops
                .first()
                .and_then(|o| o.submitted_content.clone())
                .or_else(|| read_local_disk_text(vault, &event.path));
            record_conflict_tx(
                tx,
                event.entity_id,
                &event.path,
                "remote deleted while local edits pending",
                local.as_ref().map(|l| l.base_revision),
                None,
                local_content.as_deref(),
                Some(event.revision),
                event.content_hash.as_deref(),
                None,
                now,
            )?;
            return Ok(true);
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
        return Ok(false);
    }

    if event.kind != EntityKind::Markdown {
        return Ok(false);
    }

    let server_content = fetch_content(event)?;
    let server_hash = sha256_prefixed(server_content.as_bytes());
    if event.content_hash.as_deref() != Some(server_hash.as_str()) {
        return Err(SyncStoreError::Integrity(format!(
            "remote event hash mismatch for {}",
            event.path
        )));
    }

    if has_local_pending {
        let local_content = read_local_disk_text(vault, &event.path).or_else(|| {
            pending_ops
                .first()
                .and_then(|o| o.submitted_content.clone())
        });
        if local_content.as_deref() != Some(server_content.as_str()) {
            record_conflict_tx(
                tx,
                event.entity_id,
                &event.path,
                "concurrent offline edit conflict",
                local.as_ref().map(|l| l.base_revision),
                pending_ops.first().and_then(|o| o.base_content.as_deref()),
                local_content.as_deref(),
                Some(event.revision),
                Some(&server_hash),
                Some(&server_content),
                now,
            )?;
            return Ok(true);
        }
    }

    if let Some(prev) = &local
        && prev.path != event.path
        && let Ok(prev_canon) = CanonicalPath::parse(&prev.path)
        && let Ok(prev_disk) = vault.resolve_existing(&prev_canon)
    {
        let _ = fs::remove_file(prev_disk);
    }

    let canonical = MarkdownPath::parse(&event.path)?.as_canonical().clone();
    write_local_markdown(vault, &canonical, server_content.as_bytes())?;
    upsert_local_entity_tx(
        tx,
        event.entity_id,
        event.kind,
        &event.path,
        event.revision,
        Some(&server_hash),
        Some(&server_hash),
        false,
        now,
    )?;
    Ok(false)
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
