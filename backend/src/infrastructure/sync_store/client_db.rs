use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::domain::sync::{
    EntityId, EntityKind, LogGenerationId, OperationId, SyncOperationPayload, SyncVaultId,
};

use super::{LocalConflictRecord, LocalOutboxEntry, SyncStoreError};

type RawLocalEntityRow = (String, i64, Option<String>, Option<String>, i64);

pub(super) struct LocalEntityRow {
    pub entity_id: EntityId,
    pub path: String,
    pub base_revision: u64,
    pub base_hash: Option<String>,
    pub working_hash: Option<String>,
    pub deleted: bool,
}

pub(super) struct PendingJournalRow {
    pub journal_id: String,
    pub operation_kind: String,
    pub entity_id: EntityId,
    pub path: String,
    pub expected_hash: Option<String>,
    pub target_hash: Option<String>,
    pub backup_content: Option<String>,
}

pub(super) type RawConflictRow = (
    String,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    String,
    i64,
);

pub(super) fn extract_conflict_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawConflictRow> {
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

pub(super) fn parse_conflict_row(
    row: RawConflictRow,
) -> Result<LocalConflictRecord, SyncStoreError> {
    let (
        conflict_id,
        raw_eid,
        path,
        reason,
        base_rev,
        base_content,
        local_content,
        server_rev,
        server_hash,
        server_content,
        created_at,
        resolved,
    ) = row;
    Ok(LocalConflictRecord {
        conflict_id,
        entity_id: EntityId::parse(&raw_eid)?,
        path,
        reason,
        base_revision: base_rev.and_then(|v| u64::try_from(v).ok()),
        base_content,
        local_content,
        server_revision: server_rev.and_then(|v| u64::try_from(v).ok()),
        server_hash,
        server_content,
        created_at,
        resolved: resolved != 0,
    })
}

pub(super) fn load_local_entities_tx(
    tx: &Connection,
) -> Result<Vec<LocalEntityRow>, SyncStoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT entity_id, path, base_revision, base_hash, working_hash, deleted
             FROM local_entities",
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        let (raw_eid, path, rev, base_hash, working_hash, del) =
            row.map_err(|err| SyncStoreError::Database(err.to_string()))?;
        out.push(LocalEntityRow {
            entity_id: EntityId::parse(&raw_eid)?,
            path,
            base_revision: u64::try_from(rev)
                .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
            base_hash,
            working_hash,
            deleted: del != 0,
        });
    }
    Ok(out)
}

pub(super) fn load_local_entity_tx(
    tx: &Connection,
    entity_id: EntityId,
) -> Result<Option<LocalEntityRow>, SyncStoreError> {
    let row: Option<RawLocalEntityRow> = tx
        .query_row(
            "SELECT path, base_revision, base_hash, working_hash, deleted
             FROM local_entities
             WHERE entity_id = ?1",
            params![entity_id.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let Some((path, rev, base_hash, working_hash, del)) = row else {
        return Ok(None);
    };
    Ok(Some(LocalEntityRow {
        entity_id,
        path,
        base_revision: u64::try_from(rev)
            .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
        base_hash,
        working_hash,
        deleted: del != 0,
    }))
}

pub(super) fn load_local_entity_by_path_tx(
    tx: &Connection,
    path: &str,
) -> Result<Option<LocalEntityRow>, SyncStoreError> {
    let row: Option<RawLocalEntityRow> = tx
        .query_row(
            "SELECT entity_id, base_revision, base_hash, working_hash, deleted
             FROM local_entities
             WHERE path = ?1 AND deleted = 0
             ORDER BY rowid DESC
             LIMIT 1",
            params![path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let Some((raw_eid, rev, base_hash, working_hash, del)) = row else {
        return Ok(None);
    };
    Ok(Some(LocalEntityRow {
        entity_id: EntityId::parse(&raw_eid)?,
        path: path.to_owned(),
        base_revision: u64::try_from(rev)
            .map_err(|_| SyncStoreError::Integrity("negative revision".into()))?,
        base_hash,
        working_hash,
        deleted: del != 0,
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_local_entity_tx(
    tx: &Connection,
    entity_id: EntityId,
    kind: EntityKind,
    path: &str,
    base_revision: u64,
    base_hash: Option<&str>,
    working_hash: Option<&str>,
    deleted: bool,
    now: &str,
) -> Result<(), SyncStoreError> {
    let rev = i64::try_from(base_revision)
        .map_err(|_| SyncStoreError::Integrity("revision overflow".into()))?;
    tx.execute(
        "INSERT INTO local_entities (
            entity_id, kind, path, base_revision, base_hash, working_hash, deleted, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(entity_id) DO UPDATE SET
            kind = excluded.kind,
            path = excluded.path,
            base_revision = excluded.base_revision,
            base_hash = excluded.base_hash,
            working_hash = excluded.working_hash,
            deleted = excluded.deleted,
            updated_at = excluded.updated_at",
        params![
            entity_id.to_string(),
            kind.as_str(),
            path,
            rev,
            base_hash,
            working_hash,
            i64::from(deleted),
            now,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn load_outbox_entity_ids_tx(
    tx: &Connection,
) -> Result<HashSet<EntityId>, SyncStoreError> {
    let mut stmt = tx
        .prepare("SELECT DISTINCT entity_id FROM local_outbox")
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(EntityId::parse(
            &row.map_err(|err| SyncStoreError::Database(err.to_string()))?,
        )?);
    }
    Ok(out)
}

pub(super) fn load_unresolved_conflict_entity_ids_tx(
    tx: &Connection,
) -> Result<HashSet<EntityId>, SyncStoreError> {
    let mut stmt = tx
        .prepare("SELECT DISTINCT entity_id FROM local_conflicts WHERE resolved = 0")
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(EntityId::parse(
            &row.map_err(|err| SyncStoreError::Database(err.to_string()))?,
        )?);
    }
    Ok(out)
}

pub(super) fn load_outbox_for_entity_tx(
    tx: &Connection,
    entity_id: EntityId,
) -> Result<Vec<LocalOutboxEntry>, SyncStoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT operation_id, payload_json, base_content, submitted_content, submitted
             FROM local_outbox
             WHERE entity_id = ?1
             ORDER BY rowid ASC",
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map(params![entity_id.to_string()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        let (raw_op, payload_json, base_content, submitted_content, submitted) =
            row.map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let payload: SyncOperationPayload = serde_json::from_str(&payload_json)
            .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
        out.push(LocalOutboxEntry {
            operation_id: OperationId::parse(&raw_op)?,
            entity_id,
            payload,
            base_content,
            submitted_content,
            submitted: submitted != 0,
        });
    }
    Ok(out)
}

pub(super) fn insert_outbox_tx(
    tx: &Connection,
    entry: &LocalOutboxEntry,
    now: &str,
) -> Result<(), SyncStoreError> {
    let payload_json = serde_json::to_string(&entry.payload)
        .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    tx.execute(
        "INSERT INTO local_outbox (
            operation_id, entity_id, payload_json, base_content, submitted_content, submitted, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            entry.operation_id.to_string(),
            entry.entity_id.to_string(),
            payload_json,
            entry.base_content,
            entry.submitted_content,
            i64::from(entry.submitted),
            now,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn replace_outbox_entry_tx(
    tx: &Connection,
    previous_operation_id: OperationId,
    updated: &LocalOutboxEntry,
    now: &str,
) -> Result<(), SyncStoreError> {
    tx.execute(
        "DELETE FROM local_outbox WHERE operation_id = ?1",
        params![previous_operation_id.to_string()],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    insert_outbox_tx(tx, updated, now)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn insert_journal_tx(
    tx: &Connection,
    journal_id: &str,
    operation_kind: &str,
    entity_id: EntityId,
    path: &str,
    expected_hash: Option<&str>,
    target_hash: Option<&str>,
    backup_content: Option<&str>,
    status: &str,
    now: &str,
) -> Result<(), SyncStoreError> {
    tx.execute(
        "INSERT INTO local_journal (
            journal_id, operation_kind, entity_id, path, expected_hash, target_hash,
            backup_content, status, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            journal_id,
            operation_kind,
            entity_id.to_string(),
            path,
            expected_hash,
            target_hash,
            backup_content,
            status,
            now,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn update_journal_status_tx(
    tx: &Connection,
    journal_id: &str,
    status: &str,
    now: &str,
) -> Result<(), SyncStoreError> {
    tx.execute(
        "UPDATE local_journal SET status = ?1, updated_at = ?2 WHERE journal_id = ?3",
        params![status, now, journal_id],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn load_pending_journals_tx(
    tx: &Connection,
) -> Result<Vec<PendingJournalRow>, SyncStoreError> {
    let mut stmt = tx
        .prepare(
            "SELECT journal_id, operation_kind, entity_id, path, expected_hash, target_hash, backup_content
             FROM local_journal
             WHERE status = 'pending'
             ORDER BY rowid ASC",
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = Vec::new();
    for row in rows {
        let (journal_id, operation_kind, raw_eid, path, expected_hash, target_hash, backup_content) =
            row.map_err(|err| SyncStoreError::Database(err.to_string()))?;
        out.push(PendingJournalRow {
            journal_id,
            operation_kind,
            entity_id: EntityId::parse(&raw_eid)?,
            path,
            expected_hash,
            target_hash,
            backup_content,
        });
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_conflict_tx(
    tx: &Connection,
    entity_id: EntityId,
    path: &str,
    reason: &str,
    base_revision: Option<u64>,
    base_content: Option<&str>,
    local_content: Option<&str>,
    server_revision: Option<u64>,
    server_hash: Option<&str>,
    server_content: Option<&str>,
    now: &str,
) -> Result<(), SyncStoreError> {
    let base_rev_i64 = base_revision.and_then(|v| i64::try_from(v).ok());
    let server_rev_i64 = server_revision.and_then(|v| i64::try_from(v).ok());

    let existing_conflict_id: Option<String> = tx
        .query_row(
            "SELECT conflict_id
             FROM local_conflicts
             WHERE entity_id = ?1 AND resolved = 0
             ORDER BY rowid DESC
             LIMIT 1",
            params![entity_id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;

    if let Some(conflict_id) = existing_conflict_id {
        tx.execute(
            "UPDATE local_conflicts
             SET path = ?1,
                 reason = ?2,
                 base_revision = COALESCE(?3, base_revision),
                 base_content = COALESCE(?4, base_content),
                 local_content = COALESCE(?5, local_content),
                 server_revision = COALESCE(?6, server_revision),
                 server_hash = COALESCE(?7, server_hash),
                 server_content = COALESCE(?8, server_content)
             WHERE conflict_id = ?9",
            params![
                path,
                reason,
                base_rev_i64,
                base_content,
                local_content,
                server_rev_i64,
                server_hash,
                server_content,
                conflict_id,
            ],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        return Ok(());
    }

    let conflict_id = Uuid::now_v7().hyphenated().to_string();
    tx.execute(
        "INSERT INTO local_conflicts (
            conflict_id, entity_id, path, reason, base_revision, base_content,
            local_content, server_revision, server_hash, server_content, created_at, resolved
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0)",
        params![
            conflict_id,
            entity_id.to_string(),
            path,
            reason,
            base_rev_i64,
            base_content,
            local_content,
            server_rev_i64,
            server_hash,
            server_content,
            now,
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

pub(super) fn save_cursor_tx(
    tx: &Connection,
    sync_vault_id: SyncVaultId,
    log_generation: LogGenerationId,
    last_seq: u64,
    now: &str,
) -> Result<(), SyncStoreError> {
    let seq_i64 =
        i64::try_from(last_seq).map_err(|_| SyncStoreError::Integrity("cursor overflow".into()))?;
    tx.execute(
        "INSERT INTO local_sync_cursor (id, sync_vault_id, log_generation, last_seq, updated_at)
         VALUES (1, ?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET
            sync_vault_id = excluded.sync_vault_id,
            log_generation = excluded.log_generation,
            last_seq = excluded.last_seq,
            updated_at = excluded.updated_at",
        params![
            sync_vault_id.to_string(),
            log_generation.to_string(),
            seq_i64,
            now
        ],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}
