use std::path::Path;

use rusqlite::{Connection, Transaction};

use crate::{
    application::{
        key_operation_journal::{
            KeyOperationJournal, KeyOperationOutcome, KeyOperationRecord, KeyOperationStage,
        },
        key_provisioning_approval::KeyProvisioningAction,
    },
    domain::{
        key_lifecycle::KeyPurpose,
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    },
};

use super::{
    KeyMetadataStore, KeyMetadataStoreError, audit::append_terminal_audit_event, database_error,
    invalid_identity,
};

pub(super) const RECENT_TERMINAL_OPERATION_LIMIT: usize = 32;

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

const fn operation_action_name(action: KeyProvisioningAction) -> &'static str {
    match action {
        KeyProvisioningAction::Provision => "provision",
        KeyProvisioningAction::Rotate => "rotate",
    }
}

pub(super) fn advance_journal_in_transaction(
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

pub(super) fn required_incomplete_operation(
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

pub(super) fn finish_journal_in_transaction(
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

pub(super) fn load_incomplete_operations(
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

pub(super) fn load_recent_terminal_operations(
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
