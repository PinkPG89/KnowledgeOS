mod client;
mod client_db;
mod client_disk;
mod schema;
mod server;
mod server_apply;
mod server_db;
mod server_devices;

pub use client::{ConflictResolution, JournalRecoveryReport};

use std::{
    collections::HashMap,
    fmt, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;

use crate::domain::{
    knowledge_object::identity::BlobId,
    path::{CanonicalPath, PathError},
    sync::{
        DeviceId, EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent,
        SyncConflictDetails, SyncDomainError, SyncEntityRecord, SyncOperationPayload, SyncVaultId,
    },
};

use super::blob_store::{BlobStore, BlobStoreError};

const MAX_SYNC_BLOB_BYTES: u64 = 25 * 1024 * 1024;
const DEVICE_TOKEN_DOMAIN: &[u8] = b"knowledgeos.sync.device-token.v1\0";

#[derive(Debug, Error)]
pub enum SyncStoreError {
    #[error("sync domain validation failed: {0}")]
    Domain(#[from] SyncDomainError),

    #[error("device authentication failed or revoked")]
    UnauthorizedDevice,

    #[error("access denied outside account scope")]
    Forbidden,

    #[error("sync entity not found: {0}")]
    EntityNotFound(EntityId),

    #[error("sync blob not found: {0}")]
    BlobNotFound(BlobId),

    #[error("idempotency key already used with different operation payload")]
    IdempotencyConflict,

    #[error("sync conflict: {}", .0.reason)]
    Conflict(Box<SyncConflictDetails>),

    #[error("sync cursor expired or server restored; resnapshot required")]
    ResnapshotRequired {
        expected_generation: LogGenerationId,
        current_generation: LogGenerationId,
    },

    #[error("payload exceeds maximum size limit")]
    PayloadTooLarge,

    #[error("blob store error: {0}")]
    BlobStore(#[from] BlobStoreError),

    #[error("sync database error: {0}")]
    Database(String),

    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),

    #[error("sync store integrity error: {0}")]
    Integrity(String),

    #[error("sync store lock poisoned")]
    LockPoisoned,
}

impl From<PathError> for SyncStoreError {
    fn from(value: PathError) -> Self {
        Self::Domain(SyncDomainError::InvalidPath(value))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncVaultMeta {
    pub sync_vault_id: SyncVaultId,
    pub log_generation: LogGenerationId,
}

#[derive(Clone, Debug)]
pub struct RegisteredDevice {
    pub sync_vault_id: SyncVaultId,
    pub log_generation: LogGenerationId,
    pub device_id: DeviceId,
    pub account_id: String,
    pub device_name: String,
    pub device_token: Zeroizing<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedDevice {
    pub device_id: DeviceId,
    pub account_id: String,
    pub device_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotPage {
    pub sync_vault_id: SyncVaultId,
    pub log_generation: LogGenerationId,
    pub snapshot_cursor: u64,
    pub entities: Vec<SyncEntityRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_after_entity_id: Option<EntityId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChangesPage {
    pub sync_vault_id: SyncVaultId,
    pub log_generation: LogGenerationId,
    pub next_cursor: u64,
    pub has_more: bool,
    pub events: Vec<SyncChangeEvent>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LocalSyncCursor {
    pub sync_vault_id: SyncVaultId,
    pub log_generation: LogGenerationId,
    pub last_seq: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LocalOutboxEntry {
    pub operation_id: OperationId,
    pub entity_id: EntityId,
    pub payload: SyncOperationPayload,
    pub base_content: Option<String>,
    pub submitted_content: Option<String>,
    pub submitted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LocalConflictRecord {
    pub conflict_id: String,
    pub entity_id: EntityId,
    pub path: String,
    pub reason: String,
    pub base_revision: Option<u64>,
    pub base_content: Option<String>,
    pub local_content: Option<String>,
    pub server_revision: Option<u64>,
    pub server_hash: Option<String>,
    pub server_content: Option<String>,
    pub created_at: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CachedVaultFileStat {
    pub kind: EntityKind,
    pub size_bytes: u64,
    pub modified: SystemTime,
    pub content_hash: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPruneReport {
    pub deleted_changes: usize,
    pub deleted_receipts: usize,
    pub deleted_journal_entries: usize,
}

/// 중앙 서버와 로컬 데스크톱 양쪽의 Local-first 동기화 영속 상태를 관리하는 `SQLite` 저장소입니다.
#[derive(Clone)]
pub struct SyncStore {
    database_path: PathBuf,
    connection: Arc<Mutex<Connection>>,
    blobs: BlobStore,
    stat_cache: Arc<Mutex<HashMap<String, CachedVaultFileStat>>>,
}

impl fmt::Debug for SyncStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyncStore")
            .field("database_path", &self.database_path)
            .field("blobs", &self.blobs.root())
            .finish_non_exhaustive()
    }
}

impl SyncStore {
    /// `state_root` 아래 `sync-state.sqlite`와 immutable `BlobStore`를 안전하게 초기화합니다.
    ///
    /// # Errors
    ///
    /// 경로가 심볼릭링크이거나 DB/BlobStore 초기화에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn open(state_root: &Path, blobs_root: &Path) -> Result<Self, SyncStoreError> {
        fs::create_dir_all(state_root)?;
        let abs_state = fs::canonicalize(state_root)?;
        let database_path = abs_state.join(schema::SYNC_DB_FILE);
        reject_symlink_file(&database_path)?;

        let connection = Connection::open(&database_path)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        restrict_file_permissions(&database_path)?;
        connection
            .execute_batch(schema::INIT_SCHEMA_SQL)
            .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        ensure_local_journal_path_column(&connection)?;

        ensure_vault_meta(&connection)?;

        let blobs = BlobStore::open(blobs_root, MAX_SYNC_BLOB_BYTES)?;
        Ok(Self {
            database_path,
            connection: Arc::new(Mutex::new(connection)),
            blobs,
            stat_cache: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// 특정 경로의 파일 stat 캐시를 무효화해 다음 reconciliation에서 원본 바이트를 재검증합니다.
    pub fn invalidate_stat_cache_path(&self, path: &str) {
        if let Ok(mut cache) = self.stat_cache.lock() {
            cache.remove(path);
        }
    }

    /// 전체 파일 stat 캐시를 비웁니다.
    pub fn invalidate_stat_cache(&self) {
        if let Ok(mut cache) = self.stat_cache.lock() {
            cache.clear();
        }
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    #[must_use]
    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// 현재 논리 동기화 Vault ID와 변경 로그 세대를 조회합니다.
    ///
    /// # Errors
    ///
    /// 메타 레코드 조회 또는 파싱에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn meta(&self) -> Result<SyncVaultMeta, SyncStoreError> {
        let conn = self.lock_conn()?;
        load_meta_tx(&conn)
    }

    /// Readiness 프로브용 `SQLite` 동기화 저장소 접근 가능 여부를 확인합니다.
    ///
    /// # Errors
    ///
    /// DB 조회에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn health_check(&self) -> Result<(), SyncStoreError> {
        self.meta().map(|_| ())
    }

    /// 서버 백업 복원 등 변경 로그 세대가 바뀐 상황을 명시적으로 표시해 기존 기기가 재스냅샷을 받도록 유도합니다.
    ///
    /// # Errors
    ///
    /// DB 갱신에 실패하면 [`SyncStoreError`]를 반환합니다.
    pub fn rotate_log_generation(&self) -> Result<LogGenerationId, SyncStoreError> {
        let next = LogGenerationId::generate();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE sync_meta SET log_generation = ?1 WHERE id = 1",
            params![next.to_string()],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
        Ok(next)
    }

    pub(super) fn lock_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, SyncStoreError> {
        self.connection
            .lock()
            .map_err(|_| SyncStoreError::LockPoisoned)
    }
}

pub(super) fn load_meta_tx(conn: &Connection) -> Result<SyncVaultMeta, SyncStoreError> {
    let (raw_vault, raw_gen): (String, String) = conn
        .query_row(
            "SELECT sync_vault_id, log_generation FROM sync_meta WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    Ok(SyncVaultMeta {
        sync_vault_id: SyncVaultId::parse(&raw_vault)?,
        log_generation: LogGenerationId::parse(&raw_gen)?,
    })
}

fn ensure_local_journal_path_column(conn: &Connection) -> Result<(), SyncStoreError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(local_journal)")
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    let mut has_path = false;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    for col in rows {
        if col.map_err(|err| SyncStoreError::Database(err.to_string()))? == "path" {
            has_path = true;
            break;
        }
    }
    if !has_path {
        conn.execute(
            "ALTER TABLE local_journal ADD COLUMN path TEXT NOT NULL DEFAULT ''",
            [],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    }
    Ok(())
}

fn ensure_vault_meta(conn: &Connection) -> Result<(), SyncStoreError> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT sync_vault_id FROM sync_meta WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    if existing.is_none() {
        conn.execute(
            "INSERT INTO sync_meta (id, sync_vault_id, log_generation, created_at)
             VALUES (1, ?1, ?2, ?3)",
            params![
                SyncVaultId::generate().to_string(),
                LogGenerationId::generate().to_string(),
                now_rfc3339(),
            ],
        )
        .map_err(|err| SyncStoreError::Database(err.to_string()))?;
    }
    Ok(())
}

pub(super) fn scope_allows_path(scope: Option<&CanonicalPath>, path: &str) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    let root = scope.as_str();
    if root.is_empty() {
        return true;
    }
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn hash_device_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DEVICE_TOKEN_DOMAIN);
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

pub(super) fn sha256_prefixed(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

pub(super) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

fn reject_symlink_file(path: &Path) -> Result<(), SyncStoreError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(SyncStoreError::Integrity(format!(
                    "sync state database must be a regular file: {}",
                    path.display()
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(SyncStoreError::Io(err)),
    }
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn restrict_file_permissions(path: &Path) -> Result<(), SyncStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
