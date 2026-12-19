use std::{
    collections::BTreeMap,
    fmt, fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use thiserror::Error;
use time::OffsetDateTime;

use crate::domain::{
    knowledge_object::{
        identity::{ArtifactId, BlobId, MediaType, ObjectId},
        ink_document::{InkDocument, InkDocumentError},
        manifest::{
            Artifact, ArtifactRole, ArtifactSourceKind, BlobDescriptor, KnowledgeObjectType,
            ManifestError, OBJECT_MANIFEST_SCHEMA_VERSION, ObjectManifest, ObjectOrigin, Timestamp,
        },
    },
    path::CanonicalPath,
};

use super::{
    blob_store::{BlobStore, BlobStoreError},
    object_store::{ManifestHash, ObjectStore, ObjectStoreError},
};

pub(crate) const INK_MEDIA_TYPE: &str = "application/vnd.knowledgeos.ink+json";
pub(crate) const MAX_OBJECT_BLOB_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct PublishInkRequest {
    pub object_id: Option<ObjectId>,
    pub idempotency_key: String,
    pub title: String,
    pub tags: Vec<String>,
    pub client: String,
    pub device_id: String,
    pub captured_at: Option<Timestamp>,
    pub ink_json: String,
    pub owner_account: String,
    pub scope_root: String,
}

#[derive(Clone, Debug)]
pub struct UpdateInkRequest {
    pub object_id: ObjectId,
    pub base_manifest_hash: String,
    pub title: String,
    pub tags: Vec<String>,
    pub ink_json: String,
    pub scope: Option<CanonicalPath>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectSummary {
    pub object_id: ObjectId,
    pub object_type: KnowledgeObjectType,
    pub revision: u64,
    pub title: String,
    pub tags: Vec<String>,
    pub owner_account: String,
    pub scope_root: String,
    pub manifest_hash: String,
    pub original_blob_id: String,
    pub original_media_type: String,
    pub original_size_bytes: u64,
    pub captured_at: String,
    pub received_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishInkResult {
    pub summary: ObjectSummary,
    pub replayed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectDetail {
    pub summary: ObjectSummary,
    pub manifest: ObjectManifest,
    pub ink_document: Option<InkDocument>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectBlobPayload {
    pub blob_id: BlobId,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObjectReconcileReport {
    pub checked: usize,
    pub verified: usize,
    pub mismatched: Vec<String>,
}

#[derive(Debug, Error)]
pub enum ObjectStorageError {
    #[error("invalid idempotency key")]
    InvalidIdempotencyKey,

    #[error("idempotency key already used with different payload")]
    IdempotencyConflict,

    #[error("invalid base_manifest_hash format")]
    InvalidBaseManifestHash,

    #[error("object manifest hash conflict; current manifest hash is {current_manifest_hash}")]
    Conflict { current_manifest_hash: String },

    #[error("object not found: {0}")]
    NotFound(ObjectId),

    #[error("blob not found in object: {0}")]
    BlobNotFound(BlobId),

    #[error("access denied to object")]
    Forbidden,

    #[error("invalid ink document: {0}")]
    InvalidInk(#[from] InkDocumentError),

    #[error("invalid object manifest: {0}")]
    InvalidManifest(#[from] ManifestError),

    #[error("blob store error: {0}")]
    BlobStore(#[from] BlobStoreError),

    #[error("object store error: {0}")]
    ObjectStore(#[from] ObjectStoreError),

    #[error("object catalog database error: {0}")]
    Database(String),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage integrity mismatch: {0}")]
    Integrity(String),

    #[error("object storage worker disconnected")]
    WorkerDisconnected,
}

/// Knowledge Object 메타데이터·멱등성 저장소(`PostgreSQL`, `SQLite` 등)와
/// 파일 기반 `BlobStore`·`ObjectStore`를 아우르는 공통 저장소 인터페이스입니다.
pub trait KnowledgeObjectStorage: fmt::Debug + Send + Sync {
    fn blobs_root(&self) -> &Path;

    fn objects_root(&self) -> &Path;

    /// Ink Object를 원본 선행 + 카탈로그 트랜잭션으로 멱등 게시합니다.
    ///
    /// # Errors
    ///
    /// Ink 검증, 멱등성 충돌, 파일 저장 또는 DB 커밋이 실패하면 [`ObjectStorageError`]를 반환합니다.
    fn publish_ink(
        &self,
        request: &PublishInkRequest,
    ) -> Result<PublishInkResult, ObjectStorageError>;

    /// 기존 Ink Object를 `base_manifest_hash` CAS와 새 immutable blob으로 revision `+1` 갱신합니다.
    ///
    /// # Errors
    ///
    /// 권한 밖, 존재하지 않음, hash 충돌, Ink/manifest 검증 실패 또는 DB/파일 오류 시 [`ObjectStorageError`]를 반환합니다.
    fn update_ink(&self, request: &UpdateInkRequest) -> Result<ObjectSummary, ObjectStorageError>;

    /// 계정 권한 범위(`scope`) 안의 Object 목록을 반환합니다.
    ///
    /// # Errors
    ///
    /// 카탈로그 조회가 실패하면 [`ObjectStorageError`]를 반환합니다.
    fn list_objects(
        &self,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<ObjectSummary>, ObjectStorageError>;

    /// 단일 Object를 권한 검증 + 원본 파일 무결성 검증과 함께 조회합니다.
    ///
    /// # Errors
    ///
    /// 존재하지 않거나, 권한 밖이거나, 원본 파일이 손상/불일치하면 오류를 반환합니다.
    fn get_object(
        &self,
        object_id: ObjectId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectDetail, ObjectStorageError>;

    /// Object가 참조하는 원본 blob 바이트를 권한 및 SHA-256 검증 후 반환합니다.
    ///
    /// # Errors
    ///
    /// Object/blob이 없거나 권한 밖이거나 무결성 검증에 실패하면 오류를 반환합니다.
    fn get_object_blob(
        &self,
        object_id: ObjectId,
        blob_id: BlobId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectBlobPayload, ObjectStorageError>;

    /// 카탈로그 레코드와 파일 기반 `ObjectStore`·`BlobStore`의 정합성을 전수 검증합니다.
    ///
    /// # Errors
    ///
    /// 카탈로그 조회가 실패하면 [`ObjectStorageError`]를 반환합니다.
    fn reconcile(&self) -> Result<ObjectReconcileReport, ObjectStorageError>;
}

#[derive(Clone, Debug)]
pub(crate) struct IdempotencyRecord {
    pub(crate) request_sha256: String,
    pub(crate) object_id: ObjectId,
}

#[derive(Clone, Debug)]
pub(crate) struct ObjectCommitRecord {
    pub(crate) object_id: ObjectId,
    pub(crate) object_type: KnowledgeObjectType,
    pub(crate) revision: u64,
    pub(crate) title: String,
    pub(crate) tags: Vec<String>,
    pub(crate) owner_account: String,
    pub(crate) scope_root: String,
    pub(crate) manifest_hash: String,
    pub(crate) original_blob_id: String,
    pub(crate) original_media_type: String,
    pub(crate) original_size_bytes: u64,
    pub(crate) captured_at: String,
    pub(crate) received_at: String,
    pub(crate) updated_at: String,
    pub(crate) idempotency_key: String,
    pub(crate) request_sha256: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ObjectUpdateRecord {
    pub(crate) object_id: ObjectId,
    pub(crate) expected_manifest_hash: String,
    pub(crate) revision: u64,
    pub(crate) title: String,
    pub(crate) tags: Vec<String>,
    pub(crate) manifest_hash: String,
    pub(crate) original_blob_id: String,
    pub(crate) original_media_type: String,
    pub(crate) original_size_bytes: u64,
    pub(crate) updated_at: String,
}

/// 백엔드별 DB 구현(`PostgreSQL`, `SQLite`)이 제공하는 메타데이터·멱등성 카탈로그 포트입니다.
pub(crate) trait ObjectCatalog: fmt::Debug + Send + Sync {
    fn find_idempotency_record(
        &self,
        owner_account: &str,
        idempotency_key: &str,
    ) -> Result<Option<IdempotencyRecord>, ObjectStorageError>;

    fn load_summary_by_id(&self, object_id: ObjectId) -> Result<ObjectSummary, ObjectStorageError>;

    fn list_all_summaries(&self) -> Result<Vec<ObjectSummary>, ObjectStorageError>;

    fn commit_published_object(
        &self,
        commit: &ObjectCommitRecord,
    ) -> Result<ObjectSummary, ObjectStorageError>;

    fn commit_updated_object(
        &self,
        update: &ObjectUpdateRecord,
    ) -> Result<ObjectSummary, ObjectStorageError>;
}

/// 원본 선행(`BlobStore` + `ObjectStore`) 계약과 DB 카탈로그 트랜잭션을 공통 실행하는 어댑터입니다.
#[derive(Clone)]
pub struct CatalogObjectStorage<C> {
    blobs: BlobStore,
    objects: ObjectStore,
    catalog: C,
}

impl<C: fmt::Debug> fmt::Debug for CatalogObjectStorage<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogObjectStorage")
            .field("blobs", &self.blobs.root())
            .field("objects", &self.objects.root())
            .field("catalog", &self.catalog)
            .finish()
    }
}

impl<C> CatalogObjectStorage<C> {
    pub(crate) fn open_roots(
        object_root: &Path,
    ) -> Result<(PathBuf, BlobStore, ObjectStore), ObjectStorageError> {
        fs::create_dir_all(object_root)?;
        let abs_root = fs::canonicalize(object_root)?;
        let blobs = BlobStore::open(abs_root.join("blobs"), MAX_OBJECT_BLOB_BYTES)?;
        let objects = ObjectStore::open(abs_root.join("objects"), blobs.clone())?;
        Ok((abs_root, blobs, objects))
    }

    pub(crate) const fn new(blobs: BlobStore, objects: ObjectStore, catalog: C) -> Self {
        Self {
            blobs,
            objects,
            catalog,
        }
    }

    #[must_use]
    pub fn blobs_root(&self) -> &Path {
        self.blobs.root()
    }

    #[must_use]
    pub fn objects_root(&self) -> &Path {
        self.objects.root()
    }
}

impl<C: ObjectCatalog> KnowledgeObjectStorage for CatalogObjectStorage<C> {
    fn blobs_root(&self) -> &Path {
        self.blobs.root()
    }

    fn objects_root(&self) -> &Path {
        self.objects.root()
    }

    fn publish_ink(
        &self,
        request: &PublishInkRequest,
    ) -> Result<PublishInkResult, ObjectStorageError> {
        validate_idempotency_key(&request.idempotency_key)?;
        // 1. Strict InkDocument 검증
        let _parsed_ink = InkDocument::parse_json(request.ink_json.as_bytes())?;
        let request_sha256 = compute_request_digest(request);

        // 2. 기존 멱등 키 조회
        if let Some(existing) = self
            .catalog
            .find_idempotency_record(&request.owner_account, &request.idempotency_key)?
        {
            if existing.request_sha256 != request_sha256 {
                return Err(ObjectStorageError::IdempotencyConflict);
            }
            let summary = self.catalog.load_summary_by_id(existing.object_id)?;
            // 원본 파일 무결성도 함께 확인
            let _ = self.objects.read(summary.object_id)?;
            return Ok(PublishInkResult {
                summary,
                replayed: true,
            });
        }

        // 3. 원본 Ink JSON을 immutable BlobStore에 저장 (content-addressed, 멱등적)
        let stored_blob = self.blobs.store(Cursor::new(request.ink_json.as_bytes()))?;

        // 4. ObjectManifest 구성 및 ObjectStore atomic publish
        let object_id = request.object_id.unwrap_or_else(ObjectId::generate);
        let now = Timestamp::try_from_datetime(OffsetDateTime::now_utc())?;
        let captured_at = request.captured_at.unwrap_or(now);
        let media_type = MediaType::parse(INK_MEDIA_TYPE)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let artifact = Artifact::try_new(
            ArtifactId::generate(),
            ArtifactRole::OriginalInk,
            ArtifactSourceKind::Original,
            BlobDescriptor::new(stored_blob.blob_id, media_type, stored_blob.size_bytes),
            now,
            None,
        )?;
        let origin = ObjectOrigin::try_new(request.client.clone(), request.device_id.clone())?;
        let manifest = ObjectManifest::try_new(
            OBJECT_MANIFEST_SCHEMA_VERSION,
            object_id,
            KnowledgeObjectType::InkNote,
            1,
            request.title.clone(),
            request.tags.clone(),
            captured_at,
            now,
            now,
            origin,
            vec![artifact],
            BTreeMap::new(),
        )?;

        let (final_manifest, manifest_hash): (ObjectManifest, ManifestHash) =
            match self.objects.create(&manifest) {
                Ok(published) => (manifest, published.manifest_hash),
                Err(ObjectStoreError::ObjectAlreadyExists(_)) => {
                    // 부분 실패 복구: 원본 publish 후 DB 커밋이 실패했던 동일 요청 재시도인지 검증
                    let snapshot = self.objects.read(object_id)?;
                    let same_blob = snapshot
                        .manifest
                        .artifacts()
                        .iter()
                        .any(|a| a.blob().blob_id() == stored_blob.blob_id);
                    if same_blob && snapshot.manifest.title() == request.title {
                        (snapshot.manifest, snapshot.hash)
                    } else {
                        return Err(ObjectStorageError::IdempotencyConflict);
                    }
                }
                Err(error) => return Err(ObjectStorageError::ObjectStore(error)),
            };

        // 5. 카탈로그 트랜잭션 커밋
        let commit = ObjectCommitRecord {
            object_id: final_manifest.object_id(),
            object_type: final_manifest.object_type(),
            revision: final_manifest.revision(),
            title: final_manifest.title().to_owned(),
            tags: final_manifest.tags().to_vec(),
            owner_account: request.owner_account.clone(),
            scope_root: request.scope_root.clone(),
            manifest_hash: manifest_hash.to_string(),
            original_blob_id: stored_blob.blob_id.to_string(),
            original_media_type: INK_MEDIA_TYPE.to_owned(),
            original_size_bytes: stored_blob.size_bytes,
            captured_at: final_manifest.captured_at().to_string(),
            received_at: final_manifest.received_at().to_string(),
            updated_at: final_manifest.updated_at().to_string(),
            idempotency_key: request.idempotency_key.clone(),
            request_sha256,
        };
        let summary = self.catalog.commit_published_object(&commit)?;

        Ok(PublishInkResult {
            summary,
            replayed: false,
        })
    }

    fn update_ink(&self, request: &UpdateInkRequest) -> Result<ObjectSummary, ObjectStorageError> {
        let existing = self.catalog.load_summary_by_id(request.object_id)?;
        if !scope_allows_object(request.scope.as_ref(), &existing.scope_root) {
            return Err(ObjectStorageError::Forbidden);
        }
        if existing.object_type != KnowledgeObjectType::InkNote {
            return Err(ObjectStorageError::Integrity(
                "cannot update non-ink object via ink endpoint".into(),
            ));
        }

        let base_hash = ManifestHash::parse(&request.base_manifest_hash)
            .map_err(|_| ObjectStorageError::InvalidBaseManifestHash)?;
        if existing.manifest_hash != base_hash.to_string() {
            return Err(ObjectStorageError::Conflict {
                current_manifest_hash: existing.manifest_hash,
            });
        }

        let _parsed_ink = InkDocument::parse_json(request.ink_json.as_bytes())?;
        let snapshot = self.objects.read(request.object_id)?;
        if snapshot.hash != base_hash {
            return Err(ObjectStorageError::Conflict {
                current_manifest_hash: snapshot.hash.to_string(),
            });
        }

        let stored_blob = self.blobs.store(Cursor::new(request.ink_json.as_bytes()))?;
        let now = Timestamp::try_from_datetime(OffsetDateTime::now_utc())?;
        let media_type = MediaType::parse(INK_MEDIA_TYPE)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let new_original = Artifact::try_new(
            ArtifactId::generate(),
            ArtifactRole::OriginalInk,
            ArtifactSourceKind::Original,
            BlobDescriptor::new(stored_blob.blob_id, media_type, stored_blob.size_bytes),
            now,
            None,
        )?;
        let mut artifacts: Vec<Artifact> = snapshot
            .manifest
            .artifacts()
            .iter()
            .filter(|a| a.role() != ArtifactRole::OriginalInk)
            .cloned()
            .collect();
        artifacts.insert(0, new_original);

        let next_revision =
            snapshot
                .manifest
                .revision()
                .checked_add(1)
                .ok_or(ObjectStorageError::ObjectStore(
                    ObjectStoreError::RevisionExhausted,
                ))?;
        let updated_manifest = ObjectManifest::try_new(
            OBJECT_MANIFEST_SCHEMA_VERSION,
            snapshot.manifest.object_id(),
            snapshot.manifest.object_type(),
            next_revision,
            request.title.clone(),
            request.tags.clone(),
            snapshot.manifest.captured_at(),
            snapshot.manifest.received_at(),
            now,
            snapshot.manifest.origin().clone(),
            artifacts,
            snapshot.manifest.extensions().clone(),
        )?;

        let updated_snapshot = match self.objects.update(&updated_manifest, base_hash) {
            Ok(snap) => snap,
            Err(ObjectStoreError::ManifestConflict { actual, .. }) => {
                return Err(ObjectStorageError::Conflict {
                    current_manifest_hash: actual.to_string(),
                });
            }
            Err(error) => return Err(ObjectStorageError::ObjectStore(error)),
        };

        let update = ObjectUpdateRecord {
            object_id: request.object_id,
            expected_manifest_hash: base_hash.to_string(),
            revision: next_revision,
            title: updated_manifest.title().to_owned(),
            tags: updated_manifest.tags().to_vec(),
            manifest_hash: updated_snapshot.hash.to_string(),
            original_blob_id: stored_blob.blob_id.to_string(),
            original_media_type: INK_MEDIA_TYPE.to_owned(),
            original_size_bytes: stored_blob.size_bytes,
            updated_at: updated_manifest.updated_at().to_string(),
        };
        self.catalog.commit_updated_object(&update)
    }

    fn list_objects(
        &self,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<ObjectSummary>, ObjectStorageError> {
        let all = self.catalog.list_all_summaries()?;
        Ok(all
            .into_iter()
            .filter(|summary| scope_allows_object(scope, &summary.scope_root))
            .collect())
    }

    fn get_object(
        &self,
        object_id: ObjectId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectDetail, ObjectStorageError> {
        let summary = self.catalog.load_summary_by_id(object_id)?;
        if !scope_allows_object(scope, &summary.scope_root) {
            return Err(ObjectStorageError::Forbidden);
        }
        let snapshot = self.objects.read(object_id)?;
        if snapshot.hash.to_string() != summary.manifest_hash
            || snapshot.manifest.revision() != summary.revision
        {
            return Err(ObjectStorageError::Integrity(format!(
                "manifest drift for object {object_id}"
            )));
        }

        let ink_document = if summary.object_type == KnowledgeObjectType::InkNote {
            let blob_id = BlobId::parse(&summary.original_blob_id)
                .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
            let blob_path = self
                .blobs
                .resolve_descriptor(blob_id, summary.original_size_bytes)?;
            let raw = fs::read(blob_path)?;
            Some(InkDocument::parse_json(&raw)?)
        } else {
            None
        };

        Ok(ObjectDetail {
            summary,
            manifest: snapshot.manifest,
            ink_document,
        })
    }

    fn get_object_blob(
        &self,
        object_id: ObjectId,
        blob_id: BlobId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectBlobPayload, ObjectStorageError> {
        let summary = self.catalog.load_summary_by_id(object_id)?;
        if !scope_allows_object(scope, &summary.scope_root) {
            return Err(ObjectStorageError::Forbidden);
        }
        let snapshot = self.objects.read(object_id)?;
        let artifact = snapshot
            .manifest
            .artifacts()
            .iter()
            .find(|a| a.blob().blob_id() == blob_id)
            .ok_or(ObjectStorageError::BlobNotFound(blob_id))?;
        let blob_path = self
            .blobs
            .resolve_descriptor(blob_id, artifact.blob().size_bytes())?;
        let bytes = fs::read(blob_path)?;
        Ok(ObjectBlobPayload {
            blob_id,
            media_type: artifact.blob().media_type().as_str().to_owned(),
            bytes,
        })
    }

    fn reconcile(&self) -> Result<ObjectReconcileReport, ObjectStorageError> {
        let all = self.list_objects(None)?;
        let mut verified = 0_usize;
        let mut mismatched = Vec::new();

        for summary in &all {
            let check = (|| -> Result<(), String> {
                let snapshot = self
                    .objects
                    .read(summary.object_id)
                    .map_err(|e| e.to_string())?;
                if snapshot.manifest.revision() != summary.revision {
                    return Err("revision mismatch".into());
                }
                if snapshot.hash.to_string() != summary.manifest_hash {
                    return Err("manifest_hash mismatch".into());
                }
                let blob_id =
                    BlobId::parse(&summary.original_blob_id).map_err(|e| e.to_string())?;
                self.blobs
                    .resolve_descriptor(blob_id, summary.original_size_bytes)
                    .map_err(|e| e.to_string())?;
                Ok(())
            })();
            match check {
                Ok(()) => verified += 1,
                Err(reason) => mismatched.push(format!("{}: {reason}", summary.object_id)),
            }
        }

        Ok(ObjectReconcileReport {
            checked: all.len(),
            verified,
            mismatched,
        })
    }
}

pub(crate) const fn object_type_as_str(kind: KnowledgeObjectType) -> &'static str {
    match kind {
        KnowledgeObjectType::VoiceNote => "voice_note",
        KnowledgeObjectType::InkNote => "ink_note",
    }
}

pub(crate) fn parse_object_type(raw: &str) -> Result<KnowledgeObjectType, ObjectStorageError> {
    match raw {
        "voice_note" => Ok(KnowledgeObjectType::VoiceNote),
        "ink_note" => Ok(KnowledgeObjectType::InkNote),
        other => Err(ObjectStorageError::Integrity(format!(
            "unknown object_type: {other}"
        ))),
    }
}

fn validate_idempotency_key(key: &str) -> Result<(), ObjectStorageError> {
    if key.is_empty() || key.len() > 128 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ObjectStorageError::InvalidIdempotencyKey);
    }
    Ok(())
}

fn compute_request_digest(request: &PublishInkRequest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(request.owner_account.as_bytes());
    hasher.update([0]);
    hasher.update(request.scope_root.as_bytes());
    hasher.update([0]);
    if let Some(id) = request.object_id {
        hasher.update(id.to_string().as_bytes());
    }
    hasher.update([0]);
    hasher.update(request.title.as_bytes());
    hasher.update([0]);
    for tag in &request.tags {
        hasher.update(tag.as_bytes());
        hasher.update([31]);
    }
    hasher.update([0]);
    hasher.update(request.ink_json.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn scope_allows_object(account_scope: Option<&CanonicalPath>, object_scope: &str) -> bool {
    let Some(account_root) = account_scope else {
        return true;
    };
    if object_scope.is_empty() {
        return false;
    }
    object_scope == account_root.as_str()
        || object_scope
            .strip_prefix(account_root.as_str())
            .is_some_and(|tail| tail.starts_with('/'))
}

/// 테스트/복구 경로에서 사용하지 않을 때도 경로 유틸을 노출합니다.
#[must_use]
pub fn default_object_root(state_root: &Path) -> PathBuf {
    state_root.join("object-store")
}
