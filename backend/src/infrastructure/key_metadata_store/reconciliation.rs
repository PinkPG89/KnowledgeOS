use std::path::Path;

use rusqlite::Transaction;

use crate::{
    application::{
        key_operation_journal::{KeyOperationOutcome, KeyOperationRecord, KeyOperationStage},
        key_operation_reconciliation::{
            CommittedOperationRepair, KeyOperationReconciliationRepository, ResumedOperationRepair,
        },
        key_provisioning_approval::KeyProvisioningAction,
    },
    domain::{
        key_lifecycle::{KeyMetadata, KeyState},
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    },
};

use super::{
    KeyMetadataStore, KeyMetadataStoreError, activate_pointer_in_transaction,
    audit::append_terminal_audit_event,
    ensure_vault, immediate_transaction, insert_metadata,
    journal::{
        advance_journal_in_transaction, finish_journal_in_transaction, load_incomplete_operations,
        required_incomplete_operation,
    },
    load_metadata, load_pointer, required_metadata, update_metadata,
};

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
