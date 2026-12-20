use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    application::key_lifecycle_service::KeyMaterialGenerator,
    domain::{
        knowledge_object::identity::BlobId,
        path::{AttachmentPath, CanonicalPath, MarkdownPath},
        sync::{
            DeviceId, EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent,
            SyncConflictDetails, SyncEntityRecord, SyncOperationPayload, SyncOperationReceipt,
            case_fold_path_key, validate_content_hash, validate_device_name,
        },
    },
    infrastructure::{
        object_storage::{KnowledgeObjectStorage, ObjectSummary},
        os_random_key_generator::OsRandomKeyGenerator,
        vault::VaultRoot,
    },
};

use super::{
    AuthenticatedDevice, ChangesPage, RegisteredDevice, SnapshotPage, SyncStore, SyncStoreError,
    hash_device_token, load_meta_tx, now_rfc3339, scope_allows_path,
    server_apply::{ApplyContext, dispatch_operation},
    sha256_prefixed,
};

const MAX_PAGE_LIMIT: usize = 500;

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
    pub fn reconcile_vault_to_log(
        &self,
        vault: &VaultRoot,
        max_markdown_bytes: u64,
        max_attachment_bytes: u64,
    ) -> Result<usize, SyncStoreError> {
        let mut disk_files: BTreeMap<String, (EntityKind, Vec<u8>)> = BTreeMap::new();
        scan_vault_files(
            vault.canonical_path(),
            &mut Vec::new(),
            max_markdown_bytes,
            max_attachment_bytes,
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

        for (path, (kind, bytes)) in &disk_files {
            let hash = sha256_prefixed(bytes);
            let size = bytes.len() as u64;
            match by_path.remove(path) {
                Some(rec)
                    if rec.kind == *kind && rec.content_hash.as_deref() == Some(hash.as_str()) => {}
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
                            kind: *kind,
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
        fs::rename(&temp, target)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_res?;
    Ok(())
}

fn scan_vault_files(
    dir: &Path,
    segments: &mut Vec<String>,
    max_markdown_bytes: u64,
    max_attachment_bytes: u64,
    out: &mut BTreeMap<String, (EntityKind, Vec<u8>)>,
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
            scan_vault_files(
                &entry.path(),
                segments,
                max_markdown_bytes,
                max_attachment_bytes,
                out,
            )?;
        } else if meta.is_file() {
            let rel = segments.join("/");
            if Path::new(&name).extension().is_some_and(|ext| ext == "md") {
                if meta.len() <= max_markdown_bytes
                    && MarkdownPath::parse(&rel).is_ok()
                    && let Ok(bytes) = fs::read(entry.path())
                    && std::str::from_utf8(&bytes).is_ok()
                {
                    out.insert(rel, (EntityKind::Markdown, bytes));
                }
            } else if meta.len() <= max_attachment_bytes
                && AttachmentPath::parse(&rel).is_ok()
                && let Ok(bytes) = fs::read(entry.path())
            {
                out.insert(rel, (EntityKind::Attachment, bytes));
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
