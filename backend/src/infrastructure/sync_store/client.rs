use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
    LocalConflictRecord, LocalOutboxEntry, LocalSyncCursor, SyncStore, SyncStoreError,
    client_db::{
        LocalEntityRow, extract_conflict_row, insert_journal_tx, insert_outbox_tx,
        load_local_entities_tx, load_local_entity_by_path_tx, load_local_entity_tx,
        load_outbox_entity_ids_tx, load_outbox_for_entity_tx, load_pending_journals_tx,
        load_unresolved_conflict_entity_ids_tx, parse_conflict_row, record_conflict_tx,
        save_cursor_tx, update_journal_status_tx, upsert_local_entity_tx,
    },
    client_disk::{
        LocalDiskFile, RemoteEventOutcome, enqueue_disk_file_change, enqueue_missing_trash,
        prepare_single_remote_event, read_local_disk_file, scan_local_markdown,
        write_local_markdown,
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

/// 기동 시 미완료 선행 journal(`local_journal.status = 'pending'`)을 복구한 결과 집계입니다.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct JournalRecoveryReport {
    pub applied: usize,
    pub rolled_back: usize,
    pub quarantined: usize,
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

    /// 기동 시 중단된 선행 저널(`status = 'pending'`)을 디스크 원본 해시와 대조해 복구합니다.
    ///
    /// - 디스크 해시가 `target_hash`와 일치하면 파일 교체 직후 DB 커밋 전 중단으로 판정해 `recovered_applied`로 마무리합니다.
    /// - 디스크 해시가 `expected_hash`와 일치하면 파일 교체 전 중단으로 판정해 `recovered_rolled_back`으로 마무리합니다.
    /// - 둘 다 일치하지 않으면 외부 편집이 겹친 상태이므로 디스크를 덮어쓰지 않고 `local_conflicts`에 격리한 뒤 `quarantined`로 기록합니다.
    ///
    /// # Errors
    ///
    /// DB 조회 또는 갱신에 실패하면 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_lines)]
    pub fn recover_incomplete_local_journals(
        &self,
        vault: &VaultRoot,
    ) -> Result<JournalRecoveryReport, SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let pending = load_pending_journals_tx(&tx)?;
        let now = now_rfc3339();
        let mut report = JournalRecoveryReport::default();

        for entry in pending {
            let disk_state = if entry.path.is_empty() {
                LocalDiskFile::Missing
            } else {
                read_local_disk_file(vault, &entry.path)
            };

            if entry.operation_kind == "remote_delete" && entry.target_hash.is_none() {
                match disk_state {
                    LocalDiskFile::Missing => {
                        let _ = tx.execute(
                            "UPDATE local_entities SET deleted = 1, updated_at = ?1 WHERE entity_id = ?2",
                            params![now, entry.entity_id.to_string()],
                        );
                        update_journal_status_tx(
                            &tx,
                            &entry.journal_id,
                            "recovered_applied",
                            &now,
                        )?;
                        report.applied += 1;
                    }
                    LocalDiskFile::Utf8(ref text)
                        if Some(sha256_prefixed(text.as_bytes())) == entry.expected_hash =>
                    {
                        update_journal_status_tx(
                            &tx,
                            &entry.journal_id,
                            "recovered_rolled_back",
                            &now,
                        )?;
                        report.rolled_back += 1;
                    }
                    LocalDiskFile::Utf8(ref text) => {
                        let conflict_path = if entry.path.is_empty() {
                            load_local_entity_tx(&tx, entry.entity_id)?
                                .map_or_else(|| "unknown.md".to_owned(), |row| row.path)
                        } else {
                            entry.path.clone()
                        };
                        record_conflict_tx(
                            &tx,
                            entry.entity_id,
                            &conflict_path,
                            "interrupted delete recovery divergence",
                            None,
                            entry.backup_content.as_deref(),
                            Some(text.as_str()),
                            None,
                            None,
                            None,
                            &now,
                        )?;
                        update_journal_status_tx(&tx, &entry.journal_id, "quarantined", &now)?;
                        report.quarantined += 1;
                    }
                    LocalDiskFile::Unreadable { .. } => {
                        let conflict_path = if entry.path.is_empty() {
                            load_local_entity_tx(&tx, entry.entity_id)?
                                .map_or_else(|| "unknown.md".to_owned(), |row| row.path)
                        } else {
                            entry.path.clone()
                        };
                        record_conflict_tx(
                            &tx,
                            entry.entity_id,
                            &conflict_path,
                            "interrupted delete recovery unreadable local file",
                            None,
                            entry.backup_content.as_deref(),
                            None,
                            None,
                            None,
                            None,
                            &now,
                        )?;
                        update_journal_status_tx(&tx, &entry.journal_id, "quarantined", &now)?;
                        report.quarantined += 1;
                    }
                }
                continue;
            }

            let (disk_content, disk_hash, unreadable) = match disk_state {
                LocalDiskFile::Missing => (None, None, false),
                LocalDiskFile::Utf8(text) => {
                    let hash = sha256_prefixed(text.as_bytes());
                    (Some(text), Some(hash), false)
                }
                LocalDiskFile::Unreadable { .. } => (None, None, true),
            };

            if !unreadable && entry.target_hash.is_some() && disk_hash == entry.target_hash {
                if let Some(target_hash) = entry.target_hash.as_deref() {
                    if let Some(prev) = load_local_entity_tx(&tx, entry.entity_id)?
                        && !prev.deleted
                        && prev.path != entry.path
                        && let LocalDiskFile::Utf8(prev_text) =
                            read_local_disk_file(vault, &prev.path)
                        && prev.base_hash.as_deref()
                            == Some(sha256_prefixed(prev_text.as_bytes()).as_str())
                        && let Ok(prev_canon) = CanonicalPath::parse(&prev.path)
                        && let Ok(prev_disk) = vault.resolve_existing(&prev_canon)
                    {
                        let _ = fs::remove_file(prev_disk);
                    }
                    if entry.path.is_empty() {
                        let _ = tx.execute(
                            "UPDATE local_entities SET working_hash = ?1, updated_at = ?2 WHERE entity_id = ?3",
                            params![target_hash, now, entry.entity_id.to_string()],
                        );
                    } else {
                        let _ = tx.execute(
                            "UPDATE local_entities SET path = ?1, working_hash = ?2, updated_at = ?3 WHERE entity_id = ?4",
                            params![entry.path, target_hash, now, entry.entity_id.to_string()],
                        );
                    }
                }
                update_journal_status_tx(&tx, &entry.journal_id, "recovered_applied", &now)?;
                report.applied += 1;
            } else if !unreadable && disk_hash == entry.expected_hash {
                update_journal_status_tx(&tx, &entry.journal_id, "recovered_rolled_back", &now)?;
                report.rolled_back += 1;
            } else {
                let conflict_path = if entry.path.is_empty() {
                    load_local_entity_tx(&tx, entry.entity_id)?
                        .map_or_else(|| "unknown.md".to_owned(), |row| row.path)
                } else {
                    entry.path.clone()
                };
                record_conflict_tx(
                    &tx,
                    entry.entity_id,
                    &conflict_path,
                    if unreadable {
                        "interrupted write recovery unreadable local file"
                    } else {
                        "interrupted write recovery divergence"
                    },
                    None,
                    entry.backup_content.as_deref(),
                    disk_content.as_deref(),
                    None,
                    entry.target_hash.as_deref(),
                    None,
                    &now,
                )?;
                update_journal_status_tx(&tx, &entry.journal_id, "quarantined", &now)?;
                report.quarantined += 1;
            }
        }

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(report)
    }

    /// 중앙 서버 스냅샷을 로컬 Vault에 선행 journal 기반으로 안전하게 적용하고 `local_entities`·커서를 확정합니다.
    ///
    /// 기존 로컬 파일이나 미전송 `local_outbox` 편집이 서버 스냅샷과 다르면 디스크 파일을 덮어쓰지 않고
    /// 로컬 최신본·미전송 사본·서버본을 `local_conflicts`에 영속 보존합니다.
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
        fetch_content: F,
    ) -> Result<usize, SyncStoreError>
    where
        F: FnMut(&SyncEntityRecord) -> Result<String, SyncStoreError>,
    {
        self.apply_snapshot_page_to_local(
            vault,
            sync_vault_id,
            log_generation,
            snapshot_cursor,
            entities,
            true,
            fetch_content,
        )
    }

    /// 다중 페이지 스냅샷의 한 페이지 또는 청크를 로컬에 안전하게 적용합니다.
    ///
    /// `commit_cursor`가 `false`이면 모든 페이지 적용이 끝날 때까지 `local_sync_cursor`를 확정하지 않아
    /// 중간 실패·재시작 시 스냅샷을 처음부터 안전하게 재개할 수 있습니다.
    ///
    /// # Errors
    ///
    /// 파일 쓰기 또는 DB 트랜잭션에 실패하면 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    pub fn apply_snapshot_page_to_local<F>(
        &self,
        vault: &VaultRoot,
        sync_vault_id: SyncVaultId,
        log_generation: LogGenerationId,
        snapshot_cursor: u64,
        entities: &[SyncEntityRecord],
        commit_cursor: bool,
        mut fetch_content: F,
    ) -> Result<usize, SyncStoreError>
    where
        F: FnMut(&SyncEntityRecord) -> Result<String, SyncStoreError>,
    {
        let mut conn = self.lock_conn()?;
        let now = now_rfc3339();
        let mut conflicts_recorded = 0usize;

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

            let disk_state = read_local_disk_file(vault, &entity.path);
            if let LocalDiskFile::Unreadable { reason, raw_hash } = disk_state {
                // Preserve non-UTF-8 (e.g. CP949) or unreadable local originals without overwriting.
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                let local_by_id = load_local_entity_tx(&tx, entity.entity_id)?;
                let local_by_path = load_local_entity_by_path_tx(&tx, &entity.path)?;
                let base_rev = local_by_id
                    .as_ref()
                    .or(local_by_path.as_ref())
                    .map(|row| row.base_revision);
                record_conflict_tx(
                    &tx,
                    entity.entity_id,
                    &entity.path,
                    &format!("snapshot conflict with unreadable local file: {reason}"),
                    base_rev,
                    None,
                    None,
                    Some(entity.revision),
                    Some(&actual_hash),
                    Some(&content),
                    &now,
                )?;
                if let Some(other) = &local_by_path
                    && other.entity_id != entity.entity_id
                {
                    tx.execute(
                        "UPDATE local_outbox SET entity_id = ?1 WHERE entity_id = ?2",
                        params![entity.entity_id.to_string(), other.entity_id.to_string()],
                    )
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    tx.execute(
                        "DELETE FROM local_entities WHERE entity_id = ?1",
                        params![other.entity_id.to_string()],
                    )
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                }
                upsert_local_entity_tx(
                    &tx,
                    entity.entity_id,
                    entity.kind,
                    &entity.path,
                    entity.revision,
                    Some(&actual_hash),
                    raw_hash.as_deref(),
                    false,
                    &now,
                )?;
                tx.commit()
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                conflicts_recorded += 1;
                continue;
            }

            let disk_content = disk_state.as_utf8().map(str::to_owned);
            let disk_hash = disk_state.utf8_hash();

            // Phase 1: Inspect local state & pending outbox; either record conflict or commit a durable pending journal.
            let write_journal_id: Option<String> = {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;

                let local_by_id = load_local_entity_tx(&tx, entity.entity_id)?;
                let local_by_path = load_local_entity_by_path_tx(&tx, &entity.path)?;
                let mut pending_ops = load_outbox_for_entity_tx(&tx, entity.entity_id)?;
                let mut migrated_old_entity: Option<EntityId> = None;

                if let Some(other) = &local_by_path
                    && other.entity_id != entity.entity_id
                {
                    let other_ops = load_outbox_for_entity_tx(&tx, other.entity_id)?;
                    pending_ops.extend(other_ops);
                    migrated_old_entity = Some(other.entity_id);
                }

                let has_pending = !pending_ops.is_empty();
                let latest_local_text = disk_content.clone().or_else(|| {
                    pending_ops
                        .last()
                        .and_then(|entry| entry.submitted_content.clone())
                });
                let local_differs_from_server = latest_local_text
                    .as_deref()
                    .is_some_and(|local| local != content.as_str());

                if local_differs_from_server || (has_pending && latest_local_text.is_none()) {
                    let preserved_base = pending_ops
                        .last()
                        .and_then(|entry| {
                            entry
                                .base_content
                                .as_deref()
                                .or(entry.submitted_content.as_deref())
                        })
                        .filter(|saved| latest_local_text.as_deref() != Some(*saved));

                    let base_rev = local_by_id
                        .as_ref()
                        .or(local_by_path.as_ref())
                        .map(|row| row.base_revision);
                    let reason = if has_pending {
                        "snapshot conflict with pending local edits"
                    } else {
                        "snapshot conflict with existing local file"
                    };

                    record_conflict_tx(
                        &tx,
                        entity.entity_id,
                        &entity.path,
                        reason,
                        base_rev,
                        preserved_base,
                        latest_local_text.as_deref(),
                        Some(entity.revision),
                        Some(&actual_hash),
                        Some(&content),
                        &now,
                    )?;

                    if let Some(old_eid) = migrated_old_entity {
                        // Re-home temporary local entity rows to the authoritative server entity_id.
                        tx.execute(
                            "UPDATE local_outbox SET entity_id = ?1 WHERE entity_id = ?2",
                            params![entity.entity_id.to_string(), old_eid.to_string()],
                        )
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        tx.execute(
                            "DELETE FROM local_entities WHERE entity_id = ?1",
                            params![old_eid.to_string()],
                        )
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    }

                    let working_hash = latest_local_text
                        .as_deref()
                        .map(|text| sha256_prefixed(text.as_bytes()));
                    upsert_local_entity_tx(
                        &tx,
                        entity.entity_id,
                        entity.kind,
                        &entity.path,
                        entity.revision,
                        Some(&actual_hash),
                        working_hash.as_deref(),
                        false,
                        &now,
                    )?;
                    tx.commit()
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    conflicts_recorded += 1;
                    None
                } else {
                    if let Some(old_eid) = migrated_old_entity {
                        tx.execute(
                            "DELETE FROM local_outbox WHERE entity_id = ?1",
                            params![old_eid.to_string()],
                        )
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        tx.execute(
                            "DELETE FROM local_entities WHERE entity_id = ?1",
                            params![old_eid.to_string()],
                        )
                        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    }
                    if disk_hash.as_deref() == Some(actual_hash.as_str()) {
                        // Disk already matches server snapshot exactly; adopt entity without rewriting disk.
                        upsert_local_entity_tx(
                            &tx,
                            entity.entity_id,
                            entity.kind,
                            &entity.path,
                            entity.revision,
                            Some(&actual_hash),
                            Some(&actual_hash),
                            false,
                            &now,
                        )?;
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        None
                    } else {
                        let journal_id = Uuid::now_v7().hyphenated().to_string();
                        insert_journal_tx(
                            &tx,
                            &journal_id,
                            "snapshot_apply",
                            entity.entity_id,
                            &entity.path,
                            disk_hash.as_deref(),
                            Some(&actual_hash),
                            disk_content.as_deref(),
                            "pending",
                            &now,
                        )?;
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        Some(journal_id)
                    }
                }
            };

            // Phase 2 & 3: Write atomically to disk AFTER durable pending journal commit, then finalize entity + journal.
            if let Some(journal_id) = write_journal_id {
                let canonical = MarkdownPath::parse(&entity.path)?.as_canonical().clone();
                write_local_markdown(vault, &canonical, content.as_bytes())?;

                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                upsert_local_entity_tx(
                    &tx,
                    entity.entity_id,
                    entity.kind,
                    &entity.path,
                    entity.revision,
                    Some(&actual_hash),
                    Some(&actual_hash),
                    false,
                    &now,
                )?;
                update_journal_status_tx(&tx, &journal_id, "completed", &now)?;
                tx.commit()
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            }
        }

        if commit_cursor {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            save_cursor_tx(&tx, sync_vault_id, log_generation, snapshot_cursor, &now)?;
            tx.commit()
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        }
        Ok(conflicts_recorded)
    }

    /// 로컬 디스크의 생성·수정·삭제를 감지해 불변 스냅샷과 함께 `local_outbox`에 영속 적재합니다.
    ///
    /// 미전송 outbox 항목이 이미 있는 파일이 추가로 수정되면 최신 본문으로 갱신하고 기존 미전송 사본을 보존합니다.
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
        let mut unreadable_paths: HashSet<String> = HashSet::new();
        scan_local_markdown(
            vault.canonical_path(),
            &mut Vec::new(),
            max_markdown_bytes,
            &mut disk_files,
            &mut unreadable_paths,
        )?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let existing = load_local_entities_tx(&tx)?;
        let pending_entities = load_outbox_entity_ids_tx(&tx)?;
        let conflicted_entities = load_unresolved_conflict_entity_ids_tx(&tx)?;
        let mut by_path: BTreeMap<String, LocalEntityRow> = BTreeMap::new();
        for row in existing {
            if !row.deleted {
                by_path.insert(row.path.clone(), row);
            }
        }

        let now = now_rfc3339();
        let mut created_entries = Vec::new();

        for (path, content) in &disk_files {
            if let Some(entry) = enqueue_disk_file_change(
                &tx,
                &mut by_path,
                &pending_entities,
                &conflicted_entities,
                path,
                content,
                &now,
            )? {
                created_entries.push(entry);
            }
        }

        for (_, missing) in by_path {
            if unreadable_paths.contains(&missing.path)
                || pending_entities.contains(&missing.entity_id)
                || conflicted_entities.contains(&missing.entity_id)
                || missing.base_revision == 0
            {
                continue;
            }
            let entry = enqueue_missing_trash(&tx, &missing, &now)?;
            created_entries.push(entry);
        }

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(created_entries)
    }

    /// 원격 변경 이벤트를 로컬 Vault에 선행 journal 기반으로 적용합니다.
    ///
    /// 로컬 미전송 편집과 충돌하는 엔티티는 덮어쓰지 않고 로컬 작업 파일을 유지한 채
    /// `local_conflicts`에 서버 최신 revision과 로컬 초안을 함께 영속 보존한 뒤 커서를 전진시킵니다.
    ///
    /// # Errors
    ///
    /// 파일/DB 작업에 실패하면 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_lines)]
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
        let now = now_rfc3339();
        let mut conflicts_recorded = 0usize;

        for event in events {
            let outcome = {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                let res = prepare_single_remote_event(&tx, vault, event, &now, &mut fetch_content)?;
                tx.commit()
                    .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                res
            };

            match outcome {
                RemoteEventOutcome::Conflict => conflicts_recorded += 1,
                RemoteEventOutcome::NoOp => {}
                RemoteEventOutcome::Delete(plan) => {
                    let journal_id = Uuid::now_v7().hyphenated().to_string();
                    // Phase 1: Durable pending delete journal before touching disk.
                    {
                        let tx = conn
                            .transaction_with_behavior(TransactionBehavior::Immediate)
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        insert_journal_tx(
                            &tx,
                            &journal_id,
                            "remote_delete",
                            plan.entity_id,
                            &plan.disk_path,
                            plan.expected_hash.as_deref(),
                            None,
                            plan.backup_content.as_deref(),
                            "pending",
                            &now,
                        )?;
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    }

                    // Phase 2: Re-verify final state of existing path right before deletion.
                    let can_delete = match read_local_disk_file(vault, &plan.disk_path) {
                        LocalDiskFile::Missing => Ok(false),
                        LocalDiskFile::Utf8(current) => {
                            let current_hash = sha256_prefixed(current.as_bytes());
                            if plan.expected_hash.as_deref() == Some(current_hash.as_str()) {
                                Ok(true)
                            } else {
                                Err((
                                    "remote deleted while local file changed before removal",
                                    Some(current),
                                ))
                            }
                        }
                        LocalDiskFile::Unreadable { .. } => {
                            Err(("remote deleted unreadable local file", None))
                        }
                    };

                    match can_delete {
                        Err((reason, latest_local)) => {
                            let tx = conn
                                .transaction_with_behavior(TransactionBehavior::Immediate)
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                            record_conflict_tx(
                                &tx,
                                plan.entity_id,
                                &plan.disk_path,
                                reason,
                                None,
                                plan.backup_content.as_deref(),
                                latest_local.as_deref(),
                                Some(plan.revision),
                                plan.server_hash.as_deref(),
                                None,
                                &now,
                            )?;
                            update_journal_status_tx(&tx, &journal_id, "quarantined", &now)?;
                            tx.commit()
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                            conflicts_recorded += 1;
                        }
                        Ok(should_remove) => {
                            if should_remove
                                && let Ok(canon) = CanonicalPath::parse(&plan.disk_path)
                                && let Ok(disk_file) = vault.resolve_existing(&canon)
                            {
                                let _ = fs::remove_file(disk_file);
                            }
                            let tx = conn
                                .transaction_with_behavior(TransactionBehavior::Immediate)
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                            upsert_local_entity_tx(
                                &tx,
                                plan.entity_id,
                                plan.kind,
                                &plan.path,
                                plan.revision,
                                plan.server_hash.as_deref(),
                                plan.server_hash.as_deref(),
                                true,
                                &now,
                            )?;
                            update_journal_status_tx(&tx, &journal_id, "completed", &now)?;
                            tx.commit()
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        }
                    }
                }
                RemoteEventOutcome::Write(plan) => {
                    let pre_disk_state = read_local_disk_file(vault, &plan.path);
                    if let LocalDiskFile::Unreadable { reason, .. } = pre_disk_state {
                        let tx = conn
                            .transaction_with_behavior(TransactionBehavior::Immediate)
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        record_conflict_tx(
                            &tx,
                            plan.entity_id,
                            &plan.path,
                            &format!("remote write blocked by unreadable local file: {reason}"),
                            None,
                            None,
                            None,
                            Some(plan.revision),
                            Some(&plan.server_hash),
                            Some(&plan.server_content),
                            &now,
                        )?;
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        conflicts_recorded += 1;
                        continue;
                    }
                    let pre_disk = pre_disk_state.as_utf8().map(str::to_owned);
                    let pre_hash = pre_disk_state.utf8_hash();
                    let journal_id = Uuid::now_v7().hyphenated().to_string();

                    // Phase 1: Durable pending journal commit before disk mutation.
                    {
                        let tx = conn
                            .transaction_with_behavior(TransactionBehavior::Immediate)
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        insert_journal_tx(
                            &tx,
                            &journal_id,
                            "remote_event_apply",
                            plan.entity_id,
                            &plan.path,
                            pre_hash.as_deref(),
                            Some(&plan.server_hash),
                            pre_disk.as_deref(),
                            "pending",
                            &now,
                        )?;
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    }

                    // Phase 2a: Re-verify previous path BEFORE publishing moved destination.
                    if let Some(prev_path) = plan.previous_path.as_deref() {
                        let prev_diverged = match read_local_disk_file(vault, prev_path) {
                            LocalDiskFile::Missing => None,
                            LocalDiskFile::Utf8(prev_text) => {
                                let source_hash = sha256_prefixed(prev_text.as_bytes());
                                if plan.previous_expected_hash.as_deref()
                                    == Some(source_hash.as_str())
                                {
                                    None
                                } else {
                                    Some((
                                        format!(
                                            "remote moved to {} while local file changed",
                                            plan.path
                                        ),
                                        Some(prev_text),
                                    ))
                                }
                            }
                            LocalDiskFile::Unreadable { reason, .. } => Some((
                                format!(
                                    "remote moved to {} while unreadable local file exists: {reason}",
                                    plan.path
                                ),
                                None,
                            )),
                        };
                        if let Some((reason, latest_local)) = prev_diverged {
                            let tx = conn
                                .transaction_with_behavior(TransactionBehavior::Immediate)
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                            record_conflict_tx(
                                &tx,
                                plan.entity_id,
                                prev_path,
                                &reason,
                                None,
                                None,
                                latest_local.as_deref(),
                                Some(plan.revision),
                                Some(&plan.server_hash),
                                Some(&plan.server_content),
                                &now,
                            )?;
                            update_journal_status_tx(&tx, &journal_id, "quarantined", &now)?;
                            tx.commit()
                                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                            conflicts_recorded += 1;
                            continue;
                        }
                    }

                    // Phase 2b: Publish the new destination file atomically FIRST.
                    let canonical = MarkdownPath::parse(&plan.path)?.as_canonical().clone();
                    write_local_markdown(vault, &canonical, plan.server_content.as_bytes())?;

                    // Phase 2c: Only AFTER the new file is durably published, re-verify and remove the old source path.
                    let mut source_preserved_conflict: Option<(String, String, Option<String>)> =
                        None;
                    if let Some(prev_path) = plan.previous_path.as_deref() {
                        match read_local_disk_file(vault, prev_path) {
                            LocalDiskFile::Missing => {}
                            LocalDiskFile::Utf8(prev_text) => {
                                let source_hash = sha256_prefixed(prev_text.as_bytes());
                                if plan.previous_expected_hash.as_deref()
                                    == Some(source_hash.as_str())
                                {
                                    if let Ok(prev_canon) = CanonicalPath::parse(prev_path)
                                        && let Ok(prev_disk) = vault.resolve_existing(&prev_canon)
                                    {
                                        let _ = fs::remove_file(prev_disk);
                                    }
                                } else {
                                    source_preserved_conflict = Some((
                                        prev_path.to_owned(),
                                        format!(
                                            "remote moved to {} while original path was concurrently edited",
                                            plan.path
                                        ),
                                        Some(prev_text),
                                    ));
                                }
                            }
                            LocalDiskFile::Unreadable { reason, .. } => {
                                source_preserved_conflict = Some((
                                    prev_path.to_owned(),
                                    format!(
                                        "remote moved to {} while original path became unreadable: {reason}",
                                        plan.path
                                    ),
                                    None,
                                ));
                            }
                        }
                    }

                    // Phase 3: Commit entity metadata + complete journal (or record late source conflict).
                    {
                        let tx = conn
                            .transaction_with_behavior(TransactionBehavior::Immediate)
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                        if let Some((prev_path, reason, latest_local)) = source_preserved_conflict {
                            record_conflict_tx(
                                &tx,
                                plan.entity_id,
                                &prev_path,
                                &reason,
                                None,
                                None,
                                latest_local.as_deref(),
                                Some(plan.revision),
                                Some(&plan.server_hash),
                                Some(&plan.server_content),
                                &now,
                            )?;
                            update_journal_status_tx(&tx, &journal_id, "quarantined", &now)?;
                            conflicts_recorded += 1;
                        } else {
                            upsert_local_entity_tx(
                                &tx,
                                plan.entity_id,
                                plan.kind,
                                &plan.path,
                                plan.revision,
                                Some(&plan.server_hash),
                                Some(&plan.server_hash),
                                false,
                                &now,
                            )?;
                            update_journal_status_tx(&tx, &journal_id, "completed", &now)?;
                        }
                        tx.commit()
                            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
                    }
                }
            }
        }

        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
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
    #[allow(clippy::too_many_lines)]
    pub fn resolve_local_conflict(
        &self,
        vault: &VaultRoot,
        entity_id: EntityId,
        resolution: ConflictResolution,
    ) -> Result<LocalConflictRecord, SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let now = now_rfc3339();

        let mut record = {
            let row = conn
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
            parse_conflict_row(row)?
        };

        let canonical = MarkdownPath::parse(&record.path)?.as_canonical().clone();
        let pre_disk_state = read_local_disk_file(vault, &record.path);
        let pre_disk = pre_disk_state.as_utf8().map(str::to_owned);
        let pre_hash = pre_disk_state.utf8_hash();

        let (target_text, target_hash) = match resolution {
            ConflictResolution::AcceptServer => {
                let server_text = record.server_content.clone().ok_or_else(|| {
                    SyncStoreError::Integrity("conflict has no server_content to accept".into())
                })?;
                let server_hash = record
                    .server_hash
                    .clone()
                    .unwrap_or_else(|| sha256_prefixed(server_text.as_bytes()));
                (server_text, server_hash)
            }
            ConflictResolution::KeepLocal => {
                let local_text = pre_disk
                    .clone()
                    .or_else(|| record.local_content.clone())
                    .ok_or_else(|| {
                        SyncStoreError::Integrity("conflict has no local content to keep".into())
                    })?;
                let local_hash = sha256_prefixed(local_text.as_bytes());
                (local_text, local_hash)
            }
        };

        let journal_id = Uuid::now_v7().hyphenated().to_string();
        // Phase 1: Durable pending journal before touching disk.
        {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            insert_journal_tx(
                &tx,
                &journal_id,
                "conflict_resolve",
                entity_id,
                &record.path,
                pre_hash.as_deref(),
                Some(&target_hash),
                pre_disk.as_deref(),
                "pending",
                &now,
            )?;
            tx.commit()
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        }

        // Phase 2: Atomic disk write.
        write_local_markdown(vault, &canonical, target_text.as_bytes())?;

        // Phase 3: Update entity, outbox, conflict status, and complete journal atomically.
        {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
            tx.execute(
                "DELETE FROM local_outbox WHERE entity_id = ?1",
                params![entity_id.to_string()],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

            let server_rev = record.server_revision.unwrap_or(1);
            match resolution {
                ConflictResolution::AcceptServer => {
                    upsert_local_entity_tx(
                        &tx,
                        entity_id,
                        EntityKind::Markdown,
                        &record.path,
                        server_rev,
                        Some(&target_hash),
                        Some(&target_hash),
                        false,
                        &now,
                    )?;
                }
                ConflictResolution::KeepLocal => {
                    let server_hash = record.server_hash.clone().unwrap_or_default();
                    upsert_local_entity_tx(
                        &tx,
                        entity_id,
                        EntityKind::Markdown,
                        &record.path,
                        server_rev,
                        Some(&server_hash),
                        Some(&target_hash),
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
                            content_utf8: target_text.clone(),
                        },
                        base_content: record.server_content.clone(),
                        submitted_content: Some(target_text),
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
            update_journal_status_tx(&tx, &journal_id, "completed", &now)?;
            tx.commit()
                .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        }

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
