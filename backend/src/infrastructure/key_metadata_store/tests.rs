#[cfg(unix)]
use std::fs;
use std::thread;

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
