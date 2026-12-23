use std::{fmt, path::Path, sync::mpsc, thread};

use postgres::Client;

use crate::domain::{
    knowledge_object::identity::{BlobId, ObjectId},
    path::CanonicalPath,
};

use super::pg_tls::connect_object_postgres;

use super::object_storage::{
    CatalogObjectStorage, IdempotencyRecord, ObjectCatalog, ObjectCommitRecord, ObjectStorageError,
    ObjectUpdateRecord, object_type_as_str, parse_object_type,
};
pub use super::object_storage::{
    KnowledgeObjectStorage, ObjectBlobPayload, ObjectDetail, ObjectReconcileReport,
    ObjectStorageError as PgObjectError, ObjectSummary, PublishInkRequest, PublishInkResult,
    UpdateInkRequest, default_object_root,
};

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

type PgJob = Box<dyn FnOnce(&mut Client) + Send + 'static>;

#[derive(Clone)]
struct PgObjectCatalog {
    tx: mpsc::Sender<PgJob>,
}

impl fmt::Debug for PgObjectCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgObjectCatalog").finish_non_exhaustive()
    }
}

impl PgObjectCatalog {
    fn open(postgres_url: String) -> Result<Self, ObjectStorageError> {
        let (tx, rx) = mpsc::channel::<PgJob>();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), ObjectStorageError>>(1);
        thread::Builder::new()
            .name("knowledgeos-pg".into())
            .spawn(move || {
                let mut client = match connect_object_postgres(&postgres_url) {
                    Ok(client) => client,
                    Err(err) => {
                        let _ = init_tx.send(Err(ObjectStorageError::Database(err.to_string())));
                        return;
                    }
                };
                if let Err(err) = client.batch_execute(INIT_SCHEMA_SQL) {
                    let _ = init_tx.send(Err(ObjectStorageError::Database(err.to_string())));
                    return;
                }
                let _ = init_tx.send(Ok(()));
                for job in rx {
                    if client.is_closed()
                        && let Ok(reconnected) = connect_object_postgres(&postgres_url)
                    {
                        client = reconnected;
                    }
                    job(&mut client);
                }
            })?;

        init_rx
            .recv()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)??;

        Ok(Self { tx })
    }

    fn with_client<T, F>(&self, op: F) -> Result<T, ObjectStorageError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Client) -> Result<T, ObjectStorageError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(Box::new(move |client| {
                let _ = reply_tx.send(op(client));
            }))
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        reply_rx
            .recv()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?
    }
}

impl ObjectCatalog for PgObjectCatalog {
    fn find_idempotency_record(
        &self,
        owner_account: &str,
        idempotency_key: &str,
    ) -> Result<Option<IdempotencyRecord>, ObjectStorageError> {
        let owner = owner_account.to_owned();
        let key = idempotency_key.to_owned();
        self.with_client(move |client| {
            let row = client
                .query_opt(
                    "SELECT request_sha256, object_id
                     FROM object_idempotency_keys
                     WHERE owner_account = $1 AND idempotency_key = $2",
                    &[&owner, &key],
                )
                .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
            match row {
                Some(row) => {
                    let request_sha256: String = row.get(0);
                    let raw_id: String = row.get(1);
                    let object_id = ObjectId::parse(&raw_id)
                        .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
                    Ok(Some(IdempotencyRecord {
                        request_sha256,
                        object_id,
                    }))
                }
                None => Ok(None),
            }
        })
    }

    fn load_summary_by_id(&self, object_id: ObjectId) -> Result<ObjectSummary, ObjectStorageError> {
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
                )
                .map_err(|err| ObjectStorageError::Database(err.to_string()))?
                .ok_or(ObjectStorageError::NotFound(object_id))?;
            row_to_summary(&row)
        })
    }

    fn list_all_summaries(&self) -> Result<Vec<ObjectSummary>, ObjectStorageError> {
        self.with_client(move |client| {
            let rows = client
                .query(
                    "SELECT object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                            manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                            captured_at, received_at, updated_at
                     FROM knowledge_objects
                     ORDER BY updated_at DESC, object_id DESC",
                    &[],
                )
                .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
            rows.iter().map(row_to_summary).collect()
        })
    }

    fn commit_published_object(
        &self,
        commit: &ObjectCommitRecord,
    ) -> Result<ObjectSummary, ObjectStorageError> {
        let revision = i64::try_from(commit.revision)
            .map_err(|_| ObjectStorageError::Integrity("revision overflow".into()))?;
        let tags_json = serde_json::to_string(&commit.tags)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let blob_size_i64 = i64::try_from(commit.original_size_bytes)
            .map_err(|_| ObjectStorageError::Integrity("blob size overflow".into()))?;
        let record = commit.clone();

        self.with_client(move |client| {
            insert_published_object_tx(client, &record, revision, &tags_json, blob_size_i64)?;
            Ok(object_summary_from_commit(record))
        })
    }

    fn commit_updated_object(
        &self,
        update: &ObjectUpdateRecord,
    ) -> Result<ObjectSummary, ObjectStorageError> {
        let revision = i64::try_from(update.revision)
            .map_err(|_| ObjectStorageError::Integrity("revision overflow".into()))?;
        let tags_json = serde_json::to_string(&update.tags)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let blob_size_i64 = i64::try_from(update.original_size_bytes)
            .map_err(|_| ObjectStorageError::Integrity("blob size overflow".into()))?;
        let record = update.clone();

        self.with_client(move |client| {
            update_object_tx(client, &record, revision, &tags_json, blob_size_i64)
        })
    }
}

fn update_object_tx(
    client: &mut Client,
    update: &ObjectUpdateRecord,
    revision: i64,
    tags_json: &str,
    blob_size_i64: i64,
) -> Result<ObjectSummary, ObjectStorageError> {
    let object_id_str = update.object_id.to_string();
    let mut tx = client
        .transaction()
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    let changed = tx
        .execute(
            "UPDATE knowledge_objects
             SET revision = $1, title = $2, tags_json = $3, manifest_hash = $4,
                 original_blob_id = $5, original_media_type = $6, original_size_bytes = $7,
                 updated_at = $8
             WHERE object_id = $9 AND manifest_hash = $10",
            &[
                &revision,
                &update.title,
                &tags_json,
                &update.manifest_hash,
                &update.original_blob_id,
                &update.original_media_type,
                &blob_size_i64,
                &update.updated_at,
                &object_id_str,
                &update.expected_manifest_hash,
            ],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    if changed == 0 {
        let current = tx
            .query_opt(
                "SELECT manifest_hash FROM knowledge_objects WHERE object_id = $1",
                &[&object_id_str],
            )
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        return match current {
            Some(row) => Err(ObjectStorageError::Conflict {
                current_manifest_hash: row.get(0),
            }),
            None => Err(ObjectStorageError::NotFound(update.object_id)),
        };
    }

    tx.execute(
        "INSERT INTO object_revisions (
            object_id, revision, manifest_hash, original_blob_id, recorded_at
         ) VALUES ($1,$2,$3,$4,$5)
         ON CONFLICT (object_id, revision) DO NOTHING",
        &[
            &object_id_str,
            &revision,
            &update.manifest_hash,
            &update.original_blob_id,
            &update.updated_at,
        ],
    )
    .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    let row = tx
        .query_one(
            "SELECT object_id, object_type, revision, title, tags_json, owner_account,
                    scope_root, manifest_hash, original_blob_id, original_media_type,
                    original_size_bytes, captured_at, received_at, updated_at
             FROM knowledge_objects
             WHERE object_id = $1",
            &[&object_id_str],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    tx.commit()
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    row_to_summary(&row)
}

fn insert_published_object_tx(
    client: &mut Client,
    commit: &ObjectCommitRecord,
    revision: i64,
    tags_json: &str,
    blob_size_i64: i64,
) -> Result<(), ObjectStorageError> {
    let object_id_str = commit.object_id.to_string();
    let object_type_str = object_type_as_str(commit.object_type);
    let mut tx = client
        .transaction()
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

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
            &commit.title,
            &tags_json,
            &commit.owner_account,
            &commit.scope_root,
            &commit.manifest_hash,
            &commit.original_blob_id,
            &commit.original_media_type,
            &blob_size_i64,
            &commit.captured_at,
            &commit.received_at,
            &commit.updated_at,
        ],
    )
    .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    tx.execute(
        "INSERT INTO object_revisions (
            object_id, revision, manifest_hash, original_blob_id, recorded_at
         ) VALUES ($1,$2,$3,$4,$5)
         ON CONFLICT (object_id, revision) DO NOTHING",
        &[
            &object_id_str,
            &revision,
            &commit.manifest_hash,
            &commit.original_blob_id,
            &commit.received_at,
        ],
    )
    .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    tx.execute(
        "INSERT INTO object_idempotency_keys (
            owner_account, idempotency_key, request_sha256, object_id, revision,
            manifest_hash, original_blob_id, created_at
         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT (owner_account, idempotency_key) DO NOTHING",
        &[
            &commit.owner_account,
            &commit.idempotency_key,
            &commit.request_sha256,
            &object_id_str,
            &revision,
            &commit.manifest_hash,
            &commit.original_blob_id,
            &commit.received_at,
        ],
    )
    .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

    tx.commit()
        .map_err(|err| ObjectStorageError::Database(err.to_string()))
}

fn object_summary_from_commit(commit: ObjectCommitRecord) -> ObjectSummary {
    ObjectSummary {
        object_id: commit.object_id,
        object_type: commit.object_type,
        revision: commit.revision,
        title: commit.title,
        tags: commit.tags,
        owner_account: commit.owner_account,
        scope_root: commit.scope_root,
        manifest_hash: commit.manifest_hash,
        original_blob_id: commit.original_blob_id,
        original_media_type: commit.original_media_type,
        original_size_bytes: commit.original_size_bytes,
        captured_at: commit.captured_at,
        received_at: commit.received_at,
        updated_at: commit.updated_at,
    }
}

/// `PostgreSQL` 메타데이터/멱등성 테이블과 파일 기반 `BlobStore`·`ObjectStore`를 조율합니다.
///
/// `postgres::Client`는 내부적으로 `tokio` 런타임을 사용하므로 `#[tokio::main]` 스레드와
/// 분리된 전용 OS 스레드에서 모든 DB 작업을 직렬 실행합니다.
#[derive(Clone, Debug)]
pub struct PgObjectStorage {
    inner: CatalogObjectStorage<PgObjectCatalog>,
}

impl PgObjectStorage {
    /// 파일 기반 `BlobStore`·`ObjectStore`와 `PostgreSQL` 스키마를 초기화합니다.
    ///
    /// # Errors
    ///
    /// 파일 저장소 경로 준비나 `PostgreSQL` 연결·스키마 초기화에 실패하면 오류를 반환합니다.
    pub fn open(object_root: &Path, postgres_url: String) -> Result<Self, PgObjectError> {
        let (_abs_root, blobs, objects) =
            CatalogObjectStorage::<PgObjectCatalog>::open_roots(object_root)?;
        let catalog = PgObjectCatalog::open(postgres_url)?;
        Ok(Self {
            inner: CatalogObjectStorage::new(blobs, objects, catalog),
        })
    }

    #[must_use]
    pub fn blobs_root(&self) -> &Path {
        self.inner.blobs_root()
    }

    #[must_use]
    pub fn objects_root(&self) -> &Path {
        self.inner.objects_root()
    }

    /// # Errors
    ///
    /// Ink 검증, 멱등성 충돌, 파일 저장 또는 DB 커밋이 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn publish_ink(
        &self,
        request: &PublishInkRequest,
    ) -> Result<PublishInkResult, PgObjectError> {
        self.inner.publish_ink(request)
    }

    /// # Errors
    ///
    /// `PostgreSQL` 조회가 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn list_objects(
        &self,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<ObjectSummary>, PgObjectError> {
        self.inner.list_objects(scope)
    }

    /// # Errors
    ///
    /// 존재하지 않거나, 권한 밖이거나, 원본 파일이 손상/불일치하면 오류를 반환합니다.
    pub fn get_object(
        &self,
        object_id: ObjectId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectDetail, PgObjectError> {
        self.inner.get_object(object_id, scope)
    }

    /// # Errors
    ///
    /// Object/blob이 없거나 권한 밖이거나 무결성 검증에 실패하면 오류를 반환합니다.
    pub fn get_object_blob(
        &self,
        object_id: ObjectId,
        blob_id: BlobId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectBlobPayload, PgObjectError> {
        self.inner.get_object_blob(object_id, blob_id, scope)
    }

    /// # Errors
    ///
    /// DB 조회가 실패하면 [`PgObjectError`]를 반환합니다.
    pub fn reconcile(&self) -> Result<ObjectReconcileReport, PgObjectError> {
        self.inner.reconcile()
    }
}

impl KnowledgeObjectStorage for PgObjectStorage {
    fn blobs_root(&self) -> &Path {
        self.inner.blobs_root()
    }

    fn objects_root(&self) -> &Path {
        self.inner.objects_root()
    }

    fn publish_ink(
        &self,
        request: &PublishInkRequest,
    ) -> Result<PublishInkResult, ObjectStorageError> {
        self.inner.publish_ink(request)
    }

    fn update_ink(&self, request: &UpdateInkRequest) -> Result<ObjectSummary, ObjectStorageError> {
        self.inner.update_ink(request)
    }

    fn list_objects(
        &self,
        scope: Option<&CanonicalPath>,
    ) -> Result<Vec<ObjectSummary>, ObjectStorageError> {
        self.inner.list_objects(scope)
    }

    fn get_object(
        &self,
        object_id: ObjectId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectDetail, ObjectStorageError> {
        self.inner.get_object(object_id, scope)
    }

    fn get_object_blob(
        &self,
        object_id: ObjectId,
        blob_id: BlobId,
        scope: Option<&CanonicalPath>,
    ) -> Result<ObjectBlobPayload, ObjectStorageError> {
        self.inner.get_object_blob(object_id, blob_id, scope)
    }

    fn reconcile(&self) -> Result<ObjectReconcileReport, ObjectStorageError> {
        self.inner.reconcile()
    }
}

fn row_to_summary(row: &postgres::Row) -> Result<ObjectSummary, ObjectStorageError> {
    let raw_id: String = row.get(0);
    let raw_type: String = row.get(1);
    let revision_i64: i64 = row.get(2);
    let tags_json: String = row.get(4);
    let size_i64: i64 = row.get(10);

    let object_id =
        ObjectId::parse(&raw_id).map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
    let object_type = parse_object_type(&raw_type)?;
    let revision = u64::try_from(revision_i64)
        .map_err(|_| ObjectStorageError::Integrity("negative revision".into()))?;
    let tags: Vec<String> = serde_json::from_str(&tags_json)
        .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
    let original_size_bytes = u64::try_from(size_i64)
        .map_err(|_| ObjectStorageError::Integrity("negative blob size".into()))?;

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
