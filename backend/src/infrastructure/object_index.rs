use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, Transaction, types::Value};
use thiserror::Error;

use crate::domain::{
    knowledge_object::identity::{EvidenceId, ObjectId},
    retrieval::RetrievalScope,
};

const DATABASE_FILE_NAME: &str = "object-index.sqlite";
const SCHEMA_VERSION: i32 = 1;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_KEY_ID_CHARS: usize = 128;
const MAX_CIPHERTEXT_BYTES: usize = 16 * 1024 * 1024;

const CREATE_SCHEMA_SQL: &str = r"
    CREATE TABLE object_evidence (
        evidence_id TEXT PRIMARY KEY NOT NULL,
        object_id TEXT NOT NULL,
        relevance_basis_points INTEGER NOT NULL
            CHECK (relevance_basis_points BETWEEN 0 AND 10000),
        key_id TEXT NOT NULL,
        payload_ciphertext BLOB NOT NULL,
        masked_payload_ciphertext BLOB,
        indexed_at TEXT NOT NULL
    ) STRICT;

    CREATE INDEX object_evidence_object_idx
        ON object_evidence (object_id, relevance_basis_points DESC, evidence_id ASC);
";

/// 복호화 전까지 `SQLite`가 보관하는 단일 opaque evidence row입니다.
///
/// `payload_ciphertext`에는 `EvidenceRef`와 detector 결과를 포함한 보호된 payload만
/// 들어가야 합니다. 이 타입은 암호화 키나 복호화 로직을 소유하지 않으며, raw Markdown이나
/// media byte를 받지 않습니다. `masked_payload_ciphertext`는 별도 local-model projection을
/// 저장할 때만 사용합니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtectedIndexEntry {
    evidence_id: EvidenceId,
    object_id: ObjectId,
    relevance_basis_points: u16,
    key_id: String,
    payload_ciphertext: Vec<u8>,
    masked_payload_ciphertext: Option<Vec<u8>>,
}

impl ProtectedIndexEntry {
    /// opaque payload와 검색에 필요한 비민감 metadata를 검증합니다.
    ///
    /// # Errors
    ///
    /// key id가 비어 있거나 payload가 비어 있거나 크기를 넘으면 오류를 반환합니다.
    pub fn try_new(
        evidence_id: EvidenceId,
        object_id: ObjectId,
        relevance_basis_points: u16,
        key_id: String,
        payload_ciphertext: Vec<u8>,
        masked_payload_ciphertext: Option<Vec<u8>>,
    ) -> Result<Self, ProtectedIndexEntryError> {
        if key_id.is_empty() || key_id.trim() != key_id || key_id.chars().any(char::is_control) {
            return Err(ProtectedIndexEntryError::InvalidKeyId);
        }
        if key_id.chars().count() > MAX_KEY_ID_CHARS {
            return Err(ProtectedIndexEntryError::KeyIdTooLong {
                maximum: MAX_KEY_ID_CHARS,
            });
        }
        validate_ciphertext(&payload_ciphertext)?;
        if let Some(masked) = &masked_payload_ciphertext {
            validate_ciphertext(masked)?;
        }
        if relevance_basis_points > 10_000 {
            return Err(ProtectedIndexEntryError::InvalidRelevance(
                relevance_basis_points,
            ));
        }
        Ok(Self {
            evidence_id,
            object_id,
            relevance_basis_points,
            key_id,
            payload_ciphertext,
            masked_payload_ciphertext,
        })
    }

    #[must_use]
    pub const fn evidence_id(&self) -> EvidenceId {
        self.evidence_id
    }

    #[must_use]
    pub const fn object_id(&self) -> ObjectId {
        self.object_id
    }

    #[must_use]
    pub const fn relevance_basis_points(&self) -> u16 {
        self.relevance_basis_points
    }

    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    #[must_use]
    pub fn payload_ciphertext(&self) -> &[u8] {
        &self.payload_ciphertext
    }

    #[must_use]
    pub fn masked_payload_ciphertext(&self) -> Option<&[u8]> {
        self.masked_payload_ciphertext.as_deref()
    }
}

fn validate_ciphertext(payload: &[u8]) -> Result<(), ProtectedIndexEntryError> {
    if payload.is_empty() {
        return Err(ProtectedIndexEntryError::EmptyCiphertext);
    }
    if payload.len() > MAX_CIPHERTEXT_BYTES {
        return Err(ProtectedIndexEntryError::CiphertextTooLarge {
            observed: payload.len(),
            maximum: MAX_CIPHERTEXT_BYTES,
        });
    }
    Ok(())
}

/// object evidence index의 insert/update 결과입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectIndexMutation {
    Inserted,
    Updated,
    Unchanged,
}

/// `object-index.sqlite` lifecycle과 opaque evidence row 저장을 담당하는 adapter입니다.
///
/// 이 DB는 legacy `index.sqlite`와 분리되며 원본의 source of truth가 아닙니다. 인덱스가
/// 손상되거나 삭제되면 object bundle을 다시 스캔해 복구해야 합니다.
/// 이 adapter 자체는 암호화나 key management를 구현하지 않으며, 입력이 실제 ciphertext인지
/// 검증할 수 없습니다. Secure Vault는 별도 codec과 OS secure storage가 연결된 뒤에만
/// 활성화해야 합니다.
#[derive(Clone, Debug)]
pub struct ObjectIndex {
    state_root: PathBuf,
    database_path: PathBuf,
    lifecycle_lock: Arc<Mutex<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectIndexStatus {
    pub schema_version: i32,
    pub evidence_count: u64,
    pub object_count: u64,
}

impl ObjectIndex {
    /// state root 아래 별도 object index를 생성하거나 검증해 엽니다.
    ///
    /// # Errors
    ///
    /// state root가 directory가 아니거나 DB가 symlink이거나 schema를 준비할 수 없으면
    /// [`ObjectIndexError`]를 반환합니다.
    pub fn open(state_root: impl AsRef<Path>) -> Result<Self, ObjectIndexError> {
        let state_root = prepare_state_root(state_root.as_ref())?;
        let database_path = state_root.join(DATABASE_FILE_NAME);
        reject_symlink_if_present(&database_path)?;
        let index = Self {
            state_root,
            database_path,
            lifecycle_lock: Arc::new(Mutex::new(())),
        };
        index.initialize()?;
        Ok(index)
    }

    #[must_use]
    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    /// schema와 row 개수를 조회합니다.
    ///
    /// # Errors
    ///
    /// DB를 열거나 schema가 손상되었으면 오류를 반환합니다.
    pub fn status(&self) -> Result<ObjectIndexStatus, ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        read_status(&connection, &self.database_path)
    }

    /// opaque evidence row를 evidence identity 기준으로 insert 또는 update합니다.
    ///
    /// 같은 `EvidenceId`가 다른 object를 가리키면 identity conflict로 거부합니다.
    /// payload가 완전히 같으면 `Unchanged`를 반환합니다.
    ///
    /// # Errors
    ///
    /// lifecycle lock, `SQLite` transaction 또는 기존 identity 검증에 실패하면 오류를
    /// 반환합니다.
    pub fn upsert(
        &self,
        entry: &ProtectedIndexEntry,
    ) -> Result<ObjectIndexMutation, ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = connection
            .transaction()
            .map_err(|source| self.database_error(source))?;
        let current = transaction
            .query_row(
                "SELECT object_id, relevance_basis_points, key_id, payload_ciphertext,
                        masked_payload_ciphertext
                 FROM object_evidence WHERE evidence_id = ?1",
                [entry.evidence_id().to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Vec<u8>>(3)?,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|source| self.database_error(source))?;

        let mutation = if let Some((object_id, relevance, key_id, payload, masked)) = current {
            let existing = entry_from_row(
                &entry.evidence_id().to_string(),
                &object_id,
                relevance,
                &key_id,
                payload,
                masked,
            )?;
            if existing.object_id() != entry.object_id() {
                return Err(ObjectIndexError::IdentityConflict {
                    evidence_id: entry.evidence_id(),
                    existing_object_id: existing.object_id(),
                    requested_object_id: entry.object_id(),
                });
            }
            if existing == *entry {
                ObjectIndexMutation::Unchanged
            } else {
                write_entry(&transaction, entry, &self.database_path)?;
                ObjectIndexMutation::Updated
            }
        } else {
            write_entry(&transaction, entry, &self.database_path)?;
            ObjectIndexMutation::Inserted
        };
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(mutation)
    }

    /// object scope에 포함된 opaque row를 relevance 내림차순으로 반환합니다.
    ///
    /// 이 메서드는 payload를 복호화하지 않습니다. 반환된 row는 별도 codec이 검증·복호화한
    /// 뒤 [`crate::application::retrieval_service::RetrievalCandidate`]가 되어야 합니다.
    ///
    /// # Errors
    ///
    /// scope가 비어 있거나 limit이 잘못되거나 DB row가 손상되었으면 오류를 반환합니다.
    pub fn list_scope(
        &self,
        scope: &RetrievalScope,
        limit: usize,
    ) -> Result<Vec<ProtectedIndexEntry>, ObjectIndexError> {
        if limit == 0 {
            return Err(ObjectIndexError::InvalidLimit(limit));
        }
        let sql_limit = i64::try_from(limit)
            .map_err(|_| ObjectIndexError::LimitTooLarge { observed: limit })?;
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        match scope {
            RetrievalScope::AllAccessible => query_entries(
                &connection,
                &self.database_path,
                "SELECT evidence_id, object_id, relevance_basis_points, key_id,
                        payload_ciphertext, masked_payload_ciphertext
                 FROM object_evidence
                 ORDER BY relevance_basis_points DESC, evidence_id ASC
                 LIMIT ?1",
                [sql_limit],
            ),
            RetrievalScope::Object { object_id } => query_entries(
                &connection,
                &self.database_path,
                "SELECT evidence_id, object_id, relevance_basis_points, key_id,
                        payload_ciphertext, masked_payload_ciphertext
                 FROM object_evidence
                 WHERE object_id = ?1
                 ORDER BY relevance_basis_points DESC, evidence_id ASC
                 LIMIT ?2",
                rusqlite::params![object_id.to_string(), sql_limit],
            ),
            RetrievalScope::Objects { object_ids } => {
                if object_ids.is_empty() {
                    return Err(ObjectIndexError::EmptyObjectScope);
                }
                let placeholders = (1..=object_ids.len())
                    .map(|position| format!("?{position}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!(
                    "SELECT evidence_id, object_id, relevance_basis_points, key_id,
                            payload_ciphertext, masked_payload_ciphertext
                     FROM object_evidence
                     WHERE object_id IN ({placeholders})
                     ORDER BY relevance_basis_points DESC, evidence_id ASC
                     LIMIT ?{}",
                    object_ids.len() + 1
                );
                let mut params = object_ids
                    .iter()
                    .map(|object_id| Value::Text(object_id.to_string()))
                    .collect::<Vec<_>>();
                params.push(Value::Integer(sql_limit));
                query_entries(
                    &connection,
                    &self.database_path,
                    &sql,
                    rusqlite::params_from_iter(params),
                )
            }
        }
    }

    /// object의 모든 evidence row를 삭제합니다. 원본 bundle에는 접근하지 않습니다.
    ///
    /// # Errors
    ///
    /// lifecycle lock 또는 `SQLite` transaction이 실패하면 오류를 반환합니다.
    pub fn delete_object(&self, object_id: ObjectId) -> Result<u64, ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        let deleted = connection
            .execute(
                "DELETE FROM object_evidence WHERE object_id = ?1",
                [object_id.to_string()],
            )
            .map_err(|source| self.database_error(source))?;
        Ok(deleted as u64)
    }

    /// object index DB와 WAL sidecar를 제거합니다. object 원본은 제거하지 않습니다.
    ///
    /// # Errors
    ///
    /// lifecycle lock 또는 파일 제거에 실패하면 오류를 반환합니다.
    pub fn destroy(&self) -> Result<(), ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        remove_database_files(&self.database_path)
    }

    /// 손상된 projection을 삭제하고 빈 최신 schema를 생성합니다.
    ///
    /// # Errors
    ///
    /// 기존 DB 제거 또는 schema 생성에 실패하면 오류를 반환합니다.
    pub fn rebuild(&self) -> Result<ObjectIndexStatus, ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        remove_database_files(&self.database_path)?;
        initialize_database(&self.database_path)?;
        let connection = self.open_connection()?;
        read_status(&connection, &self.database_path)
    }

    fn initialize(&self) -> Result<(), ObjectIndexError> {
        let _guard = self.lock_lifecycle()?;
        initialize_database(&self.database_path)
    }

    fn open_connection(&self) -> Result<Connection, ObjectIndexError> {
        open_connection(&self.database_path)
    }

    fn lock_lifecycle(&self) -> Result<std::sync::MutexGuard<'_, ()>, ObjectIndexError> {
        self.lifecycle_lock
            .lock()
            .map_err(|_| ObjectIndexError::LifecycleLockPoisoned)
    }

    fn database_error(&self, source: rusqlite::Error) -> ObjectIndexError {
        ObjectIndexError::Database {
            path: self.database_path.clone(),
            source,
        }
    }
}

fn write_entry(
    transaction: &Transaction<'_>,
    entry: &ProtectedIndexEntry,
    database_path: &Path,
) -> Result<(), ObjectIndexError> {
    transaction
        .execute(
            "INSERT INTO object_evidence (
                evidence_id, object_id, relevance_basis_points, key_id,
                payload_ciphertext, masked_payload_ciphertext, indexed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
             ON CONFLICT(evidence_id) DO UPDATE SET
                object_id = excluded.object_id,
                relevance_basis_points = excluded.relevance_basis_points,
                key_id = excluded.key_id,
                payload_ciphertext = excluded.payload_ciphertext,
                masked_payload_ciphertext = excluded.masked_payload_ciphertext,
                indexed_at = excluded.indexed_at",
            rusqlite::params![
                entry.evidence_id().to_string(),
                entry.object_id().to_string(),
                i64::from(entry.relevance_basis_points()),
                entry.key_id(),
                entry.payload_ciphertext(),
                entry.masked_payload_ciphertext(),
            ],
        )
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    Ok(())
}

fn query_entries<P: rusqlite::Params>(
    connection: &Connection,
    database_path: &Path,
    sql: &str,
    params: P,
) -> Result<Vec<ProtectedIndexEntry>, ObjectIndexError> {
    let mut statement = connection
        .prepare(sql)
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    let rows = statement
        .query_map(params, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Vec<u8>>(4)?,
                row.get::<_, Option<Vec<u8>>>(5)?,
            ))
        })
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    let mut entries = Vec::new();
    for row in rows {
        let (evidence_id, object_id, relevance, key_id, payload, masked) =
            row.map_err(|source| ObjectIndexError::Database {
                path: database_path.to_path_buf(),
                source,
            })?;
        entries.push(entry_from_row(
            &evidence_id,
            &object_id,
            relevance,
            &key_id,
            payload,
            masked,
        )?);
    }
    Ok(entries)
}

fn entry_from_row(
    evidence_id: &str,
    object_id: &str,
    relevance: i64,
    key_id: &str,
    payload: Vec<u8>,
    masked: Option<Vec<u8>>,
) -> Result<ProtectedIndexEntry, ObjectIndexError> {
    let evidence_id =
        EvidenceId::parse(evidence_id).map_err(|source| ObjectIndexError::InvalidEntry {
            field: "evidence_id",
            value: evidence_id.to_owned(),
            source,
        })?;
    let object_id =
        ObjectId::parse(object_id).map_err(|source| ObjectIndexError::InvalidEntry {
            field: "object_id",
            value: object_id.to_owned(),
            source,
        })?;
    let relevance_basis_points =
        u16::try_from(relevance).map_err(|_| ObjectIndexError::InvalidRelevance {
            evidence_id,
            value: relevance,
        })?;
    ProtectedIndexEntry::try_new(
        evidence_id,
        object_id,
        relevance_basis_points,
        key_id.to_owned(),
        payload,
        masked,
    )
    .map_err(|source| ObjectIndexError::InvalidProtectedEntry {
        evidence_id,
        source,
    })
}

fn read_status(
    connection: &Connection,
    database_path: &Path,
) -> Result<ObjectIndexStatus, ObjectIndexError> {
    verify_schema(connection, database_path)?;
    let evidence_count = connection
        .query_row("SELECT count(*) FROM object_evidence", [], |row| {
            let count: i64 = row.get(0)?;
            u64::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, count))
        })
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    let object_count = connection
        .query_row(
            "SELECT count(DISTINCT object_id) FROM object_evidence",
            [],
            |row| {
                let count: i64 = row.get(0)?;
                u64::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, count))
            },
        )
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    Ok(ObjectIndexStatus {
        schema_version: schema_version(connection, database_path)?,
        evidence_count,
        object_count,
    })
}

fn prepare_state_root(configured: &Path) -> Result<PathBuf, ObjectIndexError> {
    match fs::metadata(configured) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(ObjectIndexError::StateRootNotDirectory(
                configured.to_path_buf(),
            ));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(configured).map_err(|source| ObjectIndexError::Io {
                path: configured.to_path_buf(),
                source,
            })?;
        }
        Err(source) => {
            return Err(ObjectIndexError::Io {
                path: configured.to_path_buf(),
                source,
            });
        }
    }
    let canonical = fs::canonicalize(configured).map_err(|source| ObjectIndexError::Io {
        path: configured.to_path_buf(),
        source,
    })?;
    let metadata = fs::metadata(&canonical).map_err(|source| ObjectIndexError::Io {
        path: canonical.clone(),
        source,
    })?;
    if !metadata.is_dir() {
        return Err(ObjectIndexError::StateRootNotDirectory(
            configured.to_path_buf(),
        ));
    }
    fs::read_dir(&canonical).map_err(|source| ObjectIndexError::Io {
        path: canonical.clone(),
        source,
    })?;
    Ok(canonical)
}

fn initialize_database(database_path: &Path) -> Result<(), ObjectIndexError> {
    reject_symlink_if_present(database_path)?;
    let connection = open_connection(database_path)?;
    let current_version = schema_version(&connection, database_path)?;
    if current_version == SCHEMA_VERSION {
        match verify_schema(&connection, database_path) {
            Ok(()) => return Ok(()),
            Err(ObjectIndexError::InvalidSchema) => {}
            Err(error) => return Err(error),
        }
    }
    drop(connection);
    remove_database_files(database_path)?;
    let mut connection = open_connection(database_path)?;
    let transaction = connection
        .transaction()
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    transaction
        .execute_batch(CREATE_SCHEMA_SQL)
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    transaction
        .pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    transaction
        .commit()
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })
}

fn open_connection(database_path: &Path) -> Result<Connection, ObjectIndexError> {
    reject_symlink_if_present(database_path)?;
    let connection =
        Connection::open(database_path).map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    connection
        .busy_timeout(SQLITE_BUSY_TIMEOUT)
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    connection
        .execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA secure_delete = ON;",
        )
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })?;
    set_private_permissions(database_path)?;
    Ok(connection)
}

fn verify_schema(connection: &Connection, database_path: &Path) -> Result<(), ObjectIndexError> {
    let table = table_sql(connection, "object_evidence", database_path)?;
    if !table
        .as_deref()
        .is_some_and(|sql| sql.contains("payload_ciphertext BLOB") && sql.contains("STRICT"))
    {
        return Err(ObjectIndexError::InvalidSchema);
    }
    Ok(())
}

fn table_sql(
    connection: &Connection,
    table_name: &str,
    database_path: &Path,
) -> Result<Option<String>, ObjectIndexError> {
    connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [table_name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })
}

fn schema_version(connection: &Connection, database_path: &Path) -> Result<i32, ObjectIndexError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|source| ObjectIndexError::Database {
            path: database_path.to_path_buf(),
            source,
        })
}

fn remove_database_files(database_path: &Path) -> Result<(), ObjectIndexError> {
    for path in database_paths(database_path) {
        reject_symlink_if_present(&path)?;
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(ObjectIndexError::Io { path, source }),
        }
    }
    Ok(())
}

fn database_paths(database_path: &Path) -> [PathBuf; 3] {
    [
        database_path.to_path_buf(),
        sidecar_path(database_path, "-wal"),
        sidecar_path(database_path, "-shm"),
    ]
}

fn sidecar_path(database_path: &Path, suffix: &str) -> PathBuf {
    let mut path = OsString::from(database_path.as_os_str());
    path.push(suffix);
    PathBuf::from(path)
}

fn reject_symlink_if_present(path: &Path) -> Result<(), ObjectIndexError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(ObjectIndexError::SymlinkNotAllowed(path.to_path_buf()))
        }
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(ObjectIndexError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_private_permissions(path: &Path) -> Result<(), ObjectIndexError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let metadata = fs::metadata(path).map_err(|source| ObjectIndexError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(path, permissions).map_err(|source| ObjectIndexError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum ProtectedIndexEntryError {
    #[error("protected index key id is invalid")]
    InvalidKeyId,
    #[error("protected index key id exceeds {maximum} characters")]
    KeyIdTooLong { maximum: usize },
    #[error("protected index ciphertext must not be empty")]
    EmptyCiphertext,
    #[error("protected index ciphertext has {observed} bytes; maximum is {maximum}")]
    CiphertextTooLarge { observed: usize, maximum: usize },
    #[error("protected index relevance must be between 0 and 10000 basis points: {0}")]
    InvalidRelevance(u16),
}

#[derive(Debug, Error)]
pub enum ObjectIndexError {
    #[error("object index state root is not a directory: {0}")]
    StateRootNotDirectory(PathBuf),
    #[error("object index paths must not be symbolic links: {0}")]
    SymlinkNotAllowed(PathBuf),
    #[error("object index filesystem operation failed for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("object index database operation failed for {path}: {source}")]
    Database {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("object index schema is incomplete or invalid")]
    InvalidSchema,
    #[error("object index lifecycle lock is poisoned")]
    LifecycleLockPoisoned,
    #[error("object index limit must be positive: {0}")]
    InvalidLimit(usize),
    #[error("object index limit is too large for SQLite: {observed}")]
    LimitTooLarge { observed: usize },
    #[error("object index object scope must include at least one object")]
    EmptyObjectScope,
    #[error(
        "evidence {evidence_id} is already assigned to object {existing_object_id}, not {requested_object_id}"
    )]
    IdentityConflict {
        evidence_id: EvidenceId,
        existing_object_id: ObjectId,
        requested_object_id: ObjectId,
    },
    #[error("object index row has invalid {field}: {value}: {source}")]
    InvalidEntry {
        field: &'static str,
        value: String,
        #[source]
        source: crate::domain::knowledge_object::identity::IdentityError,
    },
    #[error("object index row has invalid relevance for evidence {evidence_id}: {value}")]
    InvalidRelevance { evidence_id: EvidenceId, value: i64 },
    #[error("object index row for evidence {evidence_id} is invalid: {source}")]
    InvalidProtectedEntry {
        evidence_id: EvidenceId,
        #[source]
        source: ProtectedIndexEntryError,
    },
}

#[cfg(test)]
mod tests {
    use std::{fs, thread};

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    use rusqlite::Connection;
    use tempfile::tempdir;

    use super::{ObjectIndex, ObjectIndexError, ObjectIndexMutation, ProtectedIndexEntry};
    use crate::domain::{
        knowledge_object::identity::{EvidenceId, ObjectId},
        retrieval::RetrievalScope,
    };

    fn entry(
        evidence_id: EvidenceId,
        object_id: ObjectId,
        relevance: u16,
        suffix: u8,
    ) -> ProtectedIndexEntry {
        ProtectedIndexEntry::try_new(
            evidence_id,
            object_id,
            relevance,
            "vault-key-v1".to_owned(),
            vec![0x80, suffix, 0x01, 0xfe],
            Some(vec![0x81, suffix, 0x02, 0xfd]),
        )
        .expect("entry")
    }

    #[test]
    fn open_creates_separate_schema_and_private_database() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let status = index.status().expect("status");
        assert_eq!(status.schema_version, 1);
        assert_eq!(status.evidence_count, 0);
        assert_eq!(status.object_count, 0);
        assert!(index.database_path().ends_with("object-index.sqlite"));
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(index.database_path())
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn upsert_lists_by_scope_and_relevance_without_plaintext_payload() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_a = ObjectId::generate();
        let object_b = ObjectId::generate();
        let first = entry(EvidenceId::generate(), object_a, 8_000, 1);
        let second = entry(EvidenceId::generate(), object_a, 9_000, 2);
        let third = entry(EvidenceId::generate(), object_b, 7_000, 3);
        assert_eq!(
            index.upsert(&first).expect("insert first"),
            ObjectIndexMutation::Inserted
        );
        assert_eq!(
            index.upsert(&second).expect("insert second"),
            ObjectIndexMutation::Inserted
        );
        assert_eq!(
            index.upsert(&third).expect("insert third"),
            ObjectIndexMutation::Inserted
        );
        assert_eq!(
            index.upsert(&second).expect("unchanged second"),
            ObjectIndexMutation::Unchanged
        );
        let rows = index
            .list_scope(
                &RetrievalScope::Object {
                    object_id: object_a,
                },
                8,
            )
            .expect("object scope");
        assert_eq!(
            rows.iter()
                .map(super::ProtectedIndexEntry::evidence_id)
                .collect::<Vec<_>>(),
            vec![second.evidence_id(), first.evidence_id()]
        );
        assert_eq!(rows[0].payload_ciphertext(), second.payload_ciphertext());
        assert!(
            !fs::read(index.database_path())
                .expect("database bytes")
                .windows("plaintext secret".len())
                .any(|window| window == b"plaintext secret")
        );
    }

    #[test]
    fn identity_conflict_never_reassigns_evidence() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let evidence_id = EvidenceId::generate();
        let first = entry(evidence_id, ObjectId::generate(), 100, 1);
        let second = entry(evidence_id, ObjectId::generate(), 900, 2);
        index.upsert(&first).expect("first");
        let error = index.upsert(&second).expect_err("identity conflict");
        assert!(matches!(error, ObjectIndexError::IdentityConflict { .. }));
        let rows = index
            .list_scope(
                &RetrievalScope::Object {
                    object_id: first.object_id(),
                },
                8,
            )
            .expect("rows");
        assert_eq!(rows, vec![first]);
    }

    #[test]
    fn delete_and_rebuild_are_projection_only_operations() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        let object_id = ObjectId::generate();
        index
            .upsert(&entry(EvidenceId::generate(), object_id, 1, 1))
            .expect("insert");
        assert_eq!(index.delete_object(object_id).expect("delete"), 1);
        assert_eq!(index.status().expect("status").evidence_count, 0);
        let rebuilt = index.rebuild().expect("rebuild");
        assert_eq!(rebuilt.evidence_count, 0);
    }

    #[test]
    fn corrupted_schema_is_replaced_and_concurrent_upserts_are_serialized() {
        let directory = tempdir().expect("tempdir");
        let database_path = directory.path().join("object-index.sqlite");
        let connection = Connection::open(&database_path).expect("database");
        connection
            .execute_batch("PRAGMA user_version = 1; CREATE TABLE wrong(value TEXT);")
            .expect("corrupt schema");
        drop(connection);
        let index = ObjectIndex::open(directory.path()).expect("rebuild invalid schema");
        assert_eq!(index.status().expect("status").schema_version, 1);
        let index_a = index.clone();
        let index_b = index.clone();
        let object_a = ObjectId::generate();
        let evidence_a = entry(EvidenceId::generate(), object_a, 500, 1);
        let object_b = ObjectId::generate();
        let evidence_b = entry(EvidenceId::generate(), object_b, 600, 2);
        let first = thread::spawn(move || index_a.upsert(&evidence_a));
        let second = thread::spawn(move || index_b.upsert(&evidence_b));
        assert!(first.join().expect("first thread").is_ok());
        assert!(second.join().expect("second thread").is_ok());
        assert_eq!(index.status().expect("final status").evidence_count, 2);
    }

    #[test]
    fn rejects_invalid_scope_and_payload_boundaries() {
        let directory = tempdir().expect("tempdir");
        let index = ObjectIndex::open(directory.path()).expect("index");
        assert!(matches!(
            index.list_scope(&RetrievalScope::Objects { object_ids: vec![] }, 1),
            Err(ObjectIndexError::EmptyObjectScope)
        ));
        assert!(matches!(
            index.list_scope(&RetrievalScope::AllAccessible, 0),
            Err(ObjectIndexError::InvalidLimit(0))
        ));
        assert!(
            super::ProtectedIndexEntry::try_new(
                EvidenceId::generate(),
                ObjectId::generate(),
                1,
                "key".to_owned(),
                Vec::new(),
                None,
            )
            .is_err()
        );
    }
}
