use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Cursor,
    path::Path,
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::{
    application::key_lifecycle_service::KeyMaterialGenerator,
    domain::{
        knowledge_object::identity::BlobId,
        path::{CanonicalPath, MarkdownPath},
        sync::{
            DeviceId, EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent,
            SyncConflictDetails, SyncEntityRecord, SyncOperationPayload, SyncOperationReceipt,
            case_fold_path_key, validate_content_hash, validate_device_name,
            validate_portable_sync_path,
        },
    },
    infrastructure::{os_random_key_generator::OsRandomKeyGenerator, vault::VaultRoot},
};

use super::{
    AuthenticatedDevice, ChangesPage, RegisteredDevice, SnapshotPage, SyncStore, SyncStoreError,
    hash_device_token, load_meta_tx, now_rfc3339, scope_allows_path, sha256_prefixed,
};

const MAX_PAGE_LIMIT: usize = 500;

impl SyncStore {
    /// 계정에 바인딩된 동기화 기기를 등록하고 1회만 반환되는 32-byte 기기 토큰을 발급합니다.
    ///
    /// # Errors
    ///
    /// 기기 이름 검증, 난수 생성 또는 DB 기록에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn register_device(
        &self,
        account_id: &str,
        raw_device_name: &str,
    ) -> Result<RegisteredDevice, SyncStoreError> {
        let device_name = validate_device_name(raw_device_name)?;
        let raw_bytes = OsRandomKeyGenerator
            .generate()
            .map_err(|err| SyncStoreError::Integrity(format!("CSPRNG failed: {err}")))?;
        let token = Zeroizing::new(hex::encode(raw_bytes.as_ref()));
        let token_sha256 = hash_device_token(&token);
        let device_id = DeviceId::generate();
        let now = now_rfc3339();

        let conn = self.lock_conn()?;
        let meta = load_meta_tx(&conn)?;
        conn.execute(
            "INSERT INTO sync_devices (device_id, account_id, device_name, token_sha256, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                device_id.to_string(),
                account_id,
                device_name,
                token_sha256,
                now,
            ],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        Ok(RegisteredDevice {
            sync_vault_id: meta.sync_vault_id,
            log_generation: meta.log_generation,
            device_id,
            account_id: account_id.to_owned(),
            device_name,
            device_token: token,
        })
    }

    /// 등록된 기기의 접근 자격을 즉시 폐기합니다.
    ///
    /// # Errors
    ///
    /// 기기가 존재하지 않거나 다른 계정의 기기이면 [`SyncStoreError::UnauthorizedDevice`]를 반환합니다.
    pub fn revoke_device(
        &self,
        account_id: &str,
        device_id: DeviceId,
    ) -> Result<(), SyncStoreError> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE sync_devices
                 SET revoked_at = ?1
                 WHERE device_id = ?2 AND account_id = ?3 AND revoked_at IS NULL",
                params![now_rfc3339(), device_id.to_string(), account_id],
            )
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        if changed == 0 {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        Ok(())
    }

    /// Bearer 기기 토큰을 검증하고 활성(미폐기) 기기 정보를 반환합니다.
    ///
    /// # Errors
    ///
    /// 토큰이 잘못되었거나 기기가 폐기되었으면 [`SyncStoreError::UnauthorizedDevice`]를 반환합니다.
    pub fn authenticate_device(&self, token: &str) -> Result<AuthenticatedDevice, SyncStoreError> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        let digest = hash_device_token(token);
        let conn = self.lock_conn()?;
        let row: Option<(String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT device_id, account_id, device_name, revoked_at
                 FROM sync_devices
                 WHERE token_sha256 = ?1",
                params![digest],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        let Some((raw_id, account_id, device_name, revoked_at)) = row else {
            return Err(SyncStoreError::UnauthorizedDevice);
        };
        if revoked_at.is_some() {
            return Err(SyncStoreError::UnauthorizedDevice);
        }
        Ok(AuthenticatedDevice {
            device_id: DeviceId::parse(&raw_id)?,
            account_id,
            device_name,
        })
    }

    /// 디스크의 현재 Markdown 파일을 스캔해 REST·AI·외부 편집기 변경을 동기화 엔티티·변경 로그에 반영합니다.
    ///
    /// 기존 Markdown 원문·frontmatter는 수정하지 않고, 새로 발견된 파일에 `UUIDv7` `EntityId`를 부여합니다.
    ///
    /// # Errors
    ///
    /// 파일 읽기, Blob 저장 또는 DB 트랜잭션에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn reconcile_vault_to_log(
        &self,
        vault: &VaultRoot,
        max_markdown_bytes: u64,
    ) -> Result<usize, SyncStoreError> {
        let mut disk_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        scan_markdown_files(
            vault.canonical_path(),
            &mut Vec::new(),
            max_markdown_bytes,
            &mut disk_files,
        )?;

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;

        let existing = load_all_entities_tx(&tx)?;
        let mut by_path: HashMap<String, SyncEntityRecord> = HashMap::new();
        for rec in existing {
            if !rec.deleted && rec.kind == EntityKind::Markdown {
                by_path.insert(rec.path.clone(), rec);
            }
        }

        let now = now_rfc3339();
        let mut recorded = 0usize;

        for (path, bytes) in &disk_files {
            let hash = sha256_prefixed(bytes);
            let size = bytes.len() as u64;
            match by_path.remove(path) {
                Some(rec) if rec.content_hash.as_deref() == Some(hash.as_str()) => {}
                Some(rec) => {
                    let _ = self.blobs.store(Cursor::new(bytes.as_slice()))?;
                    let next_rev = rec.revision.saturating_add(1);
                    upsert_entity_and_change(
                        &tx,
                        &EntityMutation {
                            entity_id: rec.entity_id,
                            kind: EntityKind::Markdown,
                            path: path.clone(),
                            revision: next_rev,
                            content_hash: Some(hash),
                            size_bytes: size,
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
                            kind: EntityKind::Markdown,
                            path: path.clone(),
                            revision: 1,
                            content_hash: Some(hash),
                            size_bytes: size,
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
        max_markdown_bytes: u64,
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

        let mutation = dispatch_operation(
            &tx,
            vault,
            &self.blobs,
            max_markdown_bytes,
            scope,
            operation_id,
            device_id,
            payload,
        )?;

        let change_seq = upsert_entity_and_change(&tx, &mutation)?;
        let receipt = SyncOperationReceipt {
            operation_id,
            entity_id: mutation.entity_id,
            kind: mutation.kind,
            revision: mutation.revision,
            path: mutation.path,
            content_hash: mutation.content_hash,
            deleted: mutation.deleted,
            trashed_path: mutation.trashed_path,
            change_seq,
            replayed: false,
        };
        insert_receipt_tx(&tx, account_id, device_id, &payload_sha256, &receipt)?;
        tx.commit()
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(receipt)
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

#[allow(clippy::too_many_arguments)]
fn dispatch_operation(
    tx: &Connection,
    vault: &VaultRoot,
    blobs: &super::BlobStore,
    max_markdown_bytes: u64,
    scope: Option<&CanonicalPath>,
    operation_id: OperationId,
    device_id: DeviceId,
    payload: &SyncOperationPayload,
) -> Result<EntityMutation, SyncStoreError> {
    match payload {
        SyncOperationPayload::Create {
            entity_id,
            kind,
            path,
            content_utf8,
        } => apply_create(
            tx,
            vault,
            blobs,
            max_markdown_bytes,
            scope,
            *entity_id,
            *kind,
            path,
            content_utf8.as_deref(),
            operation_id,
            device_id,
        ),
        SyncOperationPayload::Replace {
            entity_id,
            base_revision,
            base_hash,
            content_utf8,
        } => apply_replace(
            tx,
            vault,
            blobs,
            max_markdown_bytes,
            scope,
            *entity_id,
            *base_revision,
            base_hash,
            content_utf8,
            operation_id,
            device_id,
        ),
        SyncOperationPayload::Move {
            entity_id,
            base_revision,
            from_path,
            to_path,
        } => apply_move(
            tx,
            vault,
            scope,
            *entity_id,
            *base_revision,
            from_path,
            to_path,
            operation_id,
            device_id,
        ),
        SyncOperationPayload::Trash {
            entity_id,
            base_revision,
            expected_path,
        } => apply_trash(
            tx,
            vault,
            scope,
            *entity_id,
            *base_revision,
            expected_path,
            operation_id,
            device_id,
        ),
        SyncOperationPayload::Restore {
            entity_id,
            base_revision,
            target_path,
        } => apply_restore(
            tx,
            vault,
            scope,
            *entity_id,
            *base_revision,
            target_path.as_deref(),
            operation_id,
            device_id,
        ),
    }
}

struct EntityMutation {
    entity_id: EntityId,
    kind: EntityKind,
    path: String,
    revision: u64,
    content_hash: Option<String>,
    size_bytes: u64,
    deleted: bool,
    trashed_path: Option<String>,
    operation_id: Option<OperationId>,
    device_id: Option<DeviceId>,
    timestamp: String,
}

#[allow(clippy::too_many_arguments)]
fn apply_create(
    tx: &Connection,
    vault: &VaultRoot,
    blobs: &super::BlobStore,
    max_markdown_bytes: u64,
    scope: Option<&CanonicalPath>,
    entity_id: EntityId,
    kind: EntityKind,
    raw_path: &str,
    content_utf8: Option<&str>,
    operation_id: OperationId,
    device_id: DeviceId,
) -> Result<EntityMutation, SyncStoreError> {
    let canonical = validate_portable_sync_path(raw_path, kind)?;
    if !scope_allows_path(scope, canonical.as_str()) {
        return Err(SyncStoreError::Forbidden);
    }
    if let Some(existing) = load_entity_by_id_tx(tx, entity_id)? {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "entity_id already exists".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(tx, canonical.as_str(), None)?;

    let (content_hash, size_bytes) = match kind {
        EntityKind::Markdown => {
            let body = content_utf8.unwrap_or("");
            if body.len() as u64 > max_markdown_bytes {
                return Err(SyncStoreError::PayloadTooLarge);
            }
            let target = resolve_or_create_parents(vault, &canonical)?;
            if target.exists() {
                return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
                    reason: "target path already exists on disk".into(),
                    entity_id: None,
                    current_revision: None,
                    current_hash: None,
                    current_path: Some(canonical.as_str().to_owned()),
                    deleted: Some(false),
                })));
            }
            write_atomic_file(&target, body.as_bytes())?;
            let stored = blobs.store(Cursor::new(body.as_bytes()))?;
            (Some(stored.blob_id.to_string()), stored.size_bytes)
        }
        EntityKind::Folder => {
            let target = resolve_or_create_parents(vault, &canonical)?;
            fs::create_dir_all(&target)?;
            (None, 0)
        }
        EntityKind::Attachment => {
            return Err(SyncStoreError::Integrity(
                "attachment create requires blob upload".into(),
            ));
        }
    };

    Ok(EntityMutation {
        entity_id,
        kind,
        path: canonical.to_string(),
        revision: 1,
        content_hash,
        size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(operation_id),
        device_id: Some(device_id),
        timestamp: now_rfc3339(),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_replace(
    tx: &Connection,
    vault: &VaultRoot,
    blobs: &super::BlobStore,
    max_markdown_bytes: u64,
    scope: Option<&CanonicalPath>,
    entity_id: EntityId,
    base_revision: u64,
    base_hash: &str,
    content_utf8: &str,
    operation_id: OperationId,
    device_id: DeviceId,
) -> Result<EntityMutation, SyncStoreError> {
    validate_content_hash(base_hash)?;
    if content_utf8.len() as u64 > max_markdown_bytes {
        return Err(SyncStoreError::PayloadTooLarge);
    }
    let existing =
        load_entity_by_id_tx(tx, entity_id)?.ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if !scope_allows_path(scope, &existing.path) {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.deleted
        || existing.revision != base_revision
        || existing.content_hash.as_deref() != Some(base_hash)
    {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: if existing.deleted {
                "entity has been deleted (tombstone)".into()
            } else {
                "base_revision or base_hash mismatch".into()
            },
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    let canonical = MarkdownPath::parse(&existing.path)?.as_canonical().clone();
    let target = resolve_or_create_parents(vault, &canonical)?;
    write_atomic_file(&target, content_utf8.as_bytes())?;
    let stored = blobs.store(Cursor::new(content_utf8.as_bytes()))?;

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: existing.path,
        revision: existing.revision.saturating_add(1),
        content_hash: Some(stored.blob_id.to_string()),
        size_bytes: stored.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(operation_id),
        device_id: Some(device_id),
        timestamp: now_rfc3339(),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_move(
    tx: &Connection,
    vault: &VaultRoot,
    scope: Option<&CanonicalPath>,
    entity_id: EntityId,
    base_revision: u64,
    from_path: &str,
    to_path: &str,
    operation_id: OperationId,
    device_id: DeviceId,
) -> Result<EntityMutation, SyncStoreError> {
    let existing =
        load_entity_by_id_tx(tx, entity_id)?.ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    let to_canonical = validate_portable_sync_path(to_path, existing.kind)?;
    if !scope_allows_path(scope, &existing.path) || !scope_allows_path(scope, to_canonical.as_str())
    {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.deleted || existing.revision != base_revision || existing.path != from_path {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "move base revision or source path mismatch".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(tx, to_canonical.as_str(), Some(entity_id))?;

    let from_canonical = CanonicalPath::parse(&existing.path)?;
    let src = vault
        .resolve_existing(&from_canonical)
        .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    let dst = resolve_or_create_parents(vault, &to_canonical)?;
    if dst.exists() && src != dst {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "move destination already exists".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(to_canonical.as_str().to_owned()),
            deleted: Some(false),
        })));
    }
    fs::rename(&src, &dst)?;

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: to_canonical.to_string(),
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(operation_id),
        device_id: Some(device_id),
        timestamp: now_rfc3339(),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_trash(
    tx: &Connection,
    vault: &VaultRoot,
    scope: Option<&CanonicalPath>,
    entity_id: EntityId,
    base_revision: u64,
    expected_path: &str,
    operation_id: OperationId,
    device_id: DeviceId,
) -> Result<EntityMutation, SyncStoreError> {
    let existing =
        load_entity_by_id_tx(tx, entity_id)?.ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    if !scope_allows_path(scope, &existing.path) {
        return Err(SyncStoreError::Forbidden);
    }
    if existing.deleted || existing.revision != base_revision || existing.path != expected_path {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "trash base revision or path mismatch".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }

    let now = OffsetDateTime::now_utc();
    let date_prefix = format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    );
    let trashed_rel = format!("_trash/{date_prefix}/{}", existing.path);
    let src_canonical = CanonicalPath::parse(&existing.path)?;
    if let Ok(src) = vault.resolve_existing(&src_canonical) {
        let trash_canonical = CanonicalPath::parse(&trashed_rel)?;
        let dst = resolve_or_create_parents(vault, &trash_canonical)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&src, &dst)?;
    }

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: existing.path,
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: true,
        trashed_path: Some(trashed_rel),
        operation_id: Some(operation_id),
        device_id: Some(device_id),
        timestamp: now_rfc3339(),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_restore(
    tx: &Connection,
    vault: &VaultRoot,
    scope: Option<&CanonicalPath>,
    entity_id: EntityId,
    base_revision: u64,
    target_path: Option<&str>,
    operation_id: OperationId,
    device_id: DeviceId,
) -> Result<EntityMutation, SyncStoreError> {
    let existing =
        load_entity_by_id_tx(tx, entity_id)?.ok_or(SyncStoreError::EntityNotFound(entity_id))?;
    let restore_raw = target_path.unwrap_or(&existing.path);
    let restore_canonical = validate_portable_sync_path(restore_raw, existing.kind)?;
    if !scope_allows_path(scope, &existing.path)
        || !scope_allows_path(scope, restore_canonical.as_str())
    {
        return Err(SyncStoreError::Forbidden);
    }
    if !existing.deleted || existing.revision != base_revision {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "restore requires deleted tombstone at matching base_revision".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(existing.path),
            deleted: Some(existing.deleted),
        })));
    }
    ensure_no_case_path_collision_tx(tx, restore_canonical.as_str(), Some(entity_id))?;

    let dst = resolve_or_create_parents(vault, &restore_canonical)?;
    if dst.exists() {
        return Err(SyncStoreError::Conflict(Box::new(SyncConflictDetails {
            reason: "restore destination already exists".into(),
            entity_id: Some(existing.entity_id),
            current_revision: Some(existing.revision),
            current_hash: existing.content_hash,
            current_path: Some(restore_canonical.as_str().to_owned()),
            deleted: Some(existing.deleted),
        })));
    }
    if let Some(trashed) = &existing.trashed_path {
        let trash_canonical = CanonicalPath::parse(trashed)?;
        let src = vault
            .resolve_existing(&trash_canonical)
            .map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
        fs::rename(&src, &dst)?;
    }

    Ok(EntityMutation {
        entity_id,
        kind: existing.kind,
        path: restore_canonical.to_string(),
        revision: existing.revision.saturating_add(1),
        content_hash: existing.content_hash,
        size_bytes: existing.size_bytes,
        deleted: false,
        trashed_path: None,
        operation_id: Some(operation_id),
        device_id: Some(device_id),
        timestamp: now_rfc3339(),
    })
}

fn ensure_no_case_path_collision_tx(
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

fn resolve_or_create_parents(
    vault: &VaultRoot,
    canonical: &CanonicalPath,
) -> Result<std::path::PathBuf, SyncStoreError> {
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

fn write_atomic_file(target: &Path, bytes: &[u8]) -> Result<(), SyncStoreError> {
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
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_res?;
    Ok(())
}

fn scan_markdown_files(
    dir: &Path,
    segments: &mut Vec<String>,
    max_bytes: u64,
    out: &mut BTreeMap<String, Vec<u8>>,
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
            scan_markdown_files(&entry.path(), segments, max_bytes, out)?;
        } else if meta.is_file()
            && Path::new(&name).extension().is_some_and(|ext| ext == "md")
            && meta.len() <= max_bytes
        {
            let rel = segments.join("/");
            if MarkdownPath::parse(&rel).is_ok()
                && let Ok(bytes) = fs::read(entry.path())
                && std::str::from_utf8(&bytes).is_ok()
            {
                out.insert(rel, bytes);
            }
        }
        segments.pop();
    }
    Ok(())
}

fn upsert_entity_and_change(tx: &Connection, m: &EntityMutation) -> Result<u64, SyncStoreError> {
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

    let seq = u64::try_from(tx.last_insert_rowid())
        .map_err(|_| SyncStoreError::Integrity("negative change seq".into()))?;
    Ok(seq)
}

fn find_receipt_tx(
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

fn insert_receipt_tx(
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

fn compute_operation_digest(payload: &SyncOperationPayload) -> Result<String, SyncStoreError> {
    let bytes =
        serde_json::to_vec(payload).map_err(|err| SyncStoreError::Integrity(err.to_string()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

fn latest_change_seq_tx(conn: &Connection) -> Result<u64, SyncStoreError> {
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

fn load_all_entities_tx(conn: &Connection) -> Result<Vec<SyncEntityRecord>, SyncStoreError> {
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

fn load_entity_by_id_tx(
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

type RawChangeRow = (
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

fn extract_change_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawChangeRow> {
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

fn parse_change_row(row: RawChangeRow) -> Result<SyncChangeEvent, SyncStoreError> {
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
