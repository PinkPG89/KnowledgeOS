use crate::{
    application::key_provisioning_approval::KeyProvisioningAction,
    domain::{
        key_lifecycle::KeyPurpose,
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    },
};

/// Secure store 외부 효과 전에 durable하게 기록되는 non-secret operation입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyOperationRecord {
    target_key_id: KeyId,
    vault_id: VaultId,
    purpose: KeyPurpose,
    action: KeyProvisioningAction,
    previous_key_id: Option<KeyId>,
    stage: KeyOperationStage,
    outcome: Option<KeyOperationOutcome>,
    started_at: Timestamp,
    updated_at: Timestamp,
}

impl KeyOperationRecord {
    #[must_use]
    pub const fn planned(
        target_key_id: KeyId,
        vault_id: VaultId,
        purpose: KeyPurpose,
        action: KeyProvisioningAction,
        previous_key_id: Option<KeyId>,
        started_at: Timestamp,
    ) -> Self {
        Self {
            target_key_id,
            vault_id,
            purpose,
            action,
            previous_key_id,
            stage: KeyOperationStage::Planned,
            outcome: None,
            started_at,
            updated_at: started_at,
        }
    }

    #[must_use]
    pub const fn target_key_id(self) -> KeyId {
        self.target_key_id
    }

    #[must_use]
    pub const fn vault_id(self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn purpose(self) -> KeyPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn action(self) -> KeyProvisioningAction {
        self.action
    }

    #[must_use]
    pub const fn previous_key_id(self) -> Option<KeyId> {
        self.previous_key_id
    }

    #[must_use]
    pub const fn stage(self) -> KeyOperationStage {
        self.stage
    }

    #[must_use]
    pub const fn outcome(self) -> Option<KeyOperationOutcome> {
        self.outcome
    }

    #[must_use]
    pub const fn started_at(self) -> Timestamp {
        self.started_at
    }

    #[must_use]
    pub const fn updated_at(self) -> Timestamp {
        self.updated_at
    }

    /// Stored fields를 검증해 record를 복원합니다.
    ///
    /// # Errors
    ///
    /// timestamp가 역행하면 손상으로 거부합니다.
    #[allow(clippy::too_many_arguments, reason = "hydrates one strict SQLite row")]
    pub fn try_from_stored(
        target_key_id: KeyId,
        vault_id: VaultId,
        purpose: KeyPurpose,
        action: KeyProvisioningAction,
        previous_key_id: Option<KeyId>,
        stage: KeyOperationStage,
        outcome: Option<KeyOperationOutcome>,
        started_at: Timestamp,
        updated_at: Timestamp,
    ) -> Result<Self, KeyOperationJournalInvariantError> {
        if updated_at < started_at {
            return Err(KeyOperationJournalInvariantError::TimestampMovedBackwards);
        }
        if action == KeyProvisioningAction::Provision && previous_key_id.is_some() {
            return Err(KeyOperationJournalInvariantError::UnexpectedPreviousKey);
        }
        if action == KeyProvisioningAction::Rotate && previous_key_id.is_none() {
            return Err(KeyOperationJournalInvariantError::PreviousKeyRequired);
        }
        if previous_key_id == Some(target_key_id) {
            return Err(KeyOperationJournalInvariantError::PreviousKeyMatchesTarget);
        }
        if (stage == KeyOperationStage::Completed)
            != (outcome == Some(KeyOperationOutcome::Succeeded))
        {
            return Err(KeyOperationJournalInvariantError::InvalidTerminalOutcome);
        }
        Ok(Self {
            target_key_id,
            vault_id,
            purpose,
            action,
            previous_key_id,
            stage,
            outcome,
            started_at,
            updated_at,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyOperationOutcome {
    Succeeded,
    AbandonedPresent,
    AbandonedMissing,
    AbandonedCleaned,
}

impl KeyOperationOutcome {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::AbandonedPresent => "abandoned_present",
            Self::AbandonedMissing => "abandoned_missing",
            Self::AbandonedCleaned => "abandoned_cleaned",
        }
    }

    #[must_use]
    pub fn parse_stored(raw: &str) -> Option<Self> {
        match raw {
            "succeeded" => Some(Self::Succeeded),
            "abandoned_present" => Some(Self::AbandonedPresent),
            "abandoned_missing" => Some(Self::AbandonedMissing),
            "abandoned_cleaned" => Some(Self::AbandonedCleaned),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum KeyOperationStage {
    Planned,
    SecureCreated,
    Verified,
    MetadataInserted,
    ActivePublished,
    Completed,
}

impl KeyOperationStage {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::SecureCreated => "secure_created",
            Self::Verified => "verified",
            Self::MetadataInserted => "metadata_inserted",
            Self::ActivePublished => "active_published",
            Self::Completed => "completed",
        }
    }

    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self {
            Self::Planned => Some(Self::SecureCreated),
            Self::SecureCreated => Some(Self::Verified),
            Self::Verified => Some(Self::MetadataInserted),
            Self::MetadataInserted => Some(Self::ActivePublished),
            Self::ActivePublished => Some(Self::Completed),
            Self::Completed => None,
        }
    }

    #[must_use]
    pub fn parse_stored(raw: &str) -> Option<Self> {
        match raw {
            "planned" => Some(Self::Planned),
            "secure_created" => Some(Self::SecureCreated),
            "verified" => Some(Self::Verified),
            "metadata_inserted" => Some(Self::MetadataInserted),
            "active_published" => Some(Self::ActivePublished),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }
}

/// Lifecycle repository가 함께 구현해야 하는 durable journal port입니다.
pub trait KeyOperationJournal: super::key_lifecycle_service::KeyLifecycleRepository {
    /// # Errors
    ///
    /// 동일 target operation이 이미 있거나 durable insert가 실패하면 repository 오류를 반환합니다.
    fn begin_operation(&self, operation: &KeyOperationRecord) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// expected stage가 일치하지 않거나 durable update가 실패하면 repository 오류를 반환합니다.
    fn advance_operation(
        &self,
        target_key_id: KeyId,
        expected: KeyOperationStage,
        next: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// journal snapshot을 읽거나 stored invariant를 검증할 수 없으면 repository 오류를 반환합니다.
    fn incomplete_operations(
        &self,
        vault_id: VaultId,
    ) -> Result<Vec<KeyOperationRecord>, Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, thiserror::Error, PartialEq)]
pub enum KeyOperationJournalInvariantError {
    #[error("key operation journal timestamp moved backwards")]
    TimestampMovedBackwards,
    #[error("provision operation must not reference a previous key")]
    UnexpectedPreviousKey,
    #[error("rotation operation requires a previous key")]
    PreviousKeyRequired,
    #[error("rotation previous key must differ from its target key")]
    PreviousKeyMatchesTarget,
    #[error("key operation stage and terminal outcome are inconsistent")]
    InvalidTerminalOutcome,
}
