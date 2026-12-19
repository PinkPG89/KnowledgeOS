use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction};

use super::{KeyMetadataStore, KeyMetadataStoreError, database_error, immediate_transaction};

pub(super) const SCHEMA_VERSION: i32 = 5;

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

impl KeyMetadataStore {
    pub(super) fn initialize(&self, existed: bool) -> Result<(), KeyMetadataStoreError> {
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
}

pub(super) fn verify_schema(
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

pub(super) fn count_rows(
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
        .query_row(sql, [], |row| {
            let count: i64 = row.get(0)?;
            u64::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, count))
        })
        .map_err(|source| database_error(database_path, source))
}

pub(super) fn schema_version(
    connection: &Connection,
    database_path: &Path,
) -> Result<i32, KeyMetadataStoreError> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|source| database_error(database_path, source))
}
