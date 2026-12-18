use std::{
    collections::BTreeMap,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use postgres::{Client, NoTls};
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

const INK_MEDIA_TYPE: &str = "application/vnd.knowledgeos.ink+json";
const MAX_OBJECT_BLOB_BYTES: u64 = 25 * 1024 * 1024;

const INIT_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS knowledge_objects (
    object_id TEXT PRIMARY KEY,
    object_type TEXT NOT NULL,
    revision BIGINT NOT NULL CHECK (revision >= 1),
    title TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    owner_account TEXT NOT NULL,
    scope_root TEXT NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    original_media_type TEXT NOT NULL,
    original_size_bytes BIGINT NOT NULL CHECK (original_size_bytes > 0),
    captured_at TEXT NOT NULL,
    received_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS object_revisions (
    object_id TEXT NOT NULL REFERENCES knowledge_objects(object_id) ON DELETE CASCADE,
    revision BIGINT NOT NULL CHECK (revision >= 1),
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    PRIMARY KEY (object_id, revision)
);

CREATE TABLE IF NOT EXISTS object_idempotency_keys (
    owner_account TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    object_id TEXT NOT NULL REFERENCES knowledge_objects(object_id) ON DELETE CASCADE,
    revision BIGINT NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (owner_account, idempotency_key)
);
";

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
pub enum PgObjectError {
    #[error("invalid idempotency key")]
    InvalidIdempotencyKey,

    #[error("idempotency key already used with different payload")]
    IdempotencyConflict,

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

    #[error("PostgreSQL error: {0}")]
    Database(#[from] postgres::Error),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("storage integrity mismatch: {0}")]
    Integrity(String),

    #[error("object storage worker disconnected")]
    WorkerDisconnected,
}

type PgJob = Box<dyn FnOnce(&mut Client) + Send + 'static>;

/// `PostgreSQL` 메타데이터/멱등성 테이블과 파일 기반 `BlobStore`·`ObjectStore`를 조율합니다.
///
/// `postgres::Client`는 내부적으로 `tokio` 런타임을 사용하므로 `#[tokio::main]` 스레드와
/// 분리된 전용 OS 스레드에서 모든 DB 작업을 직렬 실행합니다.
#[derive(Clone)]
pub struct PgObjectStorage {
    blobs: BlobStore,
    objects: ObjectStore,
    tx: mpsc::Sender<PgJob>,
}

impl std::fmt::Debug for PgObjectStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgObjectStorage")
            .field("blobs", &self.blobs.root())
            .field("objects", &self.objects.root())
            .finish_non_exhaustive()
    }
}

impl PgObjectStorage {
    /// 파일 기반 `BlobStore`·`ObjectStore`와 `PostgreSQL` 스키마를 초기화합니다.
    ///
    /// # Errors
    ///
    /// 파일 저장소 경로 준비나 `PostgreSQL` 연결·스키마 초기화에 실패하면 오류를 반환합니다.
    pub fn open(object_root: &Path, postgres_url: String) -> Result<Self, PgObjectError> {
        fs::create_dir_all(object_root)?;
        let abs_root = fs::canonicalize(object_root)?;
        let blobs = BlobStore::open(abs_root.join("blobs"), MAX_OBJECT_BLOB_BYTES)?;
        let objects = ObjectStore::open(abs_root.join("objects"), blobs.clone())?;

        let (tx, rx) = mpsc::channel::<PgJob>();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), PgObjectError>>(1);
        thread::Builder::new()
            .name("knowledgeos-pg".into())
            .spawn(move || {
                let mut client = match Client::connect(&postgres_url, NoTls) {
                    Ok(client) => client,
                    Err(err) => {
                        let _ = init_tx.send(Err(PgObjectError::Database(err)));
                        return;
                    }
                };
                if let Err(err) = client.batch_execute(INIT_SCHEMA_SQL) {
                    let _ = init_tx.send(Err(PgObjectError::Database(err)));
                    return;
                }
                let _ = init_tx.send(Ok(()));
                for job in rx {
                    if client.is_closed()
                        && let Ok(reconnected) = Client::connect(&postgres_url, NoTls)
                    {
                        client = reconnected;
                    }
                    job(&mut client);
                }
            })?;

        init_rx
            .recv()
            .map_err(|_| PgObjectError::WorkerDisconnected)??;

        Ok(Self { blobs, objects, tx })
    }

    fn with_client<T, F>(&self, op: F) -> Result<T, PgObjectError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Client) -> Result<T, PgObjectError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(Box::new(move |client| {
                let _ = reply_tx.send(op(client));
            }))
            .map_err(|_| PgObjectError::WorkerDisconnected)?;
        reply_rx
            .recv()
            .map_err(|_| PgObjectError::WorkerDisconnected)?
    }

    #[must_use]
    pub fn blobs_root(&self) -> &Path {
        self.blobs.root()
    }

    #[must_use]
    pub fn objects_root(&self) -> &Path {
        self.objects.root()
    }

    /// 합성 또는 기기에서 올라온 Ink Object를 원본 선행 + `PostgreSQL` 트랜잭션으로 멱등 게시합니다.
    ///
    /// # Errors
    ///
    /// Ink 검증, 멱등성 충돌, 파일 저장 또는 DB 커밋이 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn publish_ink(
        &self,
        request: &PublishInkRequest,
    ) -> Result<PublishInkResult, PgObjectError> {
        validate_idempotency_key(&request.idempotency_key)?;
        // 1. Strict InkDocument 검증
        let _parsed_ink = InkDocument::parse_json(request.ink_json.as_bytes())?;
        let request_sha256 = compute_request_digest(request);

        // 2. 기존 멱등 키 조회
        if let Some(existing) =
            self.find_idempotency_record(&request.owner_account, &request.idempotency_key)?
        {
            if existing.request_sha256 != request_sha256 {
                return Err(PgObjectError::IdempotencyConflict);
            }
            let summary = self.load_summary_by_id(existing.object_id)?;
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
            .map_err(|e| PgObjectError::Integrity(e.to_string()))?;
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

        let (final_manifest, manifest_hash) = match self.objects.create(&manifest) {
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
                    return Err(PgObjectError::IdempotencyConflict);
                }
            }
            Err(error) => return Err(PgObjectError::ObjectStore(error)),
        };

        // 5. PostgreSQL 트랜잭션 커밋
        let summary = self.commit_published_object(
            &final_manifest,
            manifest_hash,
            stored_blob.blob_id,
            stored_blob.size_bytes,
            request,
            &request_sha256,
        )?;

        Ok(PublishInkResult {
            summary,
            replayed: false,
        })
    }

    /// 계정 권한 범위(`scope`) 안의 Object 목록을 반환합니다.
    ///
    /// # Errors
    ///
    /// `PostgreSQL` 조회가 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn list_objects(
        &self,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<ObjectSummary>, PgObjectError> {
        let scope = scope.cloned();
        self.with_client(move |client| {
            let rows = client.query(
                "SELECT object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                        manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                        captured_at, received_at, updated_at
                 FROM knowledge_objects
                 ORDER BY updated_at DESC, object_id DESC",
                &[],
            )?;
            let mut results = Vec::new();
            for row in rows {
                let summary = row_to_summary(&row)?;
                if scope_allows_object(scope.as_ref(), &summary.scope_root) {
                    results.push(summary);
                }
            }
            Ok(results)
        })
    }

    /// 단일 Object를 권한 검증 + 원본 파일 무결성 검증과 함께 조회합니다.
    ///
    /// # Errors
    ///
    /// 존재하지 않거나, 권한 밖이거나, 원본 파일이 손상/불일치하면 오류를 반환합니다.
    pub fn get_object(
        &self,
        object_id: ObjectId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectDetail, PgObjectError> {
        let summary = self.load_summary_by_id(object_id)?;
        if !scope_allows_object(scope, &summary.scope_root) {
            return Err(PgObjectError::Forbidden);
        }
        let snapshot = self.objects.read(object_id)?;
        if snapshot.hash.to_string() != summary.manifest_hash
            || snapshot.manifest.revision() != summary.revision
        {
            return Err(PgObjectError::Integrity(format!(
                "manifest drift for object {object_id}"
            )));
        }

        let ink_document = if summary.object_type == KnowledgeObjectType::InkNote {
            let blob_id = BlobId::parse(&summary.original_blob_id)
                .map_err(|e| PgObjectError::Integrity(e.to_string()))?;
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

    /// Object가 참조하는 원본 blob 바이트를 권한 및 SHA-256 검증 후 반환합니다.
    ///
    /// # Errors
    ///
    /// Object/blob이 없거나 권한 밖이거나 무결성 검증에 실패하면 오류를 반환합니다.
    pub fn get_object_blob(
        &self,
        object_id: ObjectId,
        blob_id: BlobId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectBlobPayload, PgObjectError> {
        let summary = self.load_summary_by_id(object_id)?;
        if !scope_allows_object(scope, &summary.scope_root) {
            return Err(PgObjectError::Forbidden);
        }
        let snapshot = self.objects.read(object_id)?;
        let artifact = snapshot
            .manifest
            .artifacts()
            .iter()
            .find(|a| a.blob().blob_id() == blob_id)
            .ok_or(PgObjectError::BlobNotFound(blob_id))?;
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

    /// `PostgreSQL` 레코드와 파일 기반 `ObjectStore`·`BlobStore`의 정합성을 전수 검증합니다.
    ///
    /// # Errors
    ///
    /// DB 조회가 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn reconcile(&self) -> Result<ObjectReconcileReport, PgObjectError> {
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

    fn find_idempotency_record(
        &self,
        owner_account: &str,
        idempotency_key: &str,
    ) -> Result<Option<IdempotencyRecord>, PgObjectError> {
        let owner = owner_account.to_owned();
        let key = idempotency_key.to_owned();
        self.with_client(move |client| {
            let row = client.query_opt(
                "SELECT request_sha256, object_id
                 FROM object_idempotency_keys
                 WHERE owner_account = $1 AND idempotency_key = $2",
                &[&owner, &key],
            )?;
            match row {
                Some(row) => {
                    let request_sha256: String = row.get(0);
                    let raw_id: String = row.get(1);
                    let object_id = ObjectId::parse(&raw_id)
                        .map_err(|e| PgObjectError::Integrity(e.to_string()))?;
                    Ok(Some(IdempotencyRecord {
                        request_sha256,
                        object_id,
                    }))
                }
                None => Ok(None),
            }
        })
    }

    fn load_summary_by_id(&self, object_id: ObjectId) -> Result<ObjectSummary, PgObjectError> {
        self.with_client(move |client| {
            let id_str = object_id.to_string();
            let row = client
                .query_opt(
                    "SELECT object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                            manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                            captured_at, received_at, updated_at
                     FROM knowledge_objects
                     WHERE object_id = $1",
                    &[&id_str],
                )?
                .ok_or(PgObjectError::NotFound(object_id))?;
            row_to_summary(&row)
        })
    }

    fn commit_published_object(
        &self,
        manifest: &ObjectManifest,
        manifest_hash: ManifestHash,
        blob_id: BlobId,
        blob_size: u64,
        request: &PublishInkRequest,
        request_sha256: &str,
    ) -> Result<ObjectSummary, PgObjectError> {
        let object_id = manifest.object_id();
        let object_type = manifest.object_type();
        let revision_u64 = manifest.revision();
        let title = manifest.title().to_owned();
        let tags = manifest.tags().to_vec();
        let object_id_str = object_id.to_string();
        let object_type_str = object_type_as_str(object_type);
        let revision = i64::try_from(revision_u64)
            .map_err(|_| PgObjectError::Integrity("revision overflow".into()))?;
        let tags_json =
            serde_json::to_string(&tags).map_err(|e| PgObjectError::Integrity(e.to_string()))?;
        let manifest_hash_str = manifest_hash.to_string();
        let blob_id_str = blob_id.to_string();
        let blob_size_i64 = i64::try_from(blob_size)
            .map_err(|_| PgObjectError::Integrity("blob size overflow".into()))?;
        let captured_at = manifest.captured_at().to_string();
        let received_at = manifest.received_at().to_string();
        let updated_at = manifest.updated_at().to_string();
        let owner_account = request.owner_account.clone();
        let scope_root = request.scope_root.clone();
        let idempotency_key = request.idempotency_key.clone();
        let request_sha256 = request_sha256.to_owned();

        self.with_client(move |client| {
            let mut tx = client.transaction()?;

            tx.execute(
                "INSERT INTO knowledge_objects (
                    object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                    manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                    captured_at, received_at, updated_at
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14)
                 ON CONFLICT (object_id) DO NOTHING",
                &[
                    &object_id_str,
                    &object_type_str,
                    &revision,
                    &title,
                    &tags_json,
                    &owner_account,
                    &scope_root,
                    &manifest_hash_str,
                    &blob_id_str,
                    &INK_MEDIA_TYPE,
                    &blob_size_i64,
                    &captured_at,
                    &received_at,
                    &updated_at,
                ],
            )?;

            tx.execute(
                "INSERT INTO object_revisions (
                    object_id, revision, manifest_hash, original_blob_id, recorded_at
                 ) VALUES ($1,$2,$3,$4,$5)
                 ON CONFLICT (object_id, revision) DO NOTHING",
                &[
                    &object_id_str,
                    &revision,
                    &manifest_hash_str,
                    &blob_id_str,
                    &received_at,
                ],
            )?;

            tx.execute(
                "INSERT INTO object_idempotency_keys (
                    owner_account, idempotency_key, request_sha256, object_id, revision,
                    manifest_hash, original_blob_id, created_at
                 ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                 ON CONFLICT (owner_account, idempotency_key) DO NOTHING",
                &[
                    &owner_account,
                    &idempotency_key,
                    &request_sha256,
                    &object_id_str,
                    &revision,
                    &manifest_hash_str,
                    &blob_id_str,
                    &received_at,
                ],
            )?;

            tx.commit()?;

            Ok(ObjectSummary {
                object_id,
                object_type,
                revision: revision_u64,
                title,
                tags,
                owner_account,
                scope_root,
                manifest_hash: manifest_hash_str,
                original_blob_id: blob_id_str,
                original_media_type: INK_MEDIA_TYPE.to_owned(),
                original_size_bytes: blob_size,
                captured_at,
                received_at,
                updated_at,
            })
        })
    }
}

struct IdempotencyRecord {
    request_sha256: String,
    object_id: ObjectId,
}

fn validate_idempotency_key(key: &str) -> Result<(), PgObjectError> {
    if key.is_empty() || key.len() > 128 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(PgObjectError::InvalidIdempotencyKey);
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

const fn object_type_as_str(kind: KnowledgeObjectType) -> &'static str {
    match kind {
        KnowledgeObjectType::VoiceNote => "voice_note",
        KnowledgeObjectType::InkNote => "ink_note",
    }
}

fn parse_object_type(raw: &str) -> Result<KnowledgeObjectType, PgObjectError> {
    match raw {
        "voice_note" => Ok(KnowledgeObjectType::VoiceNote),
        "ink_note" => Ok(KnowledgeObjectType::InkNote),
        other => Err(PgObjectError::Integrity(format!(
            "unknown object_type: {other}"
        ))),
    }
}

fn row_to_summary(row: &postgres::Row) -> Result<ObjectSummary, PgObjectError> {
    let raw_id: String = row.get(0);
    let raw_type: String = row.get(1);
    let revision_i64: i64 = row.get(2);
    let tags_json: String = row.get(4);
    let size_i64: i64 = row.get(10);

    let object_id =
        ObjectId::parse(&raw_id).map_err(|e| PgObjectError::Integrity(e.to_string()))?;
    let object_type = parse_object_type(&raw_type)?;
    let revision = u64::try_from(revision_i64)
        .map_err(|_| PgObjectError::Integrity("negative revision".into()))?;
    let tags: Vec<String> =
        serde_json::from_str(&tags_json).map_err(|e| PgObjectError::Integrity(e.to_string()))?;
    let original_size_bytes = u64::try_from(size_i64)
        .map_err(|_| PgObjectError::Integrity("negative blob size".into()))?;

    Ok(ObjectSummary {
        object_id,
        object_type,
        revision,
        title: row.get(3),
        tags,
        owner_account: row.get(5),
        scope_root: row.get(6),
        manifest_hash: row.get(7),
        original_blob_id: row.get(8),
        original_media_type: row.get(9),
        original_size_bytes,
        captured_at: row.get(11),
        received_at: row.get(12),
        updated_at: row.get(13),
    })
}

/// 테스트/복구 경로에서 사용하지 않을 때도 경로 유틸을 노출합니다.
#[must_use]
pub fn default_object_root(state_root: &Path) -> PathBuf {
    state_root.join("object-store")
}
