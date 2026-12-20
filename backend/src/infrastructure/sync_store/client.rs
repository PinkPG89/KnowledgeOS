use std::{collections::BTreeMap, fs, path::Path};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 로컬 동기화 충돌을 해결하는 사용자 선택입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    /// 로컬 작업본을 유지하고 최신 서버 revision을 기준으로 새 동기화 작업을 outbox에 적재합니다.
    KeepLocal,
    /// 서버 최신본으로 로컬 파일을 덮어쓰고 해당 엔티티의 미전송 outbox를 정리합니다.
    AcceptServer,
}

use crate::{
    domain::{
        path::{CanonicalPath, MarkdownPath},
        sync::{
            EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent, SyncEntityRecord,
            SyncOperationPayload, SyncOperationReceipt, SyncVaultId,
        },
    },
    infrastructure::vault::VaultRoot,
};

use super::{
    LocalConflictRecord, LocalOutboxEntry, LocalSyncCursor, SyncStore, SyncStoreError, now_rfc3339,
    sha256_prefixed,
};

impl SyncStore {
    /// 마지막으로 확정된 로컬 동기화 커서를 불러옵니다.
    ///
    /// # Errors
    ///
    /// DB 조회 또는 UUID 파싱에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn load_local_cursor(&self) -> Result<Option<LocalSyncCursor>, SyncStoreError> {
        let conn = self.lock_conn()?;
        let row: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT sync_vault_id, log_generation, last_seq FROM local_sync_cursor WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let Some((raw_vault, raw_gen, seq)) = row else {
            return Ok(None);
        };
        Ok(Some(LocalSyncCursor {
            sync_vault_id: SyncVaultId::parse(&raw_vault)?,
            log_generation: LogGenerationId::parse(&raw_gen)?,
            last_seq: u64::try_from(seq)
                .map_err(|_| SyncStoreError::Integrity("negative cursor".into()))?,
        }))
    }

    /// 중앙 서버 스냅샷을 로컬 Vault에 journal 기반으로 적용하고 `local_entities`·커서를 확정합니다.
    ///
    /// # Errors
    ///
    /// 파일 쓰기 또는 DB 트랜잭션에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn apply_snapshot_to_local<F>(
        &self,
        vault: &VaultRoot,
        sync_vault_id: SyncVaultId,
        log_generation: LogGenerationId,
        snapshot_cursor: u64,
        entities: &[SyncEntityRecord],
        mut fetch_content: F,
    ) -> Result<(), SyncStoreError>
    where
        F: FnMut(&SyncEntityRecord) -> Result<String, SyncStoreError>,
    {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let now = now_rfc3339();
        for entity in entities {
            if entity.deleted || entity.kind != EntityKind::Markdown {
                continue;
            }
            let content = fetch_content(entity)?;
            let actual_hash = sha256_prefixed(content.as_bytes());
            if entity.content_hash.as_deref() != Some(actual_hash.as_str()) {
                return Err(SyncStoreError::Integrity(format!(
                    "snapshot content hash mismatch for {}",
                    entity.path
                )));
            }
            let journal_id = Uuid::now_v7().hyphenated().to_string();
            insert_journal_tx(
                &tx,
                &journal_id,
                "snapshot_apply",
                entity.entity_id,
                None,
                Some(&actual_hash),
                None,
                "pending",
                &now,
            )?;

            let canonical = MarkdownPath::parse(&entity.path)?.as_canonical().clone();
            write_local_markdown(vault, &canonical, content.as_bytes())?;

            tx.execute(
                "INSERT INTO local_entities (
                    entity_id, kind, path, base_revision, base_hash, working_hash, deleted, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
                 ON CONFLICT(entity_id) DO UPDATE SET
                    path = excluded.path,
                    base_revision = excluded.base_revision,
                    base_hash = excluded.base_hash,
                    working_hash = excluded.working_hash,
                    deleted = 0,
                    updated_at = excluded.updated_at",
                params![
                    entity.entity_id.to_string(),
                    entity.kind.as_str(),
                    entity.path,
                    i64::try_from(entity.revision)
                        .map_err(|_| SyncStoreError::Integrity("revision overflow".into()))?,
                    actual_hash,
                    actual_hash,
                    now,
                ],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

            complete_journal_tx(&tx, &journal_id, &now)?;
        }

        save_cursor_tx(&tx, sync_vault_id, log_generation, snapshot_cursor, &now)?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(())
    }

    /// 로컬 디스크의 생성·수정·삭제를 감지해 불변 스냅샷과 함께 `local_outbox`에 영속 적재합니다.
    ///
    /// # Errors
    ///
    /// 디스크 스캔 또는 DB 기록에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn scan_local_disk_into_outbox(
        &self,
        vault: &VaultRoot,
        max_markdown_bytes: u64,
    ) -> Result<Vec<LocalOutboxEntry>, SyncStoreError> {
        let mut disk_files: BTreeMap<String, String> = BTreeMap::new();
        scan_local_markdown(
            vault.canonical_path(),
            &mut Vec::new(),
            max_markdown_bytes,
            &mut disk_files,
        )?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let existing = load_local_entities_tx(&tx)?;
        let pending_entities = load_outbox_entity_ids_tx(&tx)?;
        let mut by_path: BTreeMap<String, LocalEntityRow> = BTreeMap::new();
        for row in existing {
            if !row.deleted {
                by_path.insert(row.path.clone(), row);
            }
        }

        let now = now_rfc3339();
        let mut created_entries = Vec::new();

        for (path, content) in &disk_files {
            if let Some(entry) =
                enqueue_disk_file_change(&tx, &mut by_path, &pending_entities, path, content, &now)?
            {
                created_entries.push(entry);
            }
        }

        for (_, missing) in by_path {
            if pending_entities.contains(&missing.entity_id) || missing.base_revision == 0 {
                continue;
            }
            let entry = enqueue_missing_trash(&tx, &missing, &now)?;
            created_entries.push(entry);
        }

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(created_entries)
    }

    /// 원격 변경 이벤트를 로컬 Vault에 적용합니다.
    ///
    /// 로컬 미전송 편집과 충돌하는 엔티티는 덮어쓰지 않고 로컬 작업 파일을 유지한 채
    /// `local_conflicts`에 서버 최신 revision과 로컬 초안을 함께 영속 보존한 뒤 커서를 전진시킵니다.
    ///
    /// # Errors
    ///
    /// 파일/DB 작업에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn apply_remote_events_to_local<F>(
        &self,
        vault: &VaultRoot,
        sync_vault_id: SyncVaultId,
        log_generation: LogGenerationId,
        next_cursor: u64,
        events: &[SyncChangeEvent],
        mut fetch_content: F,
    ) -> Result<usize, SyncStoreError>
    where
        F: FnMut(&SyncChangeEvent) -> Result<String, SyncStoreError>,
    {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let now = now_rfc3339();
        let mut conflicts_recorded = 0usize;

        for event in events {
            if apply_single_remote_event(&tx, vault, event, &now, &mut fetch_content)? {
                conflicts_recorded += 1;
            }
        }

        save_cursor_tx(&tx, sync_vault_id, log_generation, next_cursor, &now)?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(conflicts_recorded)
    }

    /// 서버에 제출한 작업의 확정 영수증을 반영해 outbox를 정리하고 base revision을 갱신합니다.
    ///
    /// # Errors
    ///
    /// DB 갱신에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn record_push_receipt(
        &self,
        receipt: &SyncOperationReceipt,
    ) -> Result<(), SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let now = now_rfc3339();
        tx.execute(
            "DELETE FROM local_outbox WHERE operation_id = ?1",
            params![receipt.operation_id.to_string()],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        upsert_local_entity_tx(
            &tx,
            receipt.entity_id,
            receipt.kind,
            &receipt.path,
            receipt.revision,
            receipt.content_hash.as_deref(),
            receipt.content_hash.as_deref(),
            receipt.deleted,
            &now,
        )?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(())
    }

    /// 서버 push가 충돌로 거부된 경우 로컬 작업본을 유지한 채 `local_conflicts`에 보존합니다.
    ///
    /// # Errors
    ///
    /// DB 기록에 실패하면 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn record_push_conflict(
        &self,
        operation_id: OperationId,
        entity_id: EntityId,
        path: &str,
        reason: &str,
        local_content: Option<&str>,
        server_revision: Option<u64>,
        server_hash: Option<&str>,
        server_content: Option<&str>,
    ) -> Result<(), SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let local = load_local_entity_tx(&tx, entity_id)?;
        let now = now_rfc3339();
        record_conflict_tx(
            &tx,
            entity_id,
            path,
            reason,
            local.map(|l| l.base_revision),
            None,
            local_content,
            server_revision,
            server_hash,
            server_content,
            &now,
        )?;
        tx.execute(
            "DELETE FROM local_outbox WHERE operation_id = ?1",
            params![operation_id.to_string()],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(())
    }

    /// 전송 대기 중인 로컬 outbox 목록을 시간순으로 조회합니다.
    ///
    /// # Errors
    ///
    /// DB 조회 또는 역직렬화에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn list_local_outbox(&self) -> Result<Vec<LocalOutboxEntry>, SyncStoreError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT operation_id, entity_id, payload_json, base_content, submitted_content, submitted
                 FROM local_outbox
                 ORDER BY rowid ASC",
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_op, raw_eid, payload_json, base_content, submitted_content, submitted) =
                row.map_err(|err| SyncStoreError::Database(err.to_string()))?;
            let payload: SyncOperationPayload = serde_json::from_str(&payload_json)
                .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
            out.push(LocalOutboxEntry {
                operation_id: OperationId::parse(&raw_op)?,
                entity_id: EntityId::parse(&raw_eid)?,
                payload,
                base_content,
                submitted_content,
                submitted: submitted != 0,
            });
        }
        Ok(out)
    }

    /// 영속 보존된 로컬 충돌 목록을 조회합니다.
    ///
    /// # Errors
    ///
    /// DB 조회에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn list_local_conflicts(&self) -> Result<Vec<LocalConflictRecord>, SyncStoreError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT conflict_id, entity_id, path, reason, base_revision, base_content,
                        local_content, server_revision, server_hash, server_content, created_at, resolved
                 FROM local_conflicts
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
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, i64>(11)?,
                ))
            })
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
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
            ) = row.map_err(|err| SyncStoreError::Database(err.to_string()))?;
            out.push(LocalConflictRecord {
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
            });
        }
        Ok(out)
    }

    /// 미해결 충돌을 사용자의 명시적 선택(`keep_local` 또는 `accept_server`)으로 해결합니다.
    ///
    /// # Errors
    ///
    /// 해당 엔티티의 미해결 충돌이 없거나 파일·DB 쓰기에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn resolve_local_conflict(
        &self,
        vault: &VaultRoot,
        entity_id: EntityId,
        resolution: ConflictResolution,
    ) -> Result<LocalConflictRecord, SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let row = tx
            .query_row(
                "SELECT conflict_id, entity_id, path, reason, base_revision, base_content,
                        local_content, server_revision, server_hash, server_content, created_at, resolved
                 FROM local_conflicts
                 WHERE entity_id = ?1 AND resolved = 0
                 ORDER BY rowid DESC
                 LIMIT 1",
                params![entity_id.to_string()],
                extract_conflict_row,
            )
            .optional()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?
            .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
        let mut record = parse_conflict_row(row)?;
        let now = now_rfc3339();
        let canonical = MarkdownPath::parse(&record.path)?.as_canonical().clone();

        tx.execute(
            "DELETE FROM local_outbox WHERE entity_id = ?1",
            params![entity_id.to_string()],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        match resolution {
            ConflictResolution::AcceptServer => {
                let server_text = record.server_content.as_deref().ok_or_else(|| {
                    SyncStoreError::Integrity("conflict has no server_content to accept".into())
                })?;
                let server_hash = record
                    .server_hash
                    .clone()
                    .unwrap_or_else(|| sha256_prefixed(server_text.as_bytes()));
                let server_rev = record.server_revision.unwrap_or(1);
                write_local_markdown(vault, &canonical, server_text.as_bytes())?;
                upsert_local_entity_tx(
                    &tx,
                    entity_id,
                    EntityKind::Markdown,
                    &record.path,
                    server_rev,
                    Some(&server_hash),
                    Some(&server_hash),
                    false,
                    &now,
                )?;
            }
            ConflictResolution::KeepLocal => {
                let local_text = read_local_disk_text(vault, &record.path)
                    .or_else(|| record.local_content.clone())
                    .ok_or_else(|| {
                        SyncStoreError::Integrity("conflict has no local content to keep".into())
                    })?;
                let local_hash = sha256_prefixed(local_text.as_bytes());
                let server_rev = record.server_revision.unwrap_or(1);
                let server_hash = record.server_hash.clone().unwrap_or_default();
                write_local_markdown(vault, &canonical, local_text.as_bytes())?;
                upsert_local_entity_tx(
                    &tx,
                    entity_id,
                    EntityKind::Markdown,
                    &record.path,
                    server_rev,
                    Some(&server_hash),
                    Some(&local_hash),
                    false,
                    &now,
                )?;
                let entry = LocalOutboxEntry {
                    operation_id: OperationId::generate(),
                    entity_id,
                    payload: SyncOperationPayload::Replace {
                        entity_id,
                        base_revision: server_rev,
                        base_hash: server_hash,
                        content_utf8: local_text.clone(),
                    },
                    base_content: record.server_content.clone(),
                    submitted_content: Some(local_text),
                    submitted: false,
                };
                insert_outbox_tx(&tx, &entry, &now)?;
            }
        }

        tx.execute(
            "UPDATE local_conflicts SET resolved = 1 WHERE entity_id = ?1 AND resolved = 0",
            params![entity_id.to_string()],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        record.resolved = true;
        Ok(record)
    }

    /// `409 resnapshot_required` 수신 시 로컬 커서를 초기화해 다음 동기화에서 재스냅샷을 받도록 합니다.
    ///
    /// 미전송 `local_outbox`와 `local_conflicts`는 보존합니다.
    ///
    /// # Errors
    ///
    /// DB 갱신에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn reset_local_cursor_for_resnapshot(&self) -> Result<(), SyncStoreError> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM local_sync_cursor", [])
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(())
    }
}

type RawConflictRow = (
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

fn extract_conflict_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawConflictRow> {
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

fn parse_conflict_row(row: RawConflictRow) -> Result<LocalConflictRecord, SyncStoreError> {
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

fn enqueue_disk_file_change(
    tx: &Connection,
    by_path: &mut BTreeMap<String, LocalEntityRow>,
    pending_entities: &std::collections::HashSet<EntityId>,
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

fn enqueue_missing_trash(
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

fn apply_single_remote_event<F>(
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

type RawLocalEntityRow = (String, i64, Option<String>, Option<String>, i64);

struct LocalEntityRow {
    entity_id: EntityId,
    path: String,
    base_revision: u64,
    base_hash: Option<String>,
    working_hash: Option<String>,
    deleted: bool,
}

fn load_local_entities_tx(tx: &Connection) -> Result<Vec<LocalEntityRow>, SyncStoreError> {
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

fn load_local_entity_tx(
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

#[allow(clippy::too_many_arguments)]
fn upsert_local_entity_tx(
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

fn load_outbox_entity_ids_tx(
    tx: &Connection,
) -> Result<std::collections::HashSet<EntityId>, SyncStoreError> {
    let mut stmt = tx
        .prepare("SELECT DISTINCT entity_id FROM local_outbox")
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut out = std::collections::HashSet::new();
    for row in rows {
        out.insert(EntityId::parse(
            &row.map_err(|err| SyncStoreError::Database(err.to_string()))?,
        )?);
    }
    Ok(out)
}

fn load_outbox_for_entity_tx(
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

fn insert_outbox_tx(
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

#[allow(clippy::too_many_arguments)]
fn insert_journal_tx(
    tx: &Connection,
    journal_id: &str,
    operation_kind: &str,
    entity_id: EntityId,
    expected_hash: Option<&str>,
    target_hash: Option<&str>,
    backup_content: Option<&str>,
    status: &str,
    now: &str,
) -> Result<(), SyncStoreError> {
    tx.execute(
        "INSERT INTO local_journal (
            journal_id, operation_kind, entity_id, expected_hash, target_hash,
            backup_content, status, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            journal_id,
            operation_kind,
            entity_id.to_string(),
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

fn complete_journal_tx(tx: &Connection, journal_id: &str, now: &str) -> Result<(), SyncStoreError> {
    tx.execute(
        "UPDATE local_journal SET status = 'completed', updated_at = ?1 WHERE journal_id = ?2",
        params![now, journal_id],
    )
    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_conflict_tx(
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
    let conflict_id = Uuid::now_v7().hyphenated().to_string();
    let base_rev_i64 = base_revision.and_then(|v| i64::try_from(v).ok());
    let server_rev_i64 = server_revision.and_then(|v| i64::try_from(v).ok());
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

fn save_cursor_tx(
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

fn write_local_markdown(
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

fn read_local_disk_text(vault: &VaultRoot, path: &str) -> Option<String> {
    let canonical = CanonicalPath::parse(path).ok()?;
    let resolved = vault.resolve_existing(&canonical).ok()?;
    fs::read_to_string(resolved).ok()
}

fn scan_local_markdown(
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
