use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::{
    domain::{
        path::{AttachmentPath, CanonicalPath, MarkdownPath},
        sync::{
            DeviceId, EntityId, EntityKind, OperationId, SyncChangeEvent, SyncConflictDetails,
            SyncEntityRecord, SyncOperationPayload, SyncOperationReceipt, case_fold_path_key,
        },
    },
    infrastructure::{object_storage::ObjectSummary, vault::VaultRoot},
};

use super::{CachedVaultFileStat, SyncStoreError, now_rfc3339};

const RACY_MTIME_WINDOW: Duration = Duration::from_secs(2);

pub(super) enum ScannedVaultFile {
    Unchanged {
        kind: EntityKind,
        size_bytes: u64,
        modified: SystemTime,
        content_hash: String,
    },
    Loaded {
        kind: EntityKind,
        size_bytes: u64,
        modified: Option<SystemTime>,
        bytes: Vec<u8>,
    },
}

pub(super) struct EntityMutation {
    pub entity_id: EntityId,
    pub kind: EntityKind,
    pub path: String,
    pub revision: u64,
    pub content_hash: Option<String>,
    pub size_bytes: u64,
    pub deleted: bool,
    pub trashed_path: Option<String>,
    pub operation_id: Option<OperationId>,
    pub device_id: Option<DeviceId>,
    pub timestamp: String,
}

pub(super) fn object_virtual_sync_path(summary: &ObjectSummary) -> String {
    if summary.scope_root.is_empty() {
        format!("_objects/{}.ink.json", summary.object_id)
    } else {
        format!(
            "{}/_objects/{}.ink.json",
            summary.scope_root, summary.object_id
        )
    }
}

pub(super) fn ensure_no_case_path_collision_tx(
    tx: &Connection,
    path: &str,
    ignore_entity: Option<EntityId>,
) -> Result<(), SyncStoreError> {
    let key = case_fold_path_key(path);
    let conflict: Option<(String, String, i64, Option<String>)> = tx
        .query_row(
            "SELECT entity_id, path, revision, content_hash
             FROM sync_entities
             WHERE deleted = 0 AND case_path_key = ?1",
            params![key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    if let Some((raw_id, existing_path, rev, hash)) = conflict {
        let existing_id = EntityId::parse(&raw_id)?;
        if ignore_entity != Some(existing_id) {
            return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
                reason: "path collision (case-insensitive portable path conflict)".into(),
                entity_id: Some(existing_id),
                current_revision: u64::try_from(rev).ok(),
                current_hash: hash,
                current_path: Some(existing_path),
                deleted: Some(false),
            })));
        }
    }
    Ok(())
}

pub(super) fn resolve_or_create_parents(
    vault: &VaultRoot,
    canonical: &CanonicalPath,
) -> Result<PathBuf, SyncStoreError> {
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
    vault
        .resolve_parent_for_create(canonical)
        .map_err(|err| SyncStoreError::Integrity(err.to_string()))
}

pub(super) fn write_atomic_file(target: &Path, bytes: &[u8]) -> Result<(), SyncStoreError> {
    let parent = target
        .parent()
        .ok_or_else(|| SyncStoreError::Integrity("missing parent directory".into()))?;
    let temp = parent.join(format!(
        ".sync-{}-{}.tmp",
        std::process::id(),
        EntityId::generate()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_res?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scan_vault_files_incremental(
    dir: &Path,
    segments: &mut Vec<String>,
    max_markdown_bytes: u64,
    max_attachment_bytes: u64,
    stat_cache: &HashMap<String, CachedVaultFileStat>,
    now: SystemTime,
    out: &mut BTreeMap<String, ScannedVaultFile>,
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
            scan_vault_files_incremental(
                &entry.path(),
                segments,
                max_markdown_bytes,
                max_attachment_bytes,
                stat_cache,
                now,
                out,
            )?;
        } else if meta.is_file() {
            let rel = segments.join("/");
            let file_len = meta.len();
            let modified = meta.modified().ok();
            let is_md = Path::new(&name).extension().is_some_and(|ext| ext == "md");
            let detected_kind = if is_md {
                (file_len <= max_markdown_bytes && MarkdownPath::parse(&rel).is_ok())
                    .then_some(EntityKind::Markdown)
            } else {
                (file_len <= max_attachment_bytes && AttachmentPath::parse(&rel).is_ok())
                    .then_some(EntityKind::Attachment)
            };

            if let Some(kind) = detected_kind {
                if let Some(mod_time) = modified
                    && now
                        .duration_since(mod_time)
                        .is_ok_and(|elapsed| elapsed >= RACY_MTIME_WINDOW)
                    && let Some(cached) = stat_cache.get(&rel)
                    && cached.kind == kind
                    && cached.size_bytes == file_len
                    && cached.modified == mod_time
                {
                    out.insert(
                        rel,
                        ScannedVaultFile::Unchanged {
                            kind,
                            size_bytes: file_len,
                            modified: mod_time,
                            content_hash: cached.content_hash.clone(),
                        },
                    );
                } else if let Ok(bytes) = fs::read(entry.path())
                    && (kind != EntityKind::Markdown || std::str::from_utf8(&bytes).is_ok())
                {
                    out.insert(
                        rel,
                        ScannedVaultFile::Loaded {
                            kind,
                            size_bytes: bytes.len() as u64,
                            modified,
                            bytes,
                        },
                    );
                }
            }
        }
        segments.pop();
    }
    Ok(())
}

pub(super) fn upsert_entity_and_change(
    tx: &Connection,
    m: &EntityMutation,
) -> Result<u64, SyncStoreError> {
    let entity_id_str = m.entity_id.to_string();
    let kind_str = m.kind.as_str();
    let case_key = case_fold_path_key(&m.path);
    let revision = i64::try_from(m.revision)
        .map_err(|_| SyncStoreError::Integrity("revision overflow".into()))?;
    let size_bytes = i64::try_from(m.size_bytes)
        .map_err(|_| SyncStoreError::Integrity("size overflow".into()))?;
    let deleted = i64::from(m.deleted);

    tx.execute(
        "INSERT INTO sync_entities (
            entity_id, kind, path, case_path_key, revision, content_hash, size_bytes,
            deleted, trashed_path, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(entity_id) DO UPDATE SET
            kind = excluded.kind,
            path = excluded.path,
            case_path_key = excluded.case_path_key,
            revision = excluded.revision,
            content_hash = excluded.content_hash,
            size_bytes = excluded.size_bytes,
            deleted = excluded.deleted,
            trashed_path = excluded.trashed_path,
            updated_at = excluded.updated_at",
        params![
            entity_id_str,
            kind_str,
            m.path,
            case_key,
            revision,
            m.content_hash,
            size_bytes,
            deleted,
            m.trashed_path,
            m.timestamp,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;

    tx.execute(
        "INSERT INTO sync_changes (
            entity_id, kind, path, revision, content_hash, size_bytes,
            deleted, trashed_path, operation_id, device_id, recorded_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            entity_id_str,
            kind_str,
            m.path,
            revision,
            m.content_hash,
            size_bytes,
            deleted,
            m.trashed_path,
            m.operation_id.map(|id| id.to_string()),
            m.device_id.map(|id| id.to_string()),
            m.timestamp,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;

    u64::try_from(tx.last_insert_rowid())
        .map_err(|_| SyncStoreError::Integrity("negative change seq".into()))
}

pub(super) fn find_receipt_tx(
    tx: &Connection,
    account_id: &str,
    device_id: DeviceId,
    operation_id: OperationId,
) -> Result<Option<(String, SyncOperationReceipt)>, SyncStoreError> {
    type RawReceipt = (
        String,
        String,
        String,
        i64,
        String,
        Option<String>,
        i64,
        Option<String>,
        i64,
    );
    let row: Option<RawReceipt> = tx
        .query_row(
            "SELECT payload_sha256, entity_id, kind, revision, path, content_hash,
                    deleted, trashed_path, change_seq
             FROM sync_receipts
             WHERE account_id = ?1 AND device_id = ?2 AND operation_id = ?3",
            params![account_id, device_id.to_string(), operation_id.to_string()],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let Some((digest, raw_eid, raw_kind, rev, path, hash, del, trash, seq)) = row else {
        return Ok(None);
    };
    let receipt = SyncOperationReceipt {
        operation_id,
        entity_id: EntityId::parse(&raw_eid)?,
        kind: EntityKind::parse(&raw_kind).map_err(|e| SyncStoreError::Integrity(e.to_owned()))?,
        revision: u64::try_from(rev)
            .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
        path,
        content_hash: hash,
        deleted: del != 0,
        trashed_path: trash,
        change_seq: u64::try_from(seq)
            .map_err(|_| SyncStoreError::Integrity("negative seq".into()))?,
        replayed: true,
    };
    Ok(Some((digest, receipt)))
}

pub(super) fn insert_receipt_tx(
    tx: &Connection,
    account_id: &str,
    device_id: DeviceId,
    payload_sha256: &str,
    receipt: &SyncOperationReceipt,
) -> Result<(), SyncStoreError> {
    let rev = i64::try_from(receipt.revision)
        .map_err(|_| SyncStoreError::Integrity("revision overflow".into()))?;
    let seq = i64::try_from(receipt.change_seq)
        .map_err(|_| SyncStoreError::Integrity("seq overflow".into()))?;
    tx.execute(
        "INSERT INTO sync_receipts (
            account_id, device_id, operation_id, payload_sha256, entity_id, kind,
            revision, path, content_hash, deleted, trashed_path, change_seq, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            account_id,
            device_id.to_string(),
            receipt.operation_id.to_string(),
            payload_sha256,
            receipt.entity_id.to_string(),
            receipt.kind.as_str(),
            rev,
            receipt.path,
            receipt.content_hash,
            i64::from(receipt.deleted),
            receipt.trashed_path,
            seq,
            now_rfc3339(),
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn compute_operation_digest(
    payload: &SyncOperationPayload,
) -> Result<String, SyncStoreError> {
    let bytes =
        serde_json::to_vec(payload).map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

pub(super) fn latest_change_seq_tx(conn: &Connection) -> Result<u64, SyncStoreError> {
    let max_seq: Option<i64> = conn
        .query_row("SELECT MAX(seq) FROM sync_changes", [], |r| r.get(0))
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    match max_seq {
        Some(v) => u64::try_from(v).map_err(|_| SyncStoreError::Integrity("negative seq".into())),
        None => Ok(0),
    }
}

type RawEntityRow = (
    String,
    String,
    String,
    i64,
    Option<String>,
    i64,
    i64,
    Option<String>,
    String,
);

fn extract_entity_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawEntityRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
    ))
}

fn parse_entity_row(row: RawEntityRow) -> Result<SyncEntityRecord, SyncStoreError> {
    let (raw_id, raw_kind, path, rev, hash, size, del, trash, updated_at) = row;
    Ok(SyncEntityRecord {
        entity_id: EntityId::parse(&raw_id)?,
        kind: EntityKind::parse(&raw_kind).map_err(|e| SyncStoreError::Integrity(e.to_owned()))?,
        path,
        revision: u64::try_from(rev)
            .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
        content_hash: hash,
        size_bytes: u64::try_from(size)
            .map_err(|_| SyncStoreError::Integrity("negative size".into()))?,
        deleted: del != 0,
        trashed_path: trash,
        updated_at,
    })
}

pub(super) fn load_all_entities_tx(
    conn: &Connection,
) -> Result<Vec<SyncEntityRecord>, SyncStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT entity_id, kind, path, revision, content_hash, size_bytes,
                    deleted, trashed_path, updated_at
             FROM sync_entities",
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], extract_entity_row)
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(parse_entity_row(
            row.map_err(|err| SyncStoreError::Database(err.to_string()))?,
        )?);
    }
    Ok(out)
}

pub(super) fn load_entity_by_id_tx(
    conn: &Connection,
    entity_id: EntityId,
) -> Result<Option<SyncEntityRecord>, SyncStoreError> {
    let row = conn
        .query_row(
            "SELECT entity_id, kind, path, revision, content_hash, size_bytes,
                    deleted, trashed_path, updated_at
             FROM sync_entities
             WHERE entity_id = ?1",
            params![entity_id.to_string()],
            extract_entity_row,
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    row.map(parse_entity_row).transpose()
}

pub(super) type RawChangeRow = (
    i64,
    String,
    String,
    String,
    i64,
    Option<String>,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

pub(super) fn extract_change_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawChangeRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
    ))
}

pub(super) fn parse_change_row(row: RawChangeRow) -> Result<SyncChangeEvent, SyncStoreError> {
    let (seq, raw_eid, raw_kind, path, rev, hash, size, del, trash, op, dev, recorded_at) = row;
    Ok(SyncChangeEvent {
        seq: u64::try_from(seq).map_err(|_| SyncStoreError::Integrity("negative seq".into()))?,
        entity_id: EntityId::parse(&raw_eid)?,
        kind: EntityKind::parse(&raw_kind).map_err(|e| SyncStoreError::Integrity(e.to_owned()))?,
        path,
        revision: u64::try_from(rev)
            .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
        content_hash: hash,
        size_bytes: u64::try_from(size)
            .map_err(|_| SyncStoreError::Integrity("negative size".into()))?,
        deleted: del != 0,
        trashed_path: trash,
        operation_id: op.as_deref().map(OperationId::parse).transpose()?,
        device_id: dev.as_deref().map(DeviceId::parse).transpose()?,
        recorded_at,
    })
}
