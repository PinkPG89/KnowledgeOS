use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    domain::{
        path::MarkdownPath,
        sync::{
            EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent, SyncEntityRecord,
            SyncOperationPayload, SyncOperationReceipt, SyncVaultId,
        },
    },
    infrastructure::vault::VaultRoot,
};

use super::{
    LocalConflictRecord, LocalOutboxEntry, LocalSyncCursor, SyncStore, SyncStoreError,
    client_db::{
        LocalEntityRow, complete_journal_tx, extract_conflict_row, insert_journal_tx,
        insert_outbox_tx, load_local_entities_tx, load_local_entity_tx, load_outbox_entity_ids_tx,
        parse_conflict_row, record_conflict_tx, save_cursor_tx, upsert_local_entity_tx,
    },
    client_disk::{
        apply_single_remote_event, enqueue_disk_file_change, enqueue_missing_trash,
        read_local_disk_text, scan_local_markdown, write_local_markdown,
    },
    now_rfc3339, sha256_prefixed,
};

/// 로컬 동기화 충돌을 해결하는 사용자 선택입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    /// 로컬 작업본을 유지하고 최신 서버 revision을 기준으로 새 동기화 작업을 outbox에 적재합니다.
    KeepLocal,
    /// 서버 최신본으로 로컬 파일을 덮어쓰고 해당 엔티티의 미전송 outbox를 정리합니다.
    AcceptServer,
}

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
            .query_map([], extract_conflict_row)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(parse_conflict_row(
                row.map_err(|err| SyncStoreError::Database(err.to_string()))?,
            )?);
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
