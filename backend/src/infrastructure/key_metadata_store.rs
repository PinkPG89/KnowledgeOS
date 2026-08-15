use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use thiserror::Error;

use crate::application::{
    key_lifecycle_service::KeyLifecycleRepository,
    key_lifecycle_status::{
        KeyLifecycleStatus, KeyLifecycleStatusRepository, SUPPORTED_KEY_PURPOSES,
    },
    key_operation_audit::{
        KeyOperationAuditEvent, KeyOperationAuditOrigin, KeyOperationAuditPage,
        KeyOperationAuditRepository,
    },
    key_operation_journal::{
        KeyOperationJournal, KeyOperationJournalInvariantError, KeyOperationOutcome,
        KeyOperationRecord, KeyOperationStage,
    },
    key_operation_reconciliation::{
        CommittedOperationRepair, KeyOperationReconciliationRepository, ResumedOperationRepair,
    },
    key_provisioning_approval::KeyProvisioningAction,
};
use crate::domain::{
    key_lifecycle::{ActiveKeyPointer, KeyLifecycleError, KeyMetadata, KeyPurpose, KeyState},
    knowledge_object::{
        identity::{IdentityError, KeyId, VaultId},
        manifest::{ManifestError, Timestamp},
    },
};

const DATABASE_FILE_NAME: &str = "key-metadata.sqlite";
const SCHEMA_VERSION: i32 = 5;
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const RECENT_TERMINAL_OPERATION_LIMIT: usize = 32;
const MAX_AUDIT_PAGE_SIZE: usize = 100;

const CREATE_SCHEMA_SQL: &str = r"
    CREATE TABLE key_metadata (
        key_id TEXT PRIMARY KEY NOT NULL,
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        state TEXT NOT NULL
            CHECK (state IN ('provisioning', 'active', 'retiring', 'retired', 'lost')),
        created_at TEXT NOT NULL,
        state_changed_at TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK (revision > 0),
        UNIQUE (vault_id, purpose, key_id)
    ) STRICT;

    CREATE TABLE active_key_pointer (
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL,
        key_id TEXT NOT NULL,
        generation INTEGER NOT NULL CHECK (generation > 0),
        PRIMARY KEY (vault_id, purpose),
        FOREIGN KEY (vault_id, purpose, key_id)
            REFERENCES key_metadata (vault_id, purpose, key_id)
            ON UPDATE RESTRICT ON DELETE RESTRICT
    ) STRICT;

    CREATE TABLE key_operation_journal (
        target_key_id TEXT PRIMARY KEY NOT NULL,
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
        previous_key_id TEXT,
        stage TEXT NOT NULL CHECK (stage IN (
            'planned', 'secure_created', 'verified', 'metadata_inserted',
            'active_published', 'completed'
        )),
        outcome TEXT CHECK (outcome IN (
            'succeeded', 'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
        )),
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        CHECK (
            (action = 'provision' AND previous_key_id IS NULL) OR
            (action = 'rotate' AND previous_key_id IS NOT NULL)
        ),
        CHECK (
            (stage = 'completed' AND outcome IS NOT NULL AND outcome = 'succeeded') OR
            (stage != 'completed' AND (
                outcome IS NULL OR outcome IN (
                    'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
                )
            ))
        )
    ) STRICT;
";

const CREATE_AUDIT_TABLE_SQL: &str = r"
    CREATE TABLE key_operation_audit_event (
        sequence INTEGER PRIMARY KEY AUTOINCREMENT,
        vault_id TEXT NOT NULL,
        target_key_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
        stage TEXT NOT NULL CHECK (stage IN (
            'planned', 'secure_created', 'verified', 'metadata_inserted',
            'active_published', 'completed'
        )),
        outcome TEXT NOT NULL CHECK (outcome IN (
            'succeeded', 'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
        )),
        origin TEXT NOT NULL CHECK (origin IN ('recorded', 'migration_snapshot')),
        occurred_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX key_operation_audit_vault_sequence
        ON key_operation_audit_event (vault_id, sequence DESC);
    CREATE TRIGGER key_operation_audit_no_update
        BEFORE UPDATE ON key_operation_audit_event
        BEGIN SELECT RAISE(ABORT, 'key operation audit events are immutable'); END;
    CREATE TRIGGER key_operation_audit_no_delete
        BEFORE DELETE ON key_operation_audit_event
        BEGIN SELECT RAISE(ABORT, 'key operation audit events are immutable'); END;
";

const SEED_AUDIT_FROM_TERMINAL_SQL: &str = r"
    INSERT INTO key_operation_audit_event (
        vault_id, target_key_id, purpose, action, stage, outcome, origin, occurred_at
    )
    SELECT vault_id, target_key_id, purpose, action, stage, outcome,
           'migration_snapshot', updated_at
    FROM key_operation_journal
    WHERE outcome IS NOT NULL
    ORDER BY updated_at ASC, target_key_id ASC;
";

const MIGRATE_V1_TO_V4_SQL: &str = r"
    CREATE TABLE key_operation_journal (
        target_key_id TEXT PRIMARY KEY NOT NULL,
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
        previous_key_id TEXT,
        stage TEXT NOT NULL CHECK (stage IN (
            'planned', 'secure_created', 'verified', 'metadata_inserted',
            'active_published', 'completed'
        )),
        outcome TEXT CHECK (outcome IN (
            'succeeded', 'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
        )),
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        CHECK (
            (action = 'provision' AND previous_key_id IS NULL) OR
            (action = 'rotate' AND previous_key_id IS NOT NULL)
        ),
        CHECK (
            (stage = 'completed' AND outcome IS NOT NULL AND outcome = 'succeeded') OR
            (stage != 'completed' AND (
                outcome IS NULL OR outcome IN (
                    'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
                )
            ))
        )
    ) STRICT;
";

const MIGRATE_V2_TO_V4_SQL: &str = r"
    ALTER TABLE key_operation_journal RENAME TO key_operation_journal_v2;
    CREATE TABLE key_operation_journal (
        target_key_id TEXT PRIMARY KEY NOT NULL,
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
        previous_key_id TEXT,
        stage TEXT NOT NULL CHECK (stage IN (
            'planned', 'secure_created', 'verified', 'metadata_inserted',
            'active_published', 'completed'
        )),
        outcome TEXT CHECK (outcome IN (
            'succeeded', 'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
        )),
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        CHECK (
            (action = 'provision' AND previous_key_id IS NULL) OR
            (action = 'rotate' AND previous_key_id IS NOT NULL)
        ),
        CHECK (
            (stage = 'completed' AND outcome IS NOT NULL AND outcome = 'succeeded') OR
            (stage != 'completed' AND (
                outcome IS NULL OR outcome IN (
                    'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
                )
            ))
        )
    ) STRICT;
    INSERT INTO key_operation_journal (
        target_key_id, vault_id, purpose, action, previous_key_id,
        stage, outcome, started_at, updated_at
    )
    SELECT target_key_id, vault_id, purpose, action, previous_key_id,
           stage, CASE WHEN stage = 'completed' THEN 'succeeded' END,
           started_at, updated_at
    FROM key_operation_journal_v2;
    DROP TABLE key_operation_journal_v2;
";

const MIGRATE_V3_TO_V4_SQL: &str = r"
    ALTER TABLE key_operation_journal RENAME TO key_operation_journal_v3;
    CREATE TABLE key_operation_journal (
        target_key_id TEXT PRIMARY KEY NOT NULL,
        vault_id TEXT NOT NULL,
        purpose TEXT NOT NULL
            CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
        action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
        previous_key_id TEXT,
        stage TEXT NOT NULL CHECK (stage IN (
            'planned', 'secure_created', 'verified', 'metadata_inserted',
            'active_published', 'completed'
        )),
        outcome TEXT CHECK (outcome IN (
            'succeeded', 'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
        )),
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        CHECK (
            (action = 'provision' AND previous_key_id IS NULL) OR
            (action = 'rotate' AND previous_key_id IS NOT NULL)
        ),
        CHECK (
            (stage = 'completed' AND outcome IS NOT NULL AND outcome = 'succeeded') OR
            (stage != 'completed' AND (
                outcome IS NULL OR outcome IN (
                    'abandoned_present', 'abandoned_missing', 'abandoned_cleaned'
                )
            ))
        )
    ) STRICT;
    INSERT INTO key_operation_journal (
        target_key_id, vault_id, purpose, action, previous_key_id,
        stage, outcome, started_at, updated_at
    )
    SELECT target_key_id, vault_id, purpose, action, previous_key_id,
           stage, outcome, started_at, updated_at
    FROM key_operation_journal_v3;
    DROP TABLE key_operation_journal_v3;
";

/// key material을 포함하지 않는 lifecycle metadata의 저장 상태입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyMetadataStoreStatus {
    pub schema_version: i32,
    pub key_count: u64,
    pub active_pointer_count: u64,
    pub incomplete_operation_count: u64,
}

/// durable key metadata와 `(Vault, purpose)`별 active pointer를 관리합니다.
///
/// 이 DB는 재생성 가능한 검색 index가 아니므로 schema 손상이나 version 불일치 시 자동으로
/// 삭제하지 않습니다. key bytes, wrapped key 또는 recovery secret은 이 adapter의 입력과
/// schema에 존재하지 않습니다.
#[derive(Clone, Debug)]
pub struct KeyMetadataStore {
    database_path: PathBuf,
    lifecycle_lock: Arc<Mutex<()>>,
}

impl KeyMetadataStore {
    /// state root 아래 durable metadata DB를 새로 만들거나 기존 schema를 검증합니다.
    ///
    /// # Errors
    ///
    /// 경로가 안전하지 않거나 기존 DB의 version/schema가 다르면 fail-closed합니다.
    pub fn open(state_root: impl AsRef<Path>) -> Result<Self, KeyMetadataStoreError> {
        let state_root = prepare_state_root(state_root.as_ref())?;
        let database_path = state_root.join(DATABASE_FILE_NAME);
        reject_symlink_if_present(&database_path)?;
        let existed = database_path.exists();
        let store = Self {
            database_path,
            lifecycle_lock: Arc::new(Mutex::new(())),
        };
        store.initialize(existed)?;
        Ok(store)
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.database_path
    }

    /// schema와 non-secret row 개수를 조회합니다.
    ///
    /// # Errors
    ///
    /// DB를 열 수 없거나 schema가 손상되었으면 오류를 반환합니다.
    pub fn status(&self) -> Result<KeyMetadataStoreStatus, KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        verify_schema(&connection, &self.database_path)?;
        let key_count = count_rows(&connection, "key_metadata", &self.database_path)?;
        let active_pointer_count =
            count_rows(&connection, "active_key_pointer", &self.database_path)?;
        let incomplete_operation_count = connection
            .query_row(
                "SELECT count(*) FROM key_operation_journal WHERE outcome IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(|source| self.database_error(source))?;
        Ok(KeyMetadataStoreStatus {
            schema_version: schema_version(&connection, &self.database_path)?,
            key_count,
            active_pointer_count,
            incomplete_operation_count,
        })
    }

    /// 새 provisioning metadata를 create-only로 저장합니다.
    ///
    /// # Errors
    ///
    /// 같은 key ID가 이미 있거나 최초 `Provisioning` 상태가 아니면 거부합니다.
    pub fn insert_provisioning(&self, metadata: &KeyMetadata) -> Result<(), KeyMetadataStoreError> {
        if metadata.state() != KeyState::Provisioning {
            return Err(KeyMetadataStoreError::ProvisioningStateRequired);
        }
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        if load_metadata(&transaction, metadata.key_id(), &self.database_path)?.is_some() {
            return Err(KeyMetadataStoreError::KeyAlreadyExists(metadata.key_id()));
        }
        insert_metadata(&transaction, metadata, &self.database_path)?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))
    }

    /// key ID로 검증된 metadata를 조회합니다.
    ///
    /// # Errors
    ///
    /// DB row의 identity, timestamp 또는 lifecycle 불변식이 손상되었으면 거부합니다.
    pub fn get(&self, key_id: KeyId) -> Result<Option<KeyMetadata>, KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        load_metadata(&connection, key_id, &self.database_path)
    }

    /// active publish 이외의 lifecycle 상태를 metadata revision CAS로 변경합니다.
    ///
    /// `Active` 전환은 metadata와 pointer가 원자적으로 publish되어야 하므로
    /// [`Self::activate_and_compare_swap_pointer`]만 허용합니다.
    ///
    /// # Errors
    ///
    /// key가 없거나 revision이 다르거나 domain lifecycle 전이가 유효하지 않으면 거부합니다.
    pub fn compare_and_swap_state(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_revision: u64,
        next_state: KeyState,
        changed_at: Timestamp,
    ) -> Result<KeyMetadata, KeyMetadataStoreError> {
        if next_state == KeyState::Active {
            return Err(KeyMetadataStoreError::ActivationRequiresPointerCas);
        }
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let current = required_metadata(&transaction, key_id, &self.database_path)?;
        ensure_vault(&current, vault_id)?;
        ensure_revision(&current, expected_revision)?;
        if current.state() == KeyState::Active
            && load_pointer(
                &transaction,
                vault_id,
                current.purpose(),
                &self.database_path,
            )?
            .is_some_and(|pointer| pointer.key_id() == key_id)
        {
            return Err(KeyMetadataStoreError::ActivePointerStillReferencesKey(
                key_id,
            ));
        }
        let updated = current
            .transitioned(next_state, changed_at)
            .map_err(KeyMetadataStoreError::InvalidLifecycle)?;
        update_metadata(
            &transaction,
            &updated,
            expected_revision,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(updated)
    }

    /// provisioning key를 `Active`로 바꾸고 active pointer를 한 transaction에서 CAS합니다.
    ///
    /// `expected_generation=None`은 최초 publish만, `Some(n)`은 현재 pointer generation이
    /// 정확히 `n`인 rotation만 허용합니다. 반환 pointer generation은 각각 1 또는 `n + 1`입니다.
    ///
    /// # Errors
    ///
    /// metadata revision 또는 pointer generation이 다르거나 key가 유효한 다음 active key가
    /// 아니면 전체 transaction을 rollback합니다.
    pub fn activate_and_compare_swap_pointer(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_metadata_revision: u64,
        expected_generation: Option<u64>,
        changed_at: Timestamp,
    ) -> Result<ActiveKeyPointer, KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let current = required_metadata(&transaction, key_id, &self.database_path)?;
        let pointer = activate_pointer_in_transaction(
            &transaction,
            vault_id,
            current,
            expected_metadata_revision,
            expected_generation,
            changed_at,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(pointer)
    }

    /// 현재 active write key pointer를 조회합니다.
    ///
    /// # Errors
    ///
    /// pointer가 active metadata와 일치하지 않거나 DB row가 손상되었으면 거부합니다.
    pub fn active_pointer(
        &self,
        vault_id: VaultId,
        purpose: KeyPurpose,
    ) -> Result<Option<ActiveKeyPointer>, KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        load_pointer(&connection, vault_id, purpose, &self.database_path)
    }

    /// Vault의 metadata와 active pointer를 하나의 `SQLite` read snapshot에서 읽습니다.
    ///
    /// Secure store를 열거하지 않으므로 key material이나 credential prompt를 발생시키지 않습니다.
    ///
    /// # Errors
    ///
    /// schema, row 또는 pointer binding이 손상됐으면 partial status를 반환하지 않습니다.
    pub fn lifecycle_status(
        &self,
        vault_id: VaultId,
    ) -> Result<KeyLifecycleStatus, KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        verify_schema(&connection, &self.database_path)?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|source| self.database_error(source))?;
        let metadata = load_vault_metadata(&transaction, vault_id, &self.database_path)?;
        let active_pointers = SUPPORTED_KEY_PURPOSES
            .into_iter()
            .map(|purpose| load_pointer(&transaction, vault_id, purpose, &self.database_path))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let operations = load_incomplete_operations(&transaction, vault_id, &self.database_path)?;
        let recent_terminal_operations = load_recent_terminal_operations(
            &transaction,
            vault_id,
            RECENT_TERMINAL_OPERATION_LIMIT,
            &self.database_path,
        )?;
        let secure_cleanup_required = transaction
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM key_operation_journal
                    WHERE vault_id = ?1 AND outcome = 'abandoned_present'
                 )",
                [vault_id.to_string()],
                |row| row.get(0),
            )
            .map_err(|source| self.database_error(source))?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(KeyLifecycleStatus::from_records(
            vault_id,
            &metadata,
            &active_pointers,
            &operations,
            &recent_terminal_operations,
            secure_cleanup_required,
        ))
    }

    fn initialize(&self, existed: bool) -> Result<(), KeyMetadataStoreError> {
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        if existed {
            let version = schema_version(&connection, &self.database_path)?;
            if version == 1 {
                verify_base_schema(&connection, &self.database_path)?;
                let transaction = immediate_transaction(&mut connection, &self.database_path)?;
                transaction
                    .execute_batch(MIGRATE_V1_TO_V4_SQL)
                    .map_err(|source| self.database_error(source))?;
                create_and_seed_audit(&transaction, &self.database_path)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|source| self.database_error(source))?;
                transaction
                    .commit()
                    .map_err(|source| self.database_error(source))?;
            } else if version == 2 {
                verify_v2_schema(&connection, &self.database_path)?;
                let transaction = immediate_transaction(&mut connection, &self.database_path)?;
                transaction
                    .execute_batch(MIGRATE_V2_TO_V4_SQL)
                    .map_err(|source| self.database_error(source))?;
                create_and_seed_audit(&transaction, &self.database_path)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|source| self.database_error(source))?;
                transaction
                    .commit()
                    .map_err(|source| self.database_error(source))?;
            } else if version == 3 {
                verify_v3_schema(&connection, &self.database_path)?;
                let transaction = immediate_transaction(&mut connection, &self.database_path)?;
                transaction
                    .execute_batch(MIGRATE_V3_TO_V4_SQL)
                    .map_err(|source| self.database_error(source))?;
                create_and_seed_audit(&transaction, &self.database_path)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|source| self.database_error(source))?;
                transaction
                    .commit()
                    .map_err(|source| self.database_error(source))?;
            } else if version == 4 {
                verify_v4_schema(&connection, &self.database_path)?;
                let transaction = immediate_transaction(&mut connection, &self.database_path)?;
                create_and_seed_audit(&transaction, &self.database_path)?;
                transaction
                    .pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|source| self.database_error(source))?;
                transaction
                    .commit()
                    .map_err(|source| self.database_error(source))?;
            } else if version != SCHEMA_VERSION {
                return Err(KeyMetadataStoreError::UnsupportedSchemaVersion(version));
            }
            return verify_schema(&connection, &self.database_path);
        }
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        transaction
            .execute_batch(CREATE_SCHEMA_SQL)
            .map_err(|source| self.database_error(source))?;
        transaction
            .execute_batch(CREATE_AUDIT_TABLE_SQL)
            .map_err(|source| self.database_error(source))?;
        transaction
            .pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|source| self.database_error(source))?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))
    }

    fn open_connection(&self) -> Result<Connection, KeyMetadataStoreError> {
        open_connection(&self.database_path)
    }

    fn lock_lifecycle(&self) -> Result<std::sync::MutexGuard<'_, ()>, KeyMetadataStoreError> {
        self.lifecycle_lock
            .lock()
            .map_err(|_| KeyMetadataStoreError::LifecycleLockPoisoned)
    }

    fn database_error(&self, source: rusqlite::Error) -> KeyMetadataStoreError {
        KeyMetadataStoreError::Database {
            path: self.database_path.clone(),
            source,
        }
    }
}

impl KeyLifecycleRepository for KeyMetadataStore {
    type Error = KeyMetadataStoreError;

    fn insert_provisioning(&self, metadata: &KeyMetadata) -> Result<(), Self::Error> {
        Self::insert_provisioning(self, metadata)
    }

    fn get(&self, key_id: KeyId) -> Result<Option<KeyMetadata>, Self::Error> {
        Self::get(self, key_id)
    }

    fn active_pointer(
        &self,
        vault_id: VaultId,
        purpose: KeyPurpose,
    ) -> Result<Option<ActiveKeyPointer>, Self::Error> {
        Self::active_pointer(self, vault_id, purpose)
    }

    fn activate_and_compare_swap_pointer(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_metadata_revision: u64,
        expected_generation: Option<u64>,
        changed_at: Timestamp,
    ) -> Result<ActiveKeyPointer, Self::Error> {
        Self::activate_and_compare_swap_pointer(
            self,
            vault_id,
            key_id,
            expected_metadata_revision,
            expected_generation,
            changed_at,
        )
    }

    fn compare_and_swap_state(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_revision: u64,
        next_state: KeyState,
        changed_at: Timestamp,
    ) -> Result<KeyMetadata, Self::Error> {
        Self::compare_and_swap_state(
            self,
            vault_id,
            key_id,
            expected_revision,
            next_state,
            changed_at,
        )
    }
}

impl KeyOperationAuditRepository for KeyMetadataStore {
    type Error = KeyMetadataStoreError;

    fn terminal_audit_page(
        &self,
        vault_id: VaultId,
        before_sequence: Option<u64>,
        limit: usize,
    ) -> Result<KeyOperationAuditPage, Self::Error> {
        if !(1..=MAX_AUDIT_PAGE_SIZE).contains(&limit) || before_sequence == Some(0) {
            return Err(KeyMetadataStoreError::InvalidOperationJournal);
        }
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        let before = before_sequence
            .map(|value| sql_counter(value, "audit cursor"))
            .transpose()?
            .unwrap_or(i64::MAX);
        let fetch_limit = i64::try_from(limit + 1)
            .map_err(|_| KeyMetadataStoreError::CounterTooLarge("audit page size"))?;
        let mut statement = connection
            .prepare(
                "SELECT sequence, target_key_id, purpose, action, stage, outcome, origin, occurred_at
                 FROM key_operation_audit_event
                 WHERE vault_id = ?1 AND sequence < ?2
                 ORDER BY sequence DESC
                 LIMIT ?3",
            )
            .map_err(|source| self.database_error(source))?;
        let rows = statement
            .query_map(
                rusqlite::params![vault_id.to_string(), before, fetch_limit],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                },
            )
            .map_err(|source| self.database_error(source))?;
        let mut events = rows
            .map(|row| {
                row.map_err(|source| self.database_error(source))
                    .and_then(audit_event_from_row)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = events.len() > limit;
        events.truncate(limit);
        let next_cursor = has_more
            .then(|| events.last().map(|event| event.sequence()))
            .flatten();
        Ok(KeyOperationAuditPage::new(events, next_cursor))
    }
}

impl KeyLifecycleStatusRepository for KeyMetadataStore {
    fn lifecycle_status(&self, vault_id: VaultId) -> Result<KeyLifecycleStatus, Self::Error> {
        Self::lifecycle_status(self, vault_id)
    }
}

impl KeyOperationJournal for KeyMetadataStore {
    fn begin_operation(&self, operation: &KeyOperationRecord) -> Result<(), Self::Error> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        let changed = connection
            .execute(
                "INSERT INTO key_operation_journal (
                    target_key_id, vault_id, purpose, action, previous_key_id,
                    stage, outcome, started_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                rusqlite::params![
                    operation.target_key_id().to_string(),
                    operation.vault_id().to_string(),
                    operation.purpose().as_str(),
                    operation_action_name(operation.action()),
                    operation.previous_key_id().map(|key_id| key_id.to_string()),
                    operation.stage().as_str(),
                    operation.outcome().map(KeyOperationOutcome::as_str),
                    operation.started_at().to_string(),
                    operation.updated_at().to_string(),
                ],
            )
            .map_err(|source| self.database_error(source))?;
        if changed != 1 {
            return Err(KeyMetadataStoreError::OperationJournalConflict);
        }
        Ok(())
    }

    fn advance_operation(
        &self,
        target_key_id: KeyId,
        expected: KeyOperationStage,
        next: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error> {
        if expected.next() != Some(next) {
            return Err(KeyMetadataStoreError::InvalidOperationStageTransition);
        }
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        let outcome = (next == KeyOperationStage::Completed)
            .then_some(KeyOperationOutcome::Succeeded.as_str());
        let changed = connection
            .execute(
                "UPDATE key_operation_journal
                 SET stage = ?1, outcome = ?2, updated_at = ?3
                 WHERE target_key_id = ?4 AND stage = ?5
                   AND outcome IS NULL AND updated_at <= ?3",
                rusqlite::params![
                    next.as_str(),
                    outcome,
                    changed_at.to_string(),
                    target_key_id.to_string(),
                    expected.as_str(),
                ],
            )
            .map_err(|source| self.database_error(source))?;
        if changed != 1 {
            return Err(KeyMetadataStoreError::OperationJournalConflict);
        }
        Ok(())
    }

    fn incomplete_operations(
        &self,
        vault_id: VaultId,
    ) -> Result<Vec<KeyOperationRecord>, Self::Error> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        load_incomplete_operations(&connection, vault_id, &self.database_path)
    }
}

impl KeyOperationReconciliationRepository for KeyMetadataStore {
    fn abandoned_orphan_cleanup_eligible(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
    ) -> Result<bool, Self::Error> {
        let _guard = self.lock_lifecycle()?;
        let connection = self.open_connection()?;
        connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM key_operation_journal journal
                    WHERE journal.vault_id = ?1
                      AND journal.target_key_id = ?2
                      AND journal.outcome = 'abandoned_present'
                      AND NOT EXISTS (
                          SELECT 1 FROM key_metadata metadata
                          WHERE metadata.key_id = journal.target_key_id
                      )
                      AND NOT EXISTS (
                          SELECT 1 FROM active_key_pointer pointer
                          WHERE pointer.vault_id = journal.vault_id
                            AND pointer.key_id = journal.target_key_id
                      )
                 )",
                rusqlite::params![vault_id.to_string(), target_key_id.to_string()],
                |row| row.get(0),
            )
            .map_err(|source| self.database_error(source))
    }

    fn mark_abandoned_orphan_cleaned(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error> {
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let changed = transaction
            .execute(
                "UPDATE key_operation_journal AS journal
                 SET outcome = 'abandoned_cleaned', updated_at = ?1
                 WHERE vault_id = ?2 AND target_key_id = ?3
                   AND outcome = 'abandoned_present' AND updated_at <= ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM key_metadata metadata
                       WHERE metadata.key_id = journal.target_key_id
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM active_key_pointer pointer
                       WHERE pointer.vault_id = journal.vault_id
                         AND pointer.key_id = journal.target_key_id
                   )",
                rusqlite::params![
                    changed_at.to_string(),
                    vault_id.to_string(),
                    target_key_id.to_string(),
                ],
            )
            .map_err(|source| self.database_error(source))?;
        if changed != 1 {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        append_terminal_audit_event(
            &transaction,
            target_key_id,
            KeyOperationOutcome::AbandonedCleaned,
            changed_at,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))
    }

    fn complete_committed_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<CommittedOperationRepair, Self::Error> {
        if !matches!(
            expected_stage,
            KeyOperationStage::MetadataInserted | KeyOperationStage::ActivePublished
        ) {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let operation = load_incomplete_operations(&transaction, vault_id, &self.database_path)?
            .into_iter()
            .find(|operation| operation.target_key_id() == target_key_id)
            .ok_or(KeyMetadataStoreError::OperationJournalConflict)?;
        if operation.stage() != expected_stage {
            return Err(KeyMetadataStoreError::OperationJournalConflict);
        }
        let pointer = load_pointer(
            &transaction,
            vault_id,
            operation.purpose(),
            &self.database_path,
        )?
        .ok_or(KeyMetadataStoreError::InvalidOperationReconciliation)?;
        if pointer.key_id() != target_key_id {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }

        let previous_key_moved_to_retiring = retire_previous_key_in_transaction(
            &transaction,
            &operation,
            changed_at,
            &self.database_path,
        )?;

        if expected_stage == KeyOperationStage::MetadataInserted {
            advance_journal_in_transaction(
                &transaction,
                target_key_id,
                KeyOperationStage::MetadataInserted,
                KeyOperationStage::ActivePublished,
                changed_at,
                &self.database_path,
            )?;
        }
        advance_journal_in_transaction(
            &transaction,
            target_key_id,
            KeyOperationStage::ActivePublished,
            KeyOperationStage::Completed,
            changed_at,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(CommittedOperationRepair::new(
            previous_key_moved_to_retiring,
        ))
    }

    fn resume_unpublished_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<ResumedOperationRepair, Self::Error> {
        if matches!(
            expected_stage,
            KeyOperationStage::ActivePublished | KeyOperationStage::Completed
        ) {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let operation = required_incomplete_operation(
            &transaction,
            vault_id,
            target_key_id,
            expected_stage,
            &self.database_path,
        )?;
        let existing_target = load_metadata(&transaction, target_key_id, &self.database_path)?;
        if expected_stage == KeyOperationStage::MetadataInserted && existing_target.is_none() {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        let target = if let Some(metadata) = existing_target {
            ensure_vault(&metadata, vault_id)?;
            if metadata.purpose() != operation.purpose()
                || metadata.state() != KeyState::Provisioning
            {
                return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
            }
            metadata
        } else {
            let metadata = KeyMetadata::provisioning(
                vault_id,
                target_key_id,
                operation.purpose(),
                operation.started_at(),
            );
            insert_metadata(&transaction, &metadata, &self.database_path)?;
            metadata
        };
        let current_pointer = load_pointer(
            &transaction,
            vault_id,
            operation.purpose(),
            &self.database_path,
        )?;
        let expected_generation = match operation.action() {
            KeyProvisioningAction::Provision => {
                if current_pointer.is_some() {
                    return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
                }
                None
            }
            KeyProvisioningAction::Rotate => {
                let pointer = current_pointer
                    .as_ref()
                    .ok_or(KeyMetadataStoreError::InvalidOperationReconciliation)?;
                if Some(pointer.key_id()) != operation.previous_key_id() {
                    return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
                }
                Some(pointer.generation())
            }
        };
        let pointer = activate_pointer_in_transaction(
            &transaction,
            vault_id,
            target,
            1,
            expected_generation,
            changed_at,
            &self.database_path,
        )?;
        let previous_key_moved_to_retiring = retire_previous_key_in_transaction(
            &transaction,
            &operation,
            changed_at,
            &self.database_path,
        )?;
        finish_journal_in_transaction(
            &transaction,
            target_key_id,
            expected_stage,
            KeyOperationOutcome::Succeeded,
            changed_at,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))?;
        Ok(ResumedOperationRepair::new(
            pointer.generation(),
            previous_key_moved_to_retiring,
        ))
    }

    fn abandon_unpublished_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        outcome: KeyOperationOutcome,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error> {
        if !matches!(
            outcome,
            KeyOperationOutcome::AbandonedPresent | KeyOperationOutcome::AbandonedMissing
        ) || expected_stage == KeyOperationStage::Completed
        {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        let _guard = self.lock_lifecycle()?;
        let mut connection = self.open_connection()?;
        let transaction = immediate_transaction(&mut connection, &self.database_path)?;
        let operation = required_incomplete_operation(
            &transaction,
            vault_id,
            target_key_id,
            expected_stage,
            &self.database_path,
        )?;
        if load_metadata(&transaction, target_key_id, &self.database_path)?.is_some()
            || load_pointer(
                &transaction,
                vault_id,
                operation.purpose(),
                &self.database_path,
            )?
            .is_some_and(|pointer| pointer.key_id() == target_key_id)
        {
            return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
        }
        finish_journal_in_transaction(
            &transaction,
            target_key_id,
            expected_stage,
            outcome,
            changed_at,
            &self.database_path,
        )?;
        transaction
            .commit()
            .map_err(|source| self.database_error(source))
    }
}

const fn operation_action_name(action: KeyProvisioningAction) -> &'static str {
    match action {
        KeyProvisioningAction::Provision => "provision",
        KeyProvisioningAction::Rotate => "rotate",
    }
}

fn insert_metadata(
    transaction: &Transaction<'_>,
    metadata: &KeyMetadata,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let revision = sql_counter(metadata.revision(), "metadata revision")?;
    transaction
        .execute(
            "INSERT INTO key_metadata (
                key_id, vault_id, purpose, state, created_at, state_changed_at, revision
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                metadata.key_id().to_string(),
                metadata.vault_id().to_string(),
                metadata.purpose().as_str(),
                metadata.state().as_str(),
                metadata.created_at().to_string(),
                metadata.state_changed_at().to_string(),
                revision,
            ],
        )
        .map_err(|source| database_error(database_path, source))?;
    Ok(())
}

fn advance_journal_in_transaction(
    transaction: &Transaction<'_>,
    target_key_id: KeyId,
    expected: KeyOperationStage,
    next: KeyOperationStage,
    changed_at: Timestamp,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let outcome =
        (next == KeyOperationStage::Completed).then_some(KeyOperationOutcome::Succeeded.as_str());
    let changed = transaction
        .execute(
            "UPDATE key_operation_journal
             SET stage = ?1, outcome = ?2, updated_at = ?3
             WHERE target_key_id = ?4 AND stage = ?5
               AND outcome IS NULL AND updated_at <= ?3",
            rusqlite::params![
                next.as_str(),
                outcome,
                changed_at.to_string(),
                target_key_id.to_string(),
                expected.as_str(),
            ],
        )
        .map_err(|source| database_error(database_path, source))?;
    if changed != 1 {
        return Err(KeyMetadataStoreError::OperationJournalConflict);
    }
    if let Some(outcome) = outcome {
        append_terminal_audit_event(
            transaction,
            target_key_id,
            KeyOperationOutcome::parse_stored(outcome)
                .ok_or(KeyMetadataStoreError::InvalidOperationJournal)?,
            changed_at,
            database_path,
        )?;
    }
    Ok(())
}

fn required_incomplete_operation(
    connection: &Connection,
    vault_id: VaultId,
    target_key_id: KeyId,
    expected_stage: KeyOperationStage,
    database_path: &Path,
) -> Result<KeyOperationRecord, KeyMetadataStoreError> {
    let operation = load_incomplete_operations(connection, vault_id, database_path)?
        .into_iter()
        .find(|operation| operation.target_key_id() == target_key_id)
        .ok_or(KeyMetadataStoreError::OperationJournalConflict)?;
    if operation.stage() != expected_stage {
        return Err(KeyMetadataStoreError::OperationJournalConflict);
    }
    Ok(operation)
}

fn finish_journal_in_transaction(
    transaction: &Transaction<'_>,
    target_key_id: KeyId,
    expected_stage: KeyOperationStage,
    outcome: KeyOperationOutcome,
    changed_at: Timestamp,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let next_stage = if outcome == KeyOperationOutcome::Succeeded {
        KeyOperationStage::Completed
    } else {
        expected_stage
    };
    let changed = transaction
        .execute(
            "UPDATE key_operation_journal
             SET stage = ?1, outcome = ?2, updated_at = ?3
             WHERE target_key_id = ?4 AND stage = ?5
               AND outcome IS NULL AND updated_at <= ?3",
            rusqlite::params![
                next_stage.as_str(),
                outcome.as_str(),
                changed_at.to_string(),
                target_key_id.to_string(),
                expected_stage.as_str(),
            ],
        )
        .map_err(|source| database_error(database_path, source))?;
    if changed != 1 {
        return Err(KeyMetadataStoreError::OperationJournalConflict);
    }
    append_terminal_audit_event(
        transaction,
        target_key_id,
        outcome,
        changed_at,
        database_path,
    )?;
    Ok(())
}

fn append_terminal_audit_event(
    transaction: &Transaction<'_>,
    target_key_id: KeyId,
    outcome: KeyOperationOutcome,
    occurred_at: Timestamp,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let inserted = transaction
        .execute(
            "INSERT INTO key_operation_audit_event (
                vault_id, target_key_id, purpose, action, stage, outcome, origin, occurred_at
             )
             SELECT vault_id, target_key_id, purpose, action, stage, ?1, 'recorded', ?2
             FROM key_operation_journal
             WHERE target_key_id = ?3 AND outcome = ?1",
            rusqlite::params![
                outcome.as_str(),
                occurred_at.to_string(),
                target_key_id.to_string(),
            ],
        )
        .map_err(|source| database_error(database_path, source))?;
    if inserted != 1 {
        return Err(KeyMetadataStoreError::OperationJournalConflict);
    }
    Ok(())
}

fn retire_previous_key_in_transaction(
    transaction: &Transaction<'_>,
    operation: &KeyOperationRecord,
    changed_at: Timestamp,
    database_path: &Path,
) -> Result<bool, KeyMetadataStoreError> {
    let Some(previous_key_id) = operation.previous_key_id() else {
        return Ok(false);
    };
    let previous = required_metadata(transaction, previous_key_id, database_path)?;
    ensure_vault(&previous, operation.vault_id())?;
    if previous.purpose() != operation.purpose() {
        return Err(KeyMetadataStoreError::InvalidOperationReconciliation);
    }
    match previous.state() {
        KeyState::Active => {
            let previous_revision = previous.revision();
            let retiring = previous
                .transitioned(KeyState::Retiring, changed_at)
                .map_err(KeyMetadataStoreError::InvalidLifecycle)?;
            update_metadata(transaction, &retiring, previous_revision, database_path)?;
            Ok(true)
        }
        KeyState::Retiring => Ok(false),
        KeyState::Provisioning | KeyState::Retired | KeyState::Lost => {
            Err(KeyMetadataStoreError::InvalidOperationReconciliation)
        }
    }
}

fn update_metadata(
    transaction: &Transaction<'_>,
    metadata: &KeyMetadata,
    expected_revision: u64,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let expected = sql_counter(expected_revision, "metadata revision")?;
    let revision = sql_counter(metadata.revision(), "metadata revision")?;
    let changed = transaction
        .execute(
            "UPDATE key_metadata
             SET state = ?1, state_changed_at = ?2, revision = ?3
             WHERE key_id = ?4 AND vault_id = ?5 AND purpose = ?6 AND revision = ?7",
            rusqlite::params![
                metadata.state().as_str(),
                metadata.state_changed_at().to_string(),
                revision,
                metadata.key_id().to_string(),
                metadata.vault_id().to_string(),
                metadata.purpose().as_str(),
                expected,
            ],
        )
        .map_err(|source| database_error(database_path, source))?;
    if changed != 1 {
        return Err(KeyMetadataStoreError::MetadataRevisionConflict {
            expected: expected_revision,
            actual: metadata.revision().saturating_sub(1),
        });
    }
    Ok(())
}

fn activate_pointer_in_transaction(
    transaction: &Transaction<'_>,
    vault_id: VaultId,
    current: KeyMetadata,
    expected_metadata_revision: u64,
    expected_generation: Option<u64>,
    changed_at: Timestamp,
    database_path: &Path,
) -> Result<ActiveKeyPointer, KeyMetadataStoreError> {
    ensure_vault(&current, vault_id)?;
    ensure_revision(&current, expected_metadata_revision)?;
    let active = current
        .transitioned(KeyState::Active, changed_at)
        .map_err(KeyMetadataStoreError::InvalidLifecycle)?;
    let actual_pointer = load_pointer(transaction, vault_id, active.purpose(), database_path)?;
    let actual_generation = actual_pointer.as_ref().map(ActiveKeyPointer::generation);
    if actual_generation != expected_generation {
        return Err(KeyMetadataStoreError::PointerGenerationConflict {
            expected: expected_generation,
            actual: actual_generation,
        });
    }
    let generation = match expected_generation {
        None => 1,
        Some(value) => value
            .checked_add(1)
            .ok_or(KeyMetadataStoreError::CounterTooLarge("pointer generation"))?,
    };
    update_metadata(
        transaction,
        &active,
        expected_metadata_revision,
        database_path,
    )?;
    write_pointer(
        transaction,
        &active,
        expected_generation,
        sql_counter(generation, "pointer generation")?,
        database_path,
    )?;
    ActiveKeyPointer::try_bind(&active, generation).map_err(KeyMetadataStoreError::InvalidLifecycle)
}

fn write_pointer(
    transaction: &Transaction<'_>,
    active: &KeyMetadata,
    expected_generation: Option<u64>,
    generation: i64,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let changed = if let Some(expected) = expected_generation {
        let expected = sql_counter(expected, "pointer generation")?;
        transaction.execute(
            "UPDATE active_key_pointer
             SET key_id = ?1, generation = ?2
             WHERE vault_id = ?3 AND purpose = ?4 AND generation = ?5",
            rusqlite::params![
                active.key_id().to_string(),
                generation,
                active.vault_id().to_string(),
                active.purpose().as_str(),
                expected,
            ],
        )
    } else {
        transaction.execute(
            "INSERT INTO active_key_pointer (vault_id, purpose, key_id, generation)
             VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                active.vault_id().to_string(),
                active.purpose().as_str(),
                active.key_id().to_string(),
                generation,
            ],
        )
    }
    .map_err(|source| database_error(database_path, source))?;
    if changed != 1 {
        return Err(KeyMetadataStoreError::PointerGenerationConflict {
            expected: expected_generation,
            actual: None,
        });
    }
    Ok(())
}

fn required_metadata(
    connection: &Connection,
    key_id: KeyId,
    database_path: &Path,
) -> Result<KeyMetadata, KeyMetadataStoreError> {
    load_metadata(connection, key_id, database_path)?
        .ok_or(KeyMetadataStoreError::KeyNotFound(key_id))
}

fn load_metadata(
    connection: &Connection,
    key_id: KeyId,
    database_path: &Path,
) -> Result<Option<KeyMetadata>, KeyMetadataStoreError> {
    let row = connection
        .query_row(
            "SELECT vault_id, key_id, purpose, state, created_at, state_changed_at, revision
             FROM key_metadata WHERE key_id = ?1",
            [key_id.to_string()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()
        .map_err(|source| database_error(database_path, source))?;
    row.map(|row| metadata_from_row(row, database_path))
        .transpose()
}

fn load_vault_metadata(
    connection: &Connection,
    vault_id: VaultId,
    database_path: &Path,
) -> Result<Vec<KeyMetadata>, KeyMetadataStoreError> {
    let mut statement = connection
        .prepare(
            "SELECT vault_id, key_id, purpose, state, created_at, state_changed_at, revision
             FROM key_metadata
             WHERE vault_id = ?1
             ORDER BY purpose ASC, created_at ASC, key_id ASC",
        )
        .map_err(|source| database_error(database_path, source))?;
    let rows = statement
        .query_map([vault_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .map_err(|source| database_error(database_path, source))?;
    rows.map(|row| {
        row.map_err(|source| database_error(database_path, source))
            .and_then(|raw| metadata_from_row(raw, database_path))
    })
    .collect()
}

fn load_incomplete_operations(
    connection: &Connection,
    vault_id: VaultId,
    database_path: &Path,
) -> Result<Vec<KeyOperationRecord>, KeyMetadataStoreError> {
    load_operations(
        connection,
        vault_id,
        database_path,
        "SELECT target_key_id, vault_id, purpose, action, previous_key_id,
                stage, outcome, started_at, updated_at
         FROM key_operation_journal
         WHERE vault_id = ?1 AND outcome IS NULL
         ORDER BY started_at ASC, target_key_id ASC",
    )
}

fn audit_event_from_row(
    raw: (i64, String, String, String, String, String, String, String),
) -> Result<KeyOperationAuditEvent, KeyMetadataStoreError> {
    let (sequence, target_key_id, purpose, action, stage, outcome, origin, occurred_at) = raw;
    let sequence = u64::try_from(sequence)
        .ok()
        .filter(|value| *value > 0)
        .ok_or(KeyMetadataStoreError::InvalidStoredCounter(
            "audit sequence",
        ))?;
    let target_key_id = KeyId::parse(&target_key_id)
        .map_err(|source| invalid_identity("audit.target_key_id", source))?;
    let purpose =
        KeyPurpose::parse_stored(&purpose).map_err(KeyMetadataStoreError::InvalidLifecycle)?;
    let action = match action.as_str() {
        "provision" => KeyProvisioningAction::Provision,
        "rotate" => KeyProvisioningAction::Rotate,
        _ => return Err(KeyMetadataStoreError::InvalidOperationJournal),
    };
    let stage = KeyOperationStage::parse_stored(&stage)
        .ok_or(KeyMetadataStoreError::InvalidOperationJournal)?;
    let outcome = KeyOperationOutcome::parse_stored(&outcome)
        .ok_or(KeyMetadataStoreError::InvalidOperationJournal)?;
    let origin = KeyOperationAuditOrigin::parse_stored(&origin)
        .ok_or(KeyMetadataStoreError::InvalidOperationJournal)?;
    let occurred_at = Timestamp::parse(&occurred_at).map_err(|source| {
        KeyMetadataStoreError::InvalidTimestamp {
            field: "audit.occurred_at",
            source,
        }
    })?;
    Ok(KeyOperationAuditEvent::new(
        sequence,
        target_key_id,
        purpose,
        action,
        stage,
        outcome,
        origin,
        occurred_at,
    ))
}

fn load_recent_terminal_operations(
    connection: &Connection,
    vault_id: VaultId,
    limit: usize,
    database_path: &Path,
) -> Result<Vec<KeyOperationRecord>, KeyMetadataStoreError> {
    if limit != RECENT_TERMINAL_OPERATION_LIMIT {
        return Err(KeyMetadataStoreError::InvalidOperationJournal);
    }
    load_operations(
        connection,
        vault_id,
        database_path,
        "SELECT target_key_id, vault_id, purpose, action, previous_key_id,
                stage, outcome, started_at, updated_at
         FROM key_operation_journal
         WHERE vault_id = ?1 AND outcome IS NOT NULL
         ORDER BY updated_at DESC, target_key_id ASC
         LIMIT 32",
    )
}

fn load_operations(
    connection: &Connection,
    vault_id: VaultId,
    database_path: &Path,
    sql: &str,
) -> Result<Vec<KeyOperationRecord>, KeyMetadataStoreError> {
    let mut statement = connection
        .prepare(sql)
        .map_err(|source| database_error(database_path, source))?;
    let rows = statement
        .query_map([vault_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
            ))
        })
        .map_err(|source| database_error(database_path, source))?;
    rows.map(|row| {
        let (
            target_key_id,
            stored_vault_id,
            purpose,
            action,
            previous_key_id,
            stage,
            outcome,
            started_at,
            updated_at,
        ) = row.map_err(|source| database_error(database_path, source))?;
        let target_key_id = KeyId::parse(&target_key_id)
            .map_err(|source| invalid_identity("operation.target_key_id", source))?;
        let stored_vault_id = VaultId::parse(&stored_vault_id)
            .map_err(|source| invalid_identity("operation.vault_id", source))?;
        if stored_vault_id != vault_id {
            return Err(KeyMetadataStoreError::VaultMismatch {
                expected: vault_id,
                actual: stored_vault_id,
            });
        }
        let purpose =
            KeyPurpose::parse_stored(&purpose).map_err(KeyMetadataStoreError::InvalidLifecycle)?;
        let action = match action.as_str() {
            "provision" => KeyProvisioningAction::Provision,
            "rotate" => KeyProvisioningAction::Rotate,
            _ => return Err(KeyMetadataStoreError::InvalidOperationJournal),
        };
        let previous_key_id = previous_key_id
            .map(|value| {
                KeyId::parse(&value)
                    .map_err(|source| invalid_identity("operation.previous_key_id", source))
            })
            .transpose()?;
        let stage = KeyOperationStage::parse_stored(&stage)
            .ok_or(KeyMetadataStoreError::InvalidOperationJournal)?;
        let outcome = outcome
            .map(|value| {
                KeyOperationOutcome::parse_stored(&value)
                    .ok_or(KeyMetadataStoreError::InvalidOperationJournal)
            })
            .transpose()?;
        let started_at = Timestamp::parse(&started_at).map_err(|source| {
            KeyMetadataStoreError::InvalidTimestamp {
                field: "operation.started_at",
                source,
            }
        })?;
        let updated_at = Timestamp::parse(&updated_at).map_err(|source| {
            KeyMetadataStoreError::InvalidTimestamp {
                field: "operation.updated_at",
                source,
            }
        })?;
        KeyOperationRecord::try_from_stored(
            target_key_id,
            stored_vault_id,
            purpose,
            action,
            previous_key_id,
            stage,
            outcome,
            started_at,
            updated_at,
        )
        .map_err(KeyMetadataStoreError::InvalidOperationJournalInvariant)
    })
    .collect()
}

#[allow(clippy::type_complexity)]
fn metadata_from_row(
    row: (String, String, String, String, String, String, i64),
    _database_path: &Path,
) -> Result<KeyMetadata, KeyMetadataStoreError> {
    let (vault_id, key_id, purpose, state, created_at, state_changed_at, revision) = row;
    let vault_id =
        VaultId::parse(&vault_id).map_err(|source| invalid_identity("vault_id", source))?;
    let key_id = KeyId::parse(&key_id).map_err(|source| invalid_identity("key_id", source))?;
    let purpose =
        KeyPurpose::parse_stored(&purpose).map_err(KeyMetadataStoreError::InvalidLifecycle)?;
    let state = KeyState::parse_stored(&state).map_err(KeyMetadataStoreError::InvalidLifecycle)?;
    let created_at = Timestamp::parse(&created_at).map_err(|source| {
        KeyMetadataStoreError::InvalidTimestamp {
            field: "created_at",
            source,
        }
    })?;
    let state_changed_at = Timestamp::parse(&state_changed_at).map_err(|source| {
        KeyMetadataStoreError::InvalidTimestamp {
            field: "state_changed_at",
            source,
        }
    })?;
    let revision = u64::try_from(revision)
        .map_err(|_| KeyMetadataStoreError::InvalidStoredCounter("metadata revision"))?;
    KeyMetadata::try_from_stored(
        vault_id,
        key_id,
        purpose,
        state,
        created_at,
        state_changed_at,
        revision,
    )
    .map_err(KeyMetadataStoreError::InvalidLifecycle)
}

fn load_pointer(
    connection: &Connection,
    vault_id: VaultId,
    purpose: KeyPurpose,
    database_path: &Path,
) -> Result<Option<ActiveKeyPointer>, KeyMetadataStoreError> {
    let row = connection
        .query_row(
            "SELECT key_id, generation FROM active_key_pointer
             WHERE vault_id = ?1 AND purpose = ?2",
            rusqlite::params![vault_id.to_string(), purpose.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()
        .map_err(|source| database_error(database_path, source))?;
    let Some((key_id, generation)) = row else {
        return Ok(None);
    };
    let key_id = KeyId::parse(&key_id).map_err(|source| invalid_identity("key_id", source))?;
    let metadata = required_metadata(connection, key_id, database_path)?;
    if metadata.vault_id() != vault_id || metadata.purpose() != purpose {
        return Err(KeyMetadataStoreError::InvalidActivePointer);
    }
    let generation = u64::try_from(generation)
        .map_err(|_| KeyMetadataStoreError::InvalidStoredCounter("pointer generation"))?;
    ActiveKeyPointer::try_bind(&metadata, generation)
        .map(Some)
        .map_err(|_| KeyMetadataStoreError::InvalidActivePointer)
}

fn ensure_vault(metadata: &KeyMetadata, vault_id: VaultId) -> Result<(), KeyMetadataStoreError> {
    if metadata.vault_id() != vault_id {
        return Err(KeyMetadataStoreError::VaultMismatch {
            expected: vault_id,
            actual: metadata.vault_id(),
        });
    }
    Ok(())
}

fn ensure_revision(metadata: &KeyMetadata, expected: u64) -> Result<(), KeyMetadataStoreError> {
    if metadata.revision() != expected {
        return Err(KeyMetadataStoreError::MetadataRevisionConflict {
            expected,
            actual: metadata.revision(),
        });
    }
    Ok(())
}

fn immediate_transaction<'connection>(
    connection: &'connection mut Connection,
    database_path: &Path,
) -> Result<Transaction<'connection>, KeyMetadataStoreError> {
    connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|source| database_error(database_path, source))
}

fn open_connection(database_path: &Path) -> Result<Connection, KeyMetadataStoreError> {
    reject_symlink_if_present(database_path)?;
    reject_symlink_if_present(&sidecar_path(database_path, "-wal"))?;
    reject_symlink_if_present(&sidecar_path(database_path, "-shm"))?;
    let connection =
        Connection::open(database_path).map_err(|source| database_error(database_path, source))?;
    connection
        .busy_timeout(SQLITE_BUSY_TIMEOUT)
        .map_err(|source| database_error(database_path, source))?;
    connection
        .execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA secure_delete = ON;",
        )
        .map_err(|source| database_error(database_path, source))?;
    set_private_permissions(database_path)?;
    Ok(connection)
}

fn verify_schema(
    connection: &Connection,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    verify_v4_schema(connection, database_path)?;
    let audit = table_sql(connection, "key_operation_audit_event", database_path)?;
    if !audit.as_deref().is_some_and(|sql| {
        sql.contains("sequence INTEGER PRIMARY KEY AUTOINCREMENT")
            && sql.contains("outcome TEXT NOT NULL")
            && sql.contains("origin TEXT NOT NULL")
            && sql.contains("occurred_at TEXT NOT NULL")
            && sql.contains("STRICT")
    }) {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    let immutable_trigger_count: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_schema
             WHERE type = 'trigger' AND name IN (
                'key_operation_audit_no_update', 'key_operation_audit_no_delete'
             )",
            [],
            |row| row.get(0),
        )
        .map_err(|source| database_error(database_path, source))?;
    if immutable_trigger_count != 2 {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    Ok(())
}

fn verify_v4_schema(
    connection: &Connection,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    verify_base_schema(connection, database_path)?;
    let journal = table_sql(connection, "key_operation_journal", database_path)?;
    if !journal.as_deref().is_some_and(|sql| {
        sql.contains("target_key_id TEXT PRIMARY KEY")
            && sql.contains("active_published")
            && sql.contains("previous_key_id")
            && sql.contains("outcome TEXT")
            && sql.contains("abandoned_present")
            && sql.contains("abandoned_cleaned")
            && sql.contains("STRICT")
    }) {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    Ok(())
}

fn create_and_seed_audit(
    transaction: &Transaction<'_>,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    transaction
        .execute_batch(CREATE_AUDIT_TABLE_SQL)
        .map_err(|source| database_error(database_path, source))?;
    transaction
        .execute_batch(SEED_AUDIT_FROM_TERMINAL_SQL)
        .map_err(|source| database_error(database_path, source))
}

fn verify_v3_schema(
    connection: &Connection,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    verify_base_schema(connection, database_path)?;
    let journal = table_sql(connection, "key_operation_journal", database_path)?;
    if !journal.as_deref().is_some_and(|sql| {
        sql.contains("target_key_id TEXT PRIMARY KEY")
            && sql.contains("active_published")
            && sql.contains("previous_key_id")
            && sql.contains("outcome TEXT")
            && sql.contains("abandoned_present")
            && !sql.contains("abandoned_cleaned")
            && sql.contains("STRICT")
    }) {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    Ok(())
}

fn verify_v2_schema(
    connection: &Connection,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    verify_base_schema(connection, database_path)?;
    let journal = table_sql(connection, "key_operation_journal", database_path)?;
    if !journal.as_deref().is_some_and(|sql| {
        sql.contains("target_key_id TEXT PRIMARY KEY")
            && sql.contains("active_published")
            && sql.contains("previous_key_id")
            && !sql.contains("outcome TEXT")
            && sql.contains("STRICT")
    }) {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    Ok(())
}

fn verify_base_schema(
    connection: &Connection,
    database_path: &Path,
) -> Result<(), KeyMetadataStoreError> {
    let metadata = table_sql(connection, "key_metadata", database_path)?;
    let pointer = table_sql(connection, "active_key_pointer", database_path)?;
    if !metadata.as_deref().is_some_and(|sql| {
        sql.contains("revision INTEGER NOT NULL")
            && sql.contains("UNIQUE (vault_id, purpose, key_id)")
            && sql.contains("STRICT")
    }) || !pointer.as_deref().is_some_and(|sql| {
        sql.contains("generation INTEGER NOT NULL")
            && sql.contains("REFERENCES key_metadata")
            && sql.contains("STRICT")
    }) {
        return Err(KeyMetadataStoreError::InvalidSchema);
    }
    Ok(())
}

fn table_sql(
    connection: &Connection,
    table_name: &str,
    database_path: &Path,
) -> Result<Option<String>, KeyMetadataStoreError> {
    connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = ?1",
            [table_name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| database_error(database_path, source))
}

fn count_rows(
    connection: &Connection,
    table: &'static str,
    database_path: &Path,
) -> Result<u64, KeyMetadataStoreError> {
    let sql = match table {
        "key_metadata" => "SELECT count(*) FROM key_metadata",
        "active_key_pointer" => "SELECT count(*) FROM active_key_pointer",
        _ => return Err(KeyMetadataStoreError::InvalidSchema),
    };
    connection
        .query_row(sql, [], |row| row.get(0))
        .map_err(|source| database_error(database_path, source))
}

fn schema_version(
    connection: &Connection,
    database_path: &Path,
) -> Result<i32, KeyMetadataStoreError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|source| database_error(database_path, source))
}

fn prepare_state_root(configured: &Path) -> Result<PathBuf, KeyMetadataStoreError> {
    match fs::metadata(configured) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(KeyMetadataStoreError::StateRootNotDirectory(
                configured.to_path_buf(),
            ));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(configured).map_err(|source| KeyMetadataStoreError::Io {
                path: configured.to_path_buf(),
                source,
            })?;
        }
        Err(source) => {
            return Err(KeyMetadataStoreError::Io {
                path: configured.to_path_buf(),
                source,
            });
        }
    }
    let canonical = fs::canonicalize(configured).map_err(|source| KeyMetadataStoreError::Io {
        path: configured.to_path_buf(),
        source,
    })?;
    fs::read_dir(&canonical).map_err(|source| KeyMetadataStoreError::Io {
        path: canonical.clone(),
        source,
    })?;
    Ok(canonical)
}

fn reject_symlink_if_present(path: &Path) -> Result<(), KeyMetadataStoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(KeyMetadataStoreError::SymlinkNotAllowed(path.to_path_buf()))
        }
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KeyMetadataStoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn sidecar_path(database_path: &Path, suffix: &str) -> PathBuf {
    let mut value = database_path.as_os_str().to_owned();
    value.push(suffix);
    PathBuf::from(value)
}

fn set_private_permissions(path: &Path) -> Result<(), KeyMetadataStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(path)
            .map_err(|source| KeyMetadataStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(path, permissions).map_err(|source| KeyMetadataStoreError::Io {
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

fn sql_counter(value: u64, name: &'static str) -> Result<i64, KeyMetadataStoreError> {
    i64::try_from(value).map_err(|_| KeyMetadataStoreError::CounterTooLarge(name))
}

fn database_error(path: &Path, source: rusqlite::Error) -> KeyMetadataStoreError {
    KeyMetadataStoreError::Database {
        path: path.to_path_buf(),
        source,
    }
}

fn invalid_identity(field: &'static str, source: IdentityError) -> KeyMetadataStoreError {
    KeyMetadataStoreError::InvalidIdentity { field, source }
}

#[derive(Debug, Error)]
pub enum KeyMetadataStoreError {
    #[error("key metadata state root is not a directory: {0}")]
    StateRootNotDirectory(PathBuf),
    #[error("key metadata paths must not be symbolic links: {0}")]
    SymlinkNotAllowed(PathBuf),
    #[error("key metadata filesystem operation failed for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("key metadata database operation failed for {path}: {source}")]
    Database {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    #[error("key metadata schema version is unsupported: {0}")]
    UnsupportedSchemaVersion(i32),
    #[error("key metadata schema is incomplete or invalid")]
    InvalidSchema,
    #[error("key metadata lifecycle lock is poisoned")]
    LifecycleLockPoisoned,
    #[error("key operation journal compare-and-swap conflict")]
    OperationJournalConflict,
    #[error("key operation journal stage transition is invalid")]
    InvalidOperationStageTransition,
    #[error("stored key operation journal is invalid")]
    InvalidOperationJournal,
    #[error("stored key operation journal invariant is invalid")]
    InvalidOperationJournalInvariant(#[source] KeyOperationJournalInvariantError),
    #[error("key operation cannot be reconciled from the observed metadata and pointer")]
    InvalidOperationReconciliation,
    #[error("provisioning insert requires Provisioning state")]
    ProvisioningStateRequired,
    #[error("key metadata already exists: {0}")]
    KeyAlreadyExists(KeyId),
    #[error("key metadata was not found: {0}")]
    KeyNotFound(KeyId),
    #[error("key belongs to Vault {actual}, not {expected}")]
    VaultMismatch { expected: VaultId, actual: VaultId },
    #[error("key metadata revision conflict: expected {expected}, actual {actual}")]
    MetadataRevisionConflict { expected: u64, actual: u64 },
    #[error("active pointer generation conflict: expected {expected:?}, actual {actual:?}")]
    PointerGenerationConflict {
        expected: Option<u64>,
        actual: Option<u64>,
    },
    #[error("Active transition requires atomic active pointer compare-and-swap")]
    ActivationRequiresPointerCas,
    #[error("active pointer must move away before key state can change: {0}")]
    ActivePointerStillReferencesKey(KeyId),
    #[error("stored key identity field is invalid: {field}: {source}")]
    InvalidIdentity {
        field: &'static str,
        #[source]
        source: IdentityError,
    },
    #[error("stored key timestamp field is invalid: {field}: {source}")]
    InvalidTimestamp {
        field: &'static str,
        #[source]
        source: ManifestError,
    },
    #[error("stored key lifecycle metadata is invalid: {0}")]
    InvalidLifecycle(#[source] KeyLifecycleError),
    #[error("stored active pointer does not reference matching Active metadata")]
    InvalidActivePointer,
    #[error("stored {0} is outside the supported range")]
    InvalidStoredCounter(&'static str),
    #[error("{0} exceeds SQLite's signed integer range")]
    CounterTooLarge(&'static str),
}

#[cfg(test)]
mod tests {
    use std::{fs, thread};

    use rusqlite::Connection;
    use tempfile::TempDir;

    use super::{KeyMetadataStore, KeyMetadataStoreError, KeyMetadataStoreStatus};
    use crate::application::{
        key_operation_audit::KeyOperationAuditRepository,
        key_operation_journal::{
            KeyOperationJournal, KeyOperationOutcome, KeyOperationRecord, KeyOperationStage,
        },
        key_provisioning_approval::KeyProvisioningAction,
    };
    use crate::domain::{
        key_lifecycle::{KeyMetadata, KeyPurpose, KeyState},
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    };

    fn timestamp(minute: u8) -> Timestamp {
        Timestamp::parse(&format!("2026-08-07T01:{minute:02}:00Z")).expect("timestamp")
    }

    fn metadata(vault_id: VaultId, key_id: KeyId) -> KeyMetadata {
        KeyMetadata::provisioning(vault_id, key_id, KeyPurpose::ProtectedIndex, timestamp(0))
    }

    #[test]
    fn creates_private_strict_non_secret_schema() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        assert_eq!(
            store.status().expect("status"),
            KeyMetadataStoreStatus {
                schema_version: 5,
                key_count: 0,
                active_pointer_count: 0,
                incomplete_operation_count: 0,
            }
        );
        let connection = Connection::open(store.database_path()).expect("connection");
        let columns = connection
            .prepare("SELECT name FROM pragma_table_info('key_metadata') ORDER BY cid")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("columns")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect");
        assert_eq!(
            columns,
            [
                "key_id",
                "vault_id",
                "purpose",
                "state",
                "created_at",
                "state_changed_at",
                "revision"
            ]
        );
        assert!(
            !columns
                .iter()
                .any(|column| column.contains("secret") || column.contains("material"))
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(store.database_path())
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn immutable_audit_pages_use_stable_sequence_cursor_and_vault_scope() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let other_vault_id = VaultId::generate();
        let connection = Connection::open(store.database_path()).expect("connection");
        for (index, event_vault_id) in [vault_id, other_vault_id, vault_id, vault_id]
            .into_iter()
            .enumerate()
        {
            connection
                .execute(
                    "INSERT INTO key_operation_audit_event (
                        vault_id, target_key_id, purpose, action, stage, outcome, origin, occurred_at
                     ) VALUES (?1, ?2, 'protected_index', 'provision', 'completed',
                               'succeeded', 'recorded', ?3)",
                    rusqlite::params![
                        event_vault_id.to_string(),
                        KeyId::generate().to_string(),
                        timestamp(u8::try_from(index).expect("minute")).to_string(),
                    ],
                )
                .expect("audit event");
        }
        assert!(
            connection
                .execute("DELETE FROM key_operation_audit_event", [])
                .is_err()
        );
        assert!(
            connection
                .execute(
                    "UPDATE key_operation_audit_event SET outcome = 'abandoned_missing'",
                    [],
                )
                .is_err()
        );
        drop(connection);

        let first = store
            .terminal_audit_page(vault_id, None, 2)
            .expect("first page");
        assert_eq!(first.events().len(), 2);
        assert!(first.events()[0].sequence() > first.events()[1].sequence());
        let cursor = first.next_cursor().expect("cursor");
        let second = store
            .terminal_audit_page(vault_id, Some(cursor), 2)
            .expect("second page");
        assert_eq!(second.events().len(), 1);
        assert!(second.events()[0].sequence() < cursor);
        assert_eq!(second.next_cursor(), None);
    }

    #[test]
    fn migrates_v1_metadata_to_v5_without_replacing_existing_rows() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("v5 store");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let record = metadata(vault_id, key_id);
        store.insert_provisioning(&record).expect("insert metadata");
        let database_path = store.database_path().to_path_buf();
        drop(store);

        let connection = Connection::open(&database_path).expect("connection");
        connection
            .execute_batch(
                "DROP TABLE key_operation_audit_event;
                 DROP TABLE key_operation_journal;
                 PRAGMA user_version = 1;",
            )
            .expect("simulate v1 schema");
        drop(connection);

        let migrated = KeyMetadataStore::open(root.path()).expect("migrated store");
        assert_eq!(migrated.get(key_id).expect("get"), Some(record));
        assert_eq!(
            migrated.status().expect("status"),
            KeyMetadataStoreStatus {
                schema_version: 5,
                key_count: 1,
                active_pointer_count: 0,
                incomplete_operation_count: 0,
            }
        );
    }

    #[test]
    fn migrates_v2_journal_to_terminal_outcomes_without_losing_rows() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("v5 store");
        let database_path = store.database_path().to_path_buf();
        drop(store);
        let completed_key_id = KeyId::generate();
        let incomplete_key_id = KeyId::generate();
        let vault_id = VaultId::generate();
        let connection = Connection::open(&database_path).expect("connection");
        connection
            .execute_batch(
                "DROP TABLE key_operation_audit_event;
                 DROP TABLE key_operation_journal;
                 CREATE TABLE key_operation_journal (
                    target_key_id TEXT PRIMARY KEY NOT NULL,
                    vault_id TEXT NOT NULL,
                    purpose TEXT NOT NULL
                        CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
                    action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
                    previous_key_id TEXT,
                    stage TEXT NOT NULL CHECK (stage IN (
                        'planned', 'secure_created', 'verified', 'metadata_inserted',
                        'active_published', 'completed'
                    )),
                    started_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    CHECK (
                        (action = 'provision' AND previous_key_id IS NULL) OR
                        (action = 'rotate' AND previous_key_id IS NOT NULL)
                    )
                 ) STRICT;
                 PRAGMA user_version = 2;",
            )
            .expect("v2 schema");
        for (key_id, stage) in [
            (completed_key_id, "completed"),
            (incomplete_key_id, "secure_created"),
        ] {
            connection
                .execute(
                    "INSERT INTO key_operation_journal (
                        target_key_id, vault_id, purpose, action, previous_key_id,
                        stage, started_at, updated_at
                     ) VALUES (?1, ?2, 'protected_index', 'provision', NULL, ?3, ?4, ?4)",
                    rusqlite::params![
                        key_id.to_string(),
                        vault_id.to_string(),
                        stage,
                        timestamp(0).to_string(),
                    ],
                )
                .expect("v2 row");
        }
        drop(connection);

        let migrated = KeyMetadataStore::open(root.path()).expect("migrated");
        assert_eq!(migrated.status().expect("status").schema_version, 5);
        assert_eq!(
            migrated
                .status()
                .expect("status")
                .incomplete_operation_count,
            1
        );
        let connection = Connection::open(migrated.database_path()).expect("connection");
        let completed_outcome: String = connection
            .query_row(
                "SELECT outcome FROM key_operation_journal WHERE target_key_id = ?1",
                [completed_key_id.to_string()],
                |row| row.get(0),
            )
            .expect("completed outcome");
        let incomplete_outcome: Option<String> = connection
            .query_row(
                "SELECT outcome FROM key_operation_journal WHERE target_key_id = ?1",
                [incomplete_key_id.to_string()],
                |row| row.get(0),
            )
            .expect("incomplete outcome");
        assert_eq!(completed_outcome, "succeeded");
        assert_eq!(incomplete_outcome, None);
    }

    #[test]
    fn migrates_v3_abandoned_orphan_to_v5_and_seeds_audit_event() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("v5 store");
        let database_path = store.database_path().to_path_buf();
        drop(store);
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let connection = Connection::open(&database_path).expect("connection");
        connection
            .execute_batch(
                "DROP TABLE key_operation_audit_event;
                 ALTER TABLE key_operation_journal RENAME TO key_operation_journal_v4;
                 CREATE TABLE key_operation_journal (
                    target_key_id TEXT PRIMARY KEY NOT NULL,
                    vault_id TEXT NOT NULL,
                    purpose TEXT NOT NULL
                        CHECK (purpose IN ('protected_index', 'vault_key_encryption')),
                    action TEXT NOT NULL CHECK (action IN ('provision', 'rotate')),
                    previous_key_id TEXT,
                    stage TEXT NOT NULL CHECK (stage IN (
                        'planned', 'secure_created', 'verified', 'metadata_inserted',
                        'active_published', 'completed'
                    )),
                    outcome TEXT CHECK (outcome IN (
                        'succeeded', 'abandoned_present', 'abandoned_missing'
                    )),
                    started_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    CHECK (
                        (action = 'provision' AND previous_key_id IS NULL) OR
                        (action = 'rotate' AND previous_key_id IS NOT NULL)
                    ),
                    CHECK (
                        (stage = 'completed' AND outcome = 'succeeded') OR
                        (stage != 'completed' AND (
                            outcome IS NULL OR
                            outcome IN ('abandoned_present', 'abandoned_missing')
                        ))
                    )
                 ) STRICT;
                 DROP TABLE key_operation_journal_v4;
                 PRAGMA user_version = 3;",
            )
            .expect("v3 schema");
        connection
            .execute(
                "INSERT INTO key_operation_journal (
                    target_key_id, vault_id, purpose, action, previous_key_id,
                    stage, outcome, started_at, updated_at
                 ) VALUES (?1, ?2, 'protected_index', 'provision', NULL,
                           'secure_created', 'abandoned_present', ?3, ?3)",
                rusqlite::params![
                    key_id.to_string(),
                    vault_id.to_string(),
                    timestamp(0).to_string(),
                ],
            )
            .expect("v3 audit row");
        drop(connection);

        let migrated = KeyMetadataStore::open(root.path()).expect("migrated");
        assert_eq!(migrated.status().expect("status").schema_version, 5);
        let status = migrated.lifecycle_status(vault_id).expect("lifecycle");
        assert!(status.secure_cleanup_required());
        assert_eq!(
            status.recent_terminal_operations()[0].target_key_id(),
            key_id
        );
        assert_eq!(
            status.recent_terminal_operations()[0]
                .outcome()
                .expect("outcome")
                .as_str(),
            "abandoned_present"
        );
        let audit = migrated
            .terminal_audit_page(vault_id, None, 10)
            .expect("audit page");
        assert_eq!(audit.events().len(), 1);
        assert_eq!(audit.events()[0].target_key_id(), key_id);
        assert_eq!(audit.events()[0].outcome().as_str(), "abandoned_present");
        assert_eq!(audit.events()[0].origin().as_str(), "migration_snapshot");
    }

    #[test]
    fn migrates_v4_terminal_state_to_v5_immutable_audit() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("v5 store");
        let database_path = store.database_path().to_path_buf();
        drop(store);
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let connection = Connection::open(&database_path).expect("connection");
        connection
            .execute(
                "INSERT INTO key_operation_journal (
                    target_key_id, vault_id, purpose, action, previous_key_id,
                    stage, outcome, started_at, updated_at
                 ) VALUES (?1, ?2, 'protected_index', 'provision', NULL,
                           'secure_created', 'abandoned_missing', ?3, ?3)",
                rusqlite::params![
                    key_id.to_string(),
                    vault_id.to_string(),
                    timestamp(0).to_string(),
                ],
            )
            .expect("v4 terminal row");
        connection
            .execute_batch(
                "DROP TABLE key_operation_audit_event;
                 PRAGMA user_version = 4;",
            )
            .expect("v4 schema");
        drop(connection);

        let migrated = KeyMetadataStore::open(root.path()).expect("migrated");
        assert_eq!(migrated.status().expect("status").schema_version, 5);
        let audit = migrated
            .terminal_audit_page(vault_id, None, 10)
            .expect("audit");
        assert_eq!(audit.events().len(), 1);
        assert_eq!(audit.events()[0].target_key_id(), key_id);
        assert_eq!(
            audit.events()[0].outcome(),
            KeyOperationOutcome::AbandonedMissing
        );
        assert_eq!(audit.events()[0].origin().as_str(), "migration_snapshot");
    }

    #[test]
    fn journal_requires_adjacent_cas_and_retains_interrupted_operation() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let operation = KeyOperationRecord::planned(
            key_id,
            vault_id,
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Provision,
            None,
            timestamp(0),
        );
        store.begin_operation(&operation).expect("begin");

        assert!(matches!(
            store.advance_operation(
                key_id,
                KeyOperationStage::Planned,
                KeyOperationStage::Verified,
                timestamp(1),
            ),
            Err(KeyMetadataStoreError::InvalidOperationStageTransition)
        ));
        store
            .advance_operation(
                key_id,
                KeyOperationStage::Planned,
                KeyOperationStage::SecureCreated,
                timestamp(1),
            )
            .expect("secure created");
        let interrupted = store
            .incomplete_operations(vault_id)
            .expect("incomplete operations");
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].stage(), KeyOperationStage::SecureCreated);
        assert_eq!(
            store.status().expect("status").incomplete_operation_count,
            1
        );
    }

    #[test]
    fn insert_and_state_cas_preserve_domain_invariants() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let provisioning = metadata(vault_id, key_id);
        store.insert_provisioning(&provisioning).expect("insert");
        assert!(matches!(
            store.insert_provisioning(&provisioning),
            Err(KeyMetadataStoreError::KeyAlreadyExists(id)) if id == key_id
        ));
        assert_eq!(store.get(key_id).expect("get"), Some(provisioning));
        assert!(matches!(
            store.compare_and_swap_state(vault_id, key_id, 7, KeyState::Lost, timestamp(1)),
            Err(KeyMetadataStoreError::MetadataRevisionConflict { actual: 1, .. })
        ));
        let lost = store
            .compare_and_swap_state(vault_id, key_id, 1, KeyState::Lost, timestamp(1))
            .expect("lost");
        assert_eq!(lost.state(), KeyState::Lost);
        assert_eq!(lost.revision(), 2);
    }

    #[test]
    fn activation_and_rotation_publish_metadata_and_pointer_atomically() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let first_key = KeyId::generate();
        store
            .insert_provisioning(&metadata(vault_id, first_key))
            .expect("first insert");
        let first = store
            .activate_and_compare_swap_pointer(vault_id, first_key, 1, None, timestamp(1))
            .expect("first publish");
        assert_eq!(first.generation(), 1);
        assert!(matches!(
            store.compare_and_swap_state(
                vault_id,
                first_key,
                2,
                KeyState::Retiring,
                timestamp(2)
            ),
            Err(KeyMetadataStoreError::ActivePointerStillReferencesKey(id)) if id == first_key
        ));

        let next_key = KeyId::generate();
        store
            .insert_provisioning(&metadata(vault_id, next_key))
            .expect("next insert");
        assert!(matches!(
            store.activate_and_compare_swap_pointer(vault_id, next_key, 1, None, timestamp(2)),
            Err(KeyMetadataStoreError::PointerGenerationConflict {
                expected: None,
                actual: Some(1)
            })
        ));
        assert_eq!(
            store
                .get(next_key)
                .expect("next metadata")
                .expect("present")
                .state(),
            KeyState::Provisioning
        );
        let second = store
            .activate_and_compare_swap_pointer(vault_id, next_key, 1, Some(1), timestamp(2))
            .expect("rotation publish");
        assert_eq!(second.key_id(), next_key);
        assert_eq!(second.generation(), 2);
        let retiring = store
            .compare_and_swap_state(vault_id, first_key, 2, KeyState::Retiring, timestamp(3))
            .expect("old key can retire after pointer moved");
        assert_eq!(retiring.state(), KeyState::Retiring);
        assert_eq!(
            store
                .active_pointer(vault_id, KeyPurpose::ProtectedIndex)
                .expect("pointer"),
            Some(second)
        );
    }

    #[test]
    fn concurrent_rotation_allows_only_one_pointer_cas() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let current_key = KeyId::generate();
        store
            .insert_provisioning(&metadata(vault_id, current_key))
            .expect("current insert");
        store
            .activate_and_compare_swap_pointer(vault_id, current_key, 1, None, timestamp(1))
            .expect("current publish");

        let candidates = [KeyId::generate(), KeyId::generate()];
        for key_id in candidates {
            store
                .insert_provisioning(&metadata(vault_id, key_id))
                .expect("candidate insert");
        }
        let stores = [
            KeyMetadataStore::open(root.path()).expect("first concurrent store"),
            KeyMetadataStore::open(root.path()).expect("second concurrent store"),
        ];
        let handles = candidates.into_iter().zip(stores).map(|(key_id, store)| {
            thread::spawn(move || {
                store.activate_and_compare_swap_pointer(vault_id, key_id, 1, Some(1), timestamp(2))
            })
        });
        let results = handles
            .map(|handle| handle.join().expect("thread"))
            .collect::<Vec<_>>();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(
                    result,
                    Err(KeyMetadataStoreError::PointerGenerationConflict { .. })
                ))
                .count(),
            1
        );
    }

    #[test]
    fn existing_wrong_schema_fails_closed_without_replacement() {
        let root = TempDir::new().expect("tempdir");
        let path = root.path().join("key-metadata.sqlite");
        let connection = Connection::open(&path).expect("connection");
        connection
            .execute_batch("PRAGMA user_version = 99; CREATE TABLE preserved(value TEXT);")
            .expect("wrong schema");
        drop(connection);

        assert!(matches!(
            KeyMetadataStore::open(root.path()),
            Err(KeyMetadataStoreError::UnsupportedSchemaVersion(99))
        ));
        let connection = Connection::open(path).expect("reopen");
        let preserved: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='preserved'",
                [],
                |row| row.get(0),
            )
            .expect("preserved query");
        assert_eq!(preserved, 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_database() {
        use std::os::unix::fs::symlink;

        let root = TempDir::new().expect("tempdir");
        let target = root.path().join("target.sqlite");
        fs::write(&target, []).expect("target");
        symlink(&target, root.path().join("key-metadata.sqlite")).expect("symlink");
        assert!(matches!(
            KeyMetadataStore::open(root.path()),
            Err(KeyMetadataStoreError::SymlinkNotAllowed(_))
        ));
    }
}
