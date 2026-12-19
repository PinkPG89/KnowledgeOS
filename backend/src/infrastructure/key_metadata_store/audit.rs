use std::path::Path;

use rusqlite::Transaction;

use crate::{
    application::{
        key_operation_audit::{
            KeyOperationAuditEvent, KeyOperationAuditOrigin, KeyOperationAuditPage,
            KeyOperationAuditRepository,
        },
        key_operation_journal::{KeyOperationOutcome, KeyOperationStage},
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
    KeyMetadataStore, KeyMetadataStoreError, database_error, invalid_identity, sql_counter,
};

const MAX_AUDIT_PAGE_SIZE: usize = 100;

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

pub(super) fn append_terminal_audit_event(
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
