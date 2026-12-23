use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Cursor,
    sync::Arc,
    time::SystemTime,
};

use rusqlite::{TransactionBehavior, params};

use crate::{
    domain::{
        knowledge_object::identity::BlobId,
        path::CanonicalPath,
        sync::{
            DeviceId, EntityId, EntityKind, LogGenerationId, OperationId, SyncEntityRecord,
            SyncOperationPayload, SyncOperationReceipt, validate_content_hash,
        },
    },
    infrastructure::{object_storage::KnowledgeObjectStorage, vault::VaultRoot},
};

use super::{
    CachedVaultFileStat, ChangesPage, SnapshotPage, SyncPruneReport, SyncStore, SyncStoreError,
    load_meta_tx, now_rfc3339, scope_allows_path,
    server_apply::{ApplyContext, dispatch_operation},
    server_db::{
        EntityMutation, ScannedVaultFile, compute_operation_digest, extract_change_row,
        find_receipt_tx, insert_receipt_tx, latest_change_seq_tx, load_all_entities_tx,
        load_entity_by_id_tx, object_virtual_sync_path, parse_change_row,
        scan_vault_files_incremental, upsert_entity_and_change,
    },
    sha256_prefixed,
};

const MAX_PAGE_LIMIT: usize = 500;

impl SyncStore {
    /// 클라이언트가 업로드한 첨부 바이너리 바이트를 SHA-256 검증 후 `BlobStore`에 영속 저장합니다.
    ///
    /// # Errors
    ///
    /// 크기 제한 초과, 기대 해시 불일치 또는 `BlobStore` 쓰기 실패 시 [`SyncStoreError`]를 반환합니다.
    pub fn store_uploaded_blob(
        &self,
        expected_sha256: Option<&str>,
        max_bytes: u64,
        bytes: &[u8],
    ) -> Result<(BlobId, u64), SyncStoreError> {
        if bytes.len() as u64 > max_bytes {
            return Err(SyncStoreError::PayloadTooLarge);
        }
        if let Some(expected) = expected_sha256 {
            validate_content_hash(expected)?;
            let actual = sha256_prefixed(bytes);
            if actual != expected {
                return Err(SyncStoreError::Integrity(
                    "uploaded blob sha256 does not match X-Content-Sha256".into(),
                ));
            }
        }
        let stored = self.blobs.store(Cursor::new(bytes))?;
        Ok((stored.blob_id, stored.size_bytes))
    }

    /// 디스크의 현재 Markdown 및 허용 첨부 파일을 스캔해 REST·AI·외부 편집기 변경을 동기화 로그에 반영합니다.
    ///
    /// 기존 Markdown 원문·frontmatter는 수정하지 않고, 새로 발견된 파일에 `UUIDv7` `EntityId`를 부여합니다.
    ///
    /// # Errors
    ///
    /// 파일 읽기, Blob 저장 또는 DB 트랜잭션에 실패하면 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_lines)]
    pub fn reconcile_vault_to_log(
        &self,
        vault: &VaultRoot,
        max_markdown_bytes: u64,
        max_attachment_bytes: u64,
    ) -> Result<usize, SyncStoreError> {
        let cache_snapshot = self
            .stat_cache
            .lock()
            .map_err(|_| SyncStoreError::LockPoisoned)?
            .clone();
        let mut disk_files: BTreeMap<String, ScannedVaultFile> = BTreeMap::new();
        scan_vault_files_incremental(
            vault.canonical_path(),
            &mut Vec::new(),
            max_markdown_bytes,
            max_attachment_bytes,
            &cache_snapshot,
            SystemTime::now(),
            &mut disk_files,
        )?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let existing = load_all_entities_tx(&tx)?;
        let mut by_path: HashMap<String, SyncEntityRecord> = HashMap::new();
        for rec in existing {
            if !rec.deleted && matches!(rec.kind, EntityKind::Markdown | EntityKind::Attachment) {
                by_path.insert(rec.path.clone(), rec);
            }
        }

        let now = now_rfc3339();
        let mut recorded = 0usize;
        let mut next_cache: HashMap<String, CachedVaultFileStat> =
            HashMap::with_capacity(disk_files.len());

        for (path, scanned) in &disk_files {
            match scanned {
                ScannedVaultFile::Unchanged {
                    kind,
                    size_bytes,
                    modified,
                    content_hash,
                } => {
                    next_cache.insert(
                        path.clone(),
                        CachedVaultFileStat {
                            kind: *kind,
                            size_bytes: *size_bytes,
                            modified: *modified,
                            content_hash: content_hash.clone(),
                        },
                    );
                    match by_path.remove(path) {
                        Some(rec)
                            if rec.kind == *kind
                                && rec.content_hash.as_deref() == Some(content_hash.as_str()) => {}
                        other => {
                            // DB 상태가 캐시와 어긋난 경우 원본을 읽어 동기화합니다.
                            let full_path = vault.canonical_path().join(path);
                            if let Ok(bytes) = fs::read(full_path) {
                                let hash = sha256_prefixed(&bytes);
                                let size = bytes.len() as u64;
                                let _ = self.blobs.store(Cursor::new(bytes.as_slice()))?;
                                let (entity_id, revision) = match other {
                                    Some(rec) => (rec.entity_id, rec.revision.saturating_add(1)),
                                    None => (EntityId::generate(), 1),
                                };
                                upsert_entity_and_change(
                                    &tx,
                                    &EntityMutation {
                                        entity_id,
                                        kind: *kind,
                                        path: path.clone(),
                                        revision,
                                        content_hash: Some(hash.clone()),
                                        size_bytes: size,
                                        deleted: false,
                                        trashed_path: None,
                                        operation_id: None,
                                        device_id: None,
                                        timestamp: now.clone(),
                                    },
                                )?;
                                next_cache.insert(
                                    path.clone(),
                                    CachedVaultFileStat {
                                        kind: *kind,
                                        size_bytes: size,
                                        modified: *modified,
                                        content_hash: hash,
                                    },
                                );
                                recorded += 1;
                            }
                        }
                    }
                }
                ScannedVaultFile::Loaded {
                    kind,
                    size_bytes,
                    modified,
                    bytes,
                } => {
                    let hash = sha256_prefixed(bytes);
                    if let Some(mod_time) = *modified {
                        next_cache.insert(
                            path.clone(),
                            CachedVaultFileStat {
                                kind: *kind,
                                size_bytes: *size_bytes,
                                modified: mod_time,
                                content_hash: hash.clone(),
                            },
                        );
                    }
                    match by_path.remove(path) {
                        Some(rec)
                            if rec.kind == *kind
                                && rec.content_hash.as_deref() == Some(hash.as_str()) => {}
                        Some(rec) => {
                            let _ = self.blobs.store(Cursor::new(bytes.as_slice()))?;
                            upsert_entity_and_change(
                                &tx,
                                &EntityMutation {
                                    entity_id: rec.entity_id,
                                    kind: *kind,
                                    path: path.clone(),
                                    revision: rec.revision.saturating_add(1),
                                    content_hash: Some(hash),
                                    size_bytes: *size_bytes,
                                    deleted: false,
                                    trashed_path: None,
                                    operation_id: None,
                                    device_id: None,
                                    timestamp: now.clone(),
                                },
                            )?;
                            recorded += 1;
                        }
                        None => {
                            let _ = self.blobs.store(Cursor::new(bytes.as_slice()))?;
                            upsert_entity_and_change(
                                &tx,
                                &EntityMutation {
                                    entity_id: EntityId::generate(),
                                    kind: *kind,
                                    path: path.clone(),
                                    revision: 1,
                                    content_hash: Some(hash),
                                    size_bytes: *size_bytes,
                                    deleted: false,
                                    trashed_path: None,
                                    operation_id: None,
                                    device_id: None,
                                    timestamp: now.clone(),
                                },
                            )?;
                            recorded += 1;
                        }
                    }
                }
            }
        }

        for (_, missing) in by_path {
            upsert_entity_and_change(
                &tx,
                &EntityMutation {
                    entity_id: missing.entity_id,
                    kind: missing.kind,
                    path: missing.path,
                    revision: missing.revision.saturating_add(1),
                    content_hash: missing.content_hash,
                    size_bytes: missing.size_bytes,
                    deleted: true,
                    trashed_path: None,
                    operation_id: None,
                    device_id: None,
                    timestamp: now.clone(),
                },
            )?;
            recorded += 1;
        }

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if let Ok(mut cache) = self.stat_cache.lock() {
            *cache = next_cache;
        }
        Ok(recorded)
    }

    /// `KnowledgeObjectStorage`에 게시·수정된 Ink Object를 동기화 엔티티 및 변경 로그에 반영합니다.
    ///
    /// # Errors
    ///
    /// Object 목록 조회 또는 `SQLite` 커밋 실패 시 [`SyncStoreError`]를 반환합니다.
    pub fn reconcile_objects_to_log(
        &self,
        storage: &dyn KnowledgeObjectStorage,
    ) -> Result<usize, SyncStoreError> {
        let objects = storage
            .list_objects(None)
            .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let existing = load_all_entities_tx(&tx)?;
        let mut by_id: HashMap<EntityId, SyncEntityRecord> = HashMap::new();
        for rec in existing {
            if rec.kind == EntityKind::KnowledgeObject {
                by_id.insert(rec.entity_id, rec);
            }
        }

        let now = now_rfc3339();
        let mut recorded = 0usize;
        for obj in objects {
            let entity_id = EntityId::from_uuid(*obj.object_id.as_uuid());
            let virtual_path = object_virtual_sync_path(&obj);
            let unchanged = by_id.get(&entity_id).is_some_and(|rec| {
                !rec.deleted
                    && rec.revision == obj.revision
                    && rec.content_hash.as_deref() == Some(obj.manifest_hash.as_str())
                    && rec.path == virtual_path
            });
            if unchanged {
                continue;
            }
            upsert_entity_and_change(
                &tx,
                &EntityMutation {
                    entity_id,
                    kind: EntityKind::KnowledgeObject,
                    path: virtual_path,
                    revision: obj.revision,
                    content_hash: Some(obj.manifest_hash),
                    size_bytes: obj.original_size_bytes,
                    deleted: false,
                    trashed_path: None,
                    operation_id: None,
                    device_id: None,
                    timestamp: now.clone(),
                },
            )?;
            recorded += 1;
        }

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(recorded)
    }

    /// 허용된 권한 범위 안의 엔티티 목록과 일관된 `snapshot_cursor`를 페이지 단위로 반환합니다.
    ///
    /// # Errors
    ///
    /// DB 조회에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn snapshot(
        &self,
        scope: Option<&CanonicalPath>,
        after_entity_id: Option<EntityId>,
        limit: usize,
    ) -> Result<SnapshotPage, SyncStoreError> {
        let limit = limit.clamp(1, MAX_PAGE_LIMIT);
        let conn = self.lock_conn()?;
        let meta = load_meta_tx(&conn)?;
        let snapshot_cursor = latest_change_seq_tx(&conn)?;
        let all = load_all_entities_tx(&conn)?;

        let after_str = after_entity_id.map(|id| id.to_string());
        let mut filtered: Vec<SyncEntityRecord> = all
            .into_iter()
            .filter(|rec| !rec.deleted && scope_allows_path(scope, &rec.path))
            .filter(|rec| {
                after_str
                    .as_deref()
                    .is_none_or(|after| rec.entity_id.to_string().as_str() > after)
            })
            .collect();
        filtered.sort_by_key(|a| a.entity_id.to_string());

        let has_more = filtered.len() > limit;
        filtered.truncate(limit);
        let next_after_entity_id = has_more
            .then(|| filtered.last().map(|e| e.entity_id))
            .flatten();

        Ok(SnapshotPage {
            sync_vault_id: meta.sync_vault_id,
            log_generation: meta.log_generation,
            snapshot_cursor,
            entities: filtered,
            next_after_entity_id,
        })
    }

    /// `cursor` 이후의 확정 변경 로그를 권한 범위로 필터링해 순서대로 반환합니다.
    ///
    /// # Errors
    ///
    /// `log_generation`이 서버와 다르면 [`SyncStoreError::ResnapshotRequired`]를 반환합니다.
    pub fn changes(
        &self,
        scope: Option<&CanonicalPath>,
        cursor: u64,
        expected_generation: Option<LogGenerationId>,
        limit: usize,
    ) -> Result<ChangesPage, SyncStoreError> {
        let limit = limit.clamp(1, MAX_PAGE_LIMIT);
        let conn = self.lock_conn()?;
        let meta = load_meta_tx(&conn)?;
        if let Some(expected) = expected_generation
            && expected != meta.log_generation
        {
            return Err(SyncStoreError::ResnapshotRequired {
                expected_generation: expected,
                current_generation: meta.log_generation,
            });
        }

        let min_seq: Option<i64> = conn
            .query_row("SELECT MIN(seq) FROM sync_changes", [], |r| r.get(0))
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if let Some(min_seq) = min_seq
            && u64::try_from(min_seq).is_ok_and(|min_u64| min_u64 > cursor.saturating_add(1))
        {
            return Err(SyncStoreError::ResnapshotRequired {
                expected_generation: expected_generation.unwrap_or(meta.log_generation),
                current_generation: meta.log_generation,
            });
        }

        let cursor_i64 = i64::try_from(cursor)
            .map_err(|_| SyncStoreError::Integrity("cursor overflow".into()))?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, entity_id, kind, path, revision, content_hash, size_bytes,
                        deleted, trashed_path, operation_id, device_id, recorded_at
                 FROM sync_changes
                 WHERE seq > ?1
                 ORDER BY seq ASC",
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let rows = stmt
            .query_map(params![cursor_i64], extract_change_row)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let mut events = Vec::new();
        let mut next_cursor = cursor;
        let mut has_more = false;
        for row in rows {
            let event =
                parse_change_row(row.map_err(|err| SyncStoreError::Database(err.to_string()))?)?;
            if !scope_allows_path(scope, &event.path) {
                if events.len() < limit {
                    next_cursor = event.seq;
                }
                continue;
            }
            if events.len() == limit {
                has_more = true;
                break;
            }
            next_cursor = event.seq;
            events.push(event);
        }

        Ok(ChangesPage {
            sync_vault_id: meta.sync_vault_id,
            log_generation: meta.log_generation,
            next_cursor,
            has_more,
            events,
        })
    }

    /// 클라이언트가 제출한 조건부 동기화 작업을 멱등·원자적으로 적용하고 영수증을 반환합니다.
    ///
    /// # Errors
    ///
    /// 권한 위반, 이식성 경로 위반, 멱등성 충돌, revision/hash/tombstone 충돌 시 [`SyncStoreError`]를 반환합니다.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_operation(
        &self,
        vault: &VaultRoot,
        object_storage: Option<&Arc<dyn KnowledgeObjectStorage>>,
        max_markdown_bytes: u64,
        max_attachment_bytes: u64,
        account_id: &str,
        device_id: DeviceId,
        scope: Option<&CanonicalPath>,
        operation_id: OperationId,
        payload: &SyncOperationPayload,
    ) -> Result<SyncOperationReceipt, SyncStoreError> {
        let payload_sha256 = compute_operation_digest(payload)?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        if let Some((stored_digest, receipt)) =
            find_receipt_tx(&tx, account_id, device_id, operation_id)?
        {
            if stored_digest != payload_sha256 {
                return Err(SyncStoreError::IdempotencyConflict);
            }
            return Ok(SyncOperationReceipt {
                replayed: true,
                ..receipt
            });
        }

        let ctx = ApplyContext {
            tx: &tx,
            vault,
            blobs: &self.blobs,
            object_storage,
            max_markdown_bytes,
            max_attachment_bytes,
            account_id,
            device_id,
            scope,
            operation_id,
        };
        let mutations = dispatch_operation(&ctx, payload)?;
        let Some(first_mutation) = mutations.first() else {
            return Err(SyncStoreError::Integrity("empty mutation set".into()));
        };

        let mut first_seq = 0u64;
        for (idx, mutation) in mutations.iter().enumerate() {
            let seq = upsert_entity_and_change(&tx, mutation)?;
            if idx == 0 {
                first_seq = seq;
            }
        }

        let receipt = SyncOperationReceipt {
            operation_id,
            entity_id: first_mutation.entity_id,
            kind: first_mutation.kind,
            revision: first_mutation.revision,
            path: first_mutation.path.clone(),
            content_hash: first_mutation.content_hash.clone(),
            deleted: first_mutation.deleted,
            trashed_path: first_mutation.trashed_path.clone(),
            change_seq: first_seq,
            replayed: false,
        };
        insert_receipt_tx(&tx, account_id, device_id, &payload_sha256, &receipt)?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if let Ok(mut cache) = self.stat_cache.lock() {
            for mutation in &mutations {
                cache.remove(&mutation.path);
            }
        }
        Ok(receipt)
    }

    /// 오래된 동기화 변경 로그·영수증·완료된 로컬 저널을 보존 상한에 맞춰 정리합니다.
    ///
    /// 삭제된 변경 로그 이전의 커서를 가진 기기는 다음 `changes()` 호출에서
    /// `ResnapshotRequired`를 받아 안전하게 재스냅샷으로 복구됩니다.
    ///
    /// # Errors
    ///
    /// `SQLite` 삭제 트랜잭션에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn prune_history(
        &self,
        max_change_rows: usize,
        max_receipt_rows: usize,
        max_completed_journal_rows: usize,
    ) -> Result<SyncPruneReport, SyncStoreError> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let changes_limit = i64::try_from(max_change_rows).unwrap_or(i64::MAX);
        let receipts_limit = i64::try_from(max_receipt_rows).unwrap_or(i64::MAX);
        let journal_limit = i64::try_from(max_completed_journal_rows).unwrap_or(i64::MAX);

        let deleted_changes = tx
            .execute(
                "DELETE FROM sync_changes
                 WHERE seq NOT IN (
                     SELECT seq FROM sync_changes ORDER BY seq DESC LIMIT ?1
                 )",
                params![changes_limit],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let deleted_receipts = tx
            .execute(
                "DELETE FROM sync_receipts
                 WHERE rowid NOT IN (
                     SELECT rowid FROM sync_receipts ORDER BY rowid DESC LIMIT ?1
                 )",
                params![receipts_limit],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let deleted_journal_entries = tx
            .execute(
                "DELETE FROM local_journal
                 WHERE status = 'completed'
                   AND rowid NOT IN (
                       SELECT rowid FROM local_journal
                       WHERE status = 'completed'
                       ORDER BY rowid DESC LIMIT ?1
                   )",
                params![journal_limit],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(SyncPruneReport {
            deleted_changes,
            deleted_receipts,
            deleted_journal_entries,
        })
    }

    /// 권한 범위 내 엔티티가 참조하는 immutable revision blob 바이트를 무결성 검증 후 읽습니다.
    ///
    /// # Errors
    ///
    /// 엔티티가 권한 밖이거나 blob을 참조하지 않으면 오류를 반환합니다.
    pub fn read_scoped_blob(
        &self,
        scope: Option<&CanonicalPath>,
        entity_id: EntityId,
        blob_id: BlobId,
    ) -> Result<Vec<u8>, SyncStoreError> {
        let conn = self.lock_conn()?;
        let entity = load_entity_by_id_tx(&conn, entity_id)?
            .ok_or(SyncStoreError::EntityNotFound(entity_id))?;
        if !scope_allows_path(scope, &entity.path) {
            return Err(SyncStoreError::Forbidden);
        }
        let blob_str = blob_id.to_string();
        let referenced: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sync_entities WHERE entity_id = ?1 AND content_hash = ?2
                    UNION
                    SELECT 1 FROM sync_changes WHERE entity_id = ?1 AND content_hash = ?2
                 )",
                params![entity_id.to_string(), blob_str],
                |r| r.get::<_, i64>(0).map(|v| v != 0),
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if !referenced {
            return Err(SyncStoreError::BlobNotFound(blob_id));
        }
        let verified_path = self.blobs.resolve_verified(blob_id)?;
        let bytes = fs::read(verified_path)?;
        Ok(bytes)
    }
}
