use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use rusqlite::{Connection, OptionalExtension, params};

use crate::domain::knowledge_object::identity::ObjectId;

use super::object_storage::{
    CatalogObjectStorage, IdempotencyRecord, ObjectCatalog, ObjectCommitRecord, ObjectStorageError,
    ObjectSummary, ObjectUpdateRecord, object_type_as_str, parse_object_type,
};

const CATALOG_DB_FILE: &str = "object-catalog.sqlite";

const INIT_SCHEMA_SQL: &str = r"
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS knowledge_objects (
    object_id TEXT PRIMARY KEY,
    object_type TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    title TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    owner_account TEXT NOT NULL,
    scope_root TEXT NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    original_media_type TEXT NOT NULL,
    original_size_bytes INTEGER NOT NULL CHECK (original_size_bytes > 0),
    captured_at TEXT NOT NULL,
    received_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS object_revisions (
    object_id TEXT NOT NULL REFERENCES knowledge_objects(object_id) ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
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
    revision INTEGER NOT NULL,
    manifest_hash TEXT NOT NULL,
    original_blob_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (owner_account, idempotency_key)
);
";

/// 원격 DB 없이 로컬 `SQLite` 카탈로그와 `BlobStore`·`ObjectStore`를 결합한 Object 저장소입니다.
pub type SqliteObjectStorage = CatalogObjectStorage<SqliteObjectCatalog>;

#[derive(Clone)]
pub struct SqliteObjectCatalog {
    database_path: PathBuf,
    connection: Arc<Mutex<Connection>>,
}

impl fmt::Debug for SqliteObjectCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteObjectCatalog")
            .field("database_path", &self.database_path)
            .finish_non_exhaustive()
    }
}

impl SqliteObjectStorage {
    /// 파일 기반 `BlobStore`·`ObjectStore`와 로컬 `SQLite` 카탈로그 스키마를 초기화합니다.
    ///
    /// # Errors
    ///
    /// 파일 저장소 경로 준비나 `SQLite` DB 열기·스키마 초기화에 실패하면 오류를 반환합니다.
    pub fn open(object_root: &Path) -> Result<Self, ObjectStorageError> {
        let (abs_root, blobs, objects) = Self::open_roots(object_root)?;
        let database_path = abs_root.join(CATALOG_DB_FILE);
        reject_symlink_database(&database_path)?;
        let connection = Connection::open(&database_path)
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        restrict_database_permissions(&database_path)?;
        connection
            .execute_batch(INIT_SCHEMA_SQL)
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        let catalog = SqliteObjectCatalog {
            database_path,
            connection: Arc::new(Mutex::new(connection)),
        };
        Ok(Self::new(blobs, objects, catalog))
    }
}

impl ObjectCatalog for SqliteObjectCatalog {
    fn find_idempotency_record(
        &self,
        owner_account: &str,
        idempotency_key: &str,
    ) -> Result<Option<IdempotencyRecord>, ObjectStorageError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        let row = conn
            .query_row(
                "SELECT request_sha256, object_id
                 FROM object_idempotency_keys
                 WHERE owner_account = ?1 AND idempotency_key = ?2",
                params![owner_account, idempotency_key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        match row {
            Some((request_sha256, raw_id)) => {
                let object_id = ObjectId::parse(&raw_id)
                    .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
                Ok(Some(IdempotencyRecord {
                    request_sha256,
                    object_id,
                }))
            }
            None => Ok(None),
        }
    }

    fn load_summary_by_id(&self, object_id: ObjectId) -> Result<ObjectSummary, ObjectStorageError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        let id_str = object_id.to_string();
        let row = conn
            .query_row(
                "SELECT object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                        manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                        captured_at, received_at, updated_at
                 FROM knowledge_objects
                 WHERE object_id = ?1",
                params![id_str],
                extract_raw_summary_row,
            )
            .optional()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?
            .ok_or(ObjectStorageError::NotFound(object_id))?;
        parse_summary_row(row)
    }

    fn list_all_summaries(&self) -> Result<Vec<ObjectSummary>, ObjectStorageError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        let mut stmt = conn
            .prepare(
                "SELECT object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                        manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                        captured_at, received_at, updated_at
                 FROM knowledge_objects
                 ORDER BY updated_at DESC, object_id DESC",
            )
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        let raw_rows = stmt
            .query_map([], extract_raw_summary_row)
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
        raw_rows.into_iter().map(parse_summary_row).collect()
    }

    fn commit_published_object(
        &self,
        commit: &ObjectCommitRecord,
    ) -> Result<ObjectSummary, ObjectStorageError> {
        let object_id_str = commit.object_id.to_string();
        let object_type_str = object_type_as_str(commit.object_type);
        let revision = i64::try_from(commit.revision)
            .map_err(|_| ObjectStorageError::Integrity("revision overflow".into()))?;
        let tags_json = serde_json::to_string(&commit.tags)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let blob_size_i64 = i64::try_from(commit.original_size_bytes)
            .map_err(|_| ObjectStorageError::Integrity("blob size overflow".into()))?;

        let mut conn = self
            .connection
            .lock()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        let tx = conn
            .transaction()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        tx.execute(
            "INSERT INTO knowledge_objects (
                object_id, object_type, revision, title, tags_json, owner_account, scope_root,
                manifest_hash, original_blob_id, original_media_type, original_size_bytes,
                captured_at, received_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT (object_id) DO NOTHING",
            params![
                object_id_str,
                object_type_str,
                revision,
                commit.title,
                tags_json,
                commit.owner_account,
                commit.scope_root,
                commit.manifest_hash,
                commit.original_blob_id,
                commit.original_media_type,
                blob_size_i64,
                commit.captured_at,
                commit.received_at,
                commit.updated_at,
            ],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        tx.execute(
            "INSERT INTO object_revisions (
                object_id, revision, manifest_hash, original_blob_id, recorded_at
             ) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT (object_id, revision) DO NOTHING",
            params![
                object_id_str,
                revision,
                commit.manifest_hash,
                commit.original_blob_id,
                commit.received_at,
            ],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        tx.execute(
            "INSERT INTO object_idempotency_keys (
                owner_account, idempotency_key, request_sha256, object_id, revision,
                manifest_hash, original_blob_id, created_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT (owner_account, idempotency_key) DO NOTHING",
            params![
                commit.owner_account,
                commit.idempotency_key,
                commit.request_sha256,
                object_id_str,
                revision,
                commit.manifest_hash,
                commit.original_blob_id,
                commit.received_at,
            ],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        tx.commit()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        Ok(ObjectSummary {
            object_id: commit.object_id,
            object_type: commit.object_type,
            revision: commit.revision,
            title: commit.title.clone(),
            tags: commit.tags.clone(),
            owner_account: commit.owner_account.clone(),
            scope_root: commit.scope_root.clone(),
            manifest_hash: commit.manifest_hash.clone(),
            original_blob_id: commit.original_blob_id.clone(),
            original_media_type: commit.original_media_type.clone(),
            original_size_bytes: commit.original_size_bytes,
            captured_at: commit.captured_at.clone(),
            received_at: commit.received_at.clone(),
            updated_at: commit.updated_at.clone(),
        })
    }

    fn commit_updated_object(
        &self,
        update: &ObjectUpdateRecord,
    ) -> Result<ObjectSummary, ObjectStorageError> {
        let object_id_str = update.object_id.to_string();
        let revision = i64::try_from(update.revision)
            .map_err(|_| ObjectStorageError::Integrity("revision overflow".into()))?;
        let tags_json = serde_json::to_string(&update.tags)
            .map_err(|e| ObjectStorageError::Integrity(e.to_string()))?;
        let blob_size_i64 = i64::try_from(update.original_size_bytes)
            .map_err(|_| ObjectStorageError::Integrity("blob size overflow".into()))?;

        let mut conn = self
            .connection
            .lock()
            .map_err(|_| ObjectStorageError::WorkerDisconnected)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        let changed = tx
            .execute(
                "UPDATE knowledge_objects
                 SET revision = ?1, title = ?2, tags_json = ?3, manifest_hash = ?4,
                     original_blob_id = ?5, original_media_type = ?6, original_size_bytes = ?7,
                     updated_at = ?8
                 WHERE object_id = ?9 AND manifest_hash = ?10",
                params![
                    revision,
                    update.title,
                    tags_json,
                    update.manifest_hash,
                    update.original_blob_id,
                    update.original_media_type,
                    blob_size_i64,
                    update.updated_at,
                    object_id_str,
                    update.expected_manifest_hash,
                ],
            )
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        if changed == 0 {
            let current: Option<String> = tx
                .query_row(
                    "SELECT manifest_hash FROM knowledge_objects WHERE object_id = ?1",
                    params![object_id_str],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|err| ObjectStorageError::Database(err.to_string()))?;
            return match current {
                Some(current_manifest_hash) => Err(ObjectStorageError::Conflict {
                    current_manifest_hash,
                }),
                None => Err(ObjectStorageError::NotFound(update.object_id)),
            };
        }

        tx.execute(
            "INSERT INTO object_revisions (
                object_id, revision, manifest_hash, original_blob_id, recorded_at
             ) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT (object_id, revision) DO NOTHING",
            params![
                object_id_str,
                revision,
                update.manifest_hash,
                update.original_blob_id,
                update.updated_at,
            ],
        )
        .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        let raw = tx
            .query_row(
                "SELECT object_id, object_type, revision, title, tags_json, owner_account,
                        scope_root, manifest_hash, original_blob_id, original_media_type,
                        original_size_bytes, captured_at, received_at, updated_at
                 FROM knowledge_objects
                 WHERE object_id = ?1",
                params![object_id_str],
                extract_raw_summary_row,
            )
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        tx.commit()
            .map_err(|err| ObjectStorageError::Database(err.to_string()))?;

        parse_summary_row(raw)
    }
}

fn reject_symlink_database(path: &Path) -> Result<(), ObjectStorageError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(ObjectStorageError::Integrity(format!(
                    "object catalog database must be a regular file: {}",
                    path.display()
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(ObjectStorageError::Io(err)),
    }
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn restrict_database_permissions(path: &Path) -> Result<(), ObjectStorageError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

type RawSummaryRow = (
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
);

fn extract_raw_summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSummaryRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
    ))
}

fn parse_summary_row(row: RawSummaryRow) -> Result<ObjectSummary, ObjectStorageError> {
    let (
        raw_id,
        raw_type,
        revision_i64,
        title,
        tags_json,
        owner_account,
        scope_root,
        manifest_hash,
        original_blob_id,
        original_media_type,
        size_i64,
        captured_at,
        received_at,
        updated_at,
    ) = row;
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
        title,
        tags,
        owner_account,
        scope_root,
        manifest_hash,
        original_blob_id,
        original_media_type,
        original_size_bytes,
        captured_at,
        received_at,
        updated_at,
    })
}
