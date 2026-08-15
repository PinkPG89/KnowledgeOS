use crate::{
    application::{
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

/// Secret material을 포함하지 않는 immutable key-operation audit event입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyOperationAuditEvent {
    sequence: u64,
    target_key_id: KeyId,
    purpose: KeyPurpose,
    action: KeyProvisioningAction,
    stage: KeyOperationStage,
    outcome: KeyOperationOutcome,
    origin: KeyOperationAuditOrigin,
    occurred_at: Timestamp,
}

impl KeyOperationAuditEvent {
    #[allow(clippy::too_many_arguments, reason = "hydrates one strict audit row")]
    #[must_use]
    pub const fn new(
        sequence: u64,
        target_key_id: KeyId,
        purpose: KeyPurpose,
        action: KeyProvisioningAction,
        stage: KeyOperationStage,
        outcome: KeyOperationOutcome,
        origin: KeyOperationAuditOrigin,
        occurred_at: Timestamp,
    ) -> Self {
        Self {
            sequence,
            target_key_id,
            purpose,
            action,
            stage,
            outcome,
            origin,
            occurred_at,
        }
    }

    #[must_use]
    pub const fn sequence(self) -> u64 {
        self.sequence
    }
    #[must_use]
    pub const fn target_key_id(self) -> KeyId {
        self.target_key_id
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
    pub const fn stage(self) -> KeyOperationStage {
        self.stage
    }
    #[must_use]
    pub const fn outcome(self) -> KeyOperationOutcome {
        self.outcome
    }
    #[must_use]
    pub const fn origin(self) -> KeyOperationAuditOrigin {
        self.origin
    }
    #[must_use]
    pub const fn occurred_at(self) -> Timestamp {
        self.occurred_at
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyOperationAuditOrigin {
    Recorded,
    MigrationSnapshot,
}

impl KeyOperationAuditOrigin {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::MigrationSnapshot => "migration_snapshot",
        }
    }

    #[must_use]
    pub fn parse_stored(raw: &str) -> Option<Self> {
        match raw {
            "recorded" => Some(Self::Recorded),
            "migration_snapshot" => Some(Self::MigrationSnapshot),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyOperationAuditPage {
    events: Vec<KeyOperationAuditEvent>,
    next_cursor: Option<u64>,
}

impl KeyOperationAuditPage {
    #[must_use]
    pub fn new(events: Vec<KeyOperationAuditEvent>, next_cursor: Option<u64>) -> Self {
        Self {
            events,
            next_cursor,
        }
    }

    #[must_use]
    pub fn events(&self) -> &[KeyOperationAuditEvent] {
        &self.events
    }
    #[must_use]
    pub const fn next_cursor(&self) -> Option<u64> {
        self.next_cursor
    }
}

pub trait KeyOperationAuditRepository {
    type Error;

    /// Newest-first immutable event page를 반환합니다.
    ///
    /// # Errors
    ///
    /// Stored row가 손상됐거나 snapshot read가 실패하면 repository 오류를 반환합니다.
    fn terminal_audit_page(
        &self,
        vault_id: VaultId,
        before_sequence: Option<u64>,
        limit: usize,
    ) -> Result<KeyOperationAuditPage, Self::Error>;
}
