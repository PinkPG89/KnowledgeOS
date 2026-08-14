use super::key_operation_journal::{KeyOperationRecord, KeyOperationStage};
use super::key_provisioning_approval::KeyProvisioningAction;
use crate::domain::{
    key_lifecycle::{ActiveKeyPointer, KeyMetadata, KeyPurpose, KeyState},
    knowledge_object::identity::{KeyId, VaultId},
};

pub const SUPPORTED_KEY_PURPOSES: [KeyPurpose; 2] =
    [KeyPurpose::ProtectedIndex, KeyPurpose::VaultKeyEncryption];

/// Lifecycle status 조회에 필요한 read-only repository port입니다.
pub trait KeyLifecycleStatusRepository:
    super::key_lifecycle_service::KeyLifecycleRepository
{
    /// # Errors
    ///
    /// metadata/pointer snapshot을 일관되게 읽거나 검증할 수 없으면 repository 오류를 반환합니다.
    fn lifecycle_status(&self, vault_id: VaultId) -> Result<KeyLifecycleStatus, Self::Error>;
}

/// Active Vault의 purpose별 non-secret lifecycle snapshot입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyLifecycleStatus {
    vault_id: VaultId,
    purposes: Vec<KeyPurposeStatus>,
    interrupted_operations: Vec<InterruptedKeyOperation>,
    recent_terminal_operations: Vec<KeyOperationRecord>,
    secure_cleanup_required: bool,
}

impl KeyLifecycleStatus {
    #[must_use]
    pub fn from_records(
        vault_id: VaultId,
        metadata: &[KeyMetadata],
        active_pointers: &[ActiveKeyPointer],
        operations: &[KeyOperationRecord],
        recent_terminal_operations: &[KeyOperationRecord],
        secure_cleanup_required: bool,
    ) -> Self {
        let purposes = SUPPORTED_KEY_PURPOSES
            .into_iter()
            .map(|purpose| {
                let active_pointer = active_pointers
                    .iter()
                    .find(|pointer| pointer.purpose() == purpose)
                    .cloned();
                let review_items = metadata
                    .iter()
                    .filter(|record| record.purpose() == purpose)
                    .filter_map(|record| {
                        review_reason(record, active_pointer.as_ref()).map(|reason| {
                            KeyLifecycleReviewItem {
                                key_id: record.key_id(),
                                state: record.state(),
                                reason,
                            }
                        })
                    })
                    .collect::<Vec<_>>();
                let retiring_keys = metadata
                    .iter()
                    .filter(|record| {
                        record.purpose() == purpose && record.state() == KeyState::Retiring
                    })
                    .map(KeyMetadata::key_id)
                    .collect();
                let readiness = if review_items.is_empty() {
                    if active_pointer.is_some() {
                        KeyPurposeReadiness::Ready
                    } else {
                        KeyPurposeReadiness::Uninitialized
                    }
                } else {
                    KeyPurposeReadiness::ReviewRequired
                };
                KeyPurposeStatus {
                    purpose,
                    readiness,
                    active_pointer,
                    review_items,
                    retiring_keys,
                }
            })
            .collect();
        let interrupted_operations = operations
            .iter()
            .map(|operation| InterruptedKeyOperation {
                target_key_id: operation.target_key_id(),
                purpose: operation.purpose(),
                action: operation.action(),
                previous_key_id: operation.previous_key_id(),
                last_durable_stage: operation.stage(),
                observation: operation_observation(operation, metadata, active_pointers),
                started_at: operation.started_at(),
                updated_at: operation.updated_at(),
            })
            .collect();
        Self {
            vault_id,
            purposes,
            interrupted_operations,
            recent_terminal_operations: recent_terminal_operations.to_vec(),
            secure_cleanup_required,
        }
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub fn purposes(&self) -> &[KeyPurposeStatus] {
        &self.purposes
    }

    #[must_use]
    pub fn review_required(&self) -> bool {
        !self.interrupted_operations.is_empty()
            || self
                .purposes
                .iter()
                .any(|status| status.readiness == KeyPurposeReadiness::ReviewRequired)
    }

    #[must_use]
    pub fn interrupted_operations(&self) -> &[InterruptedKeyOperation] {
        &self.interrupted_operations
    }

    #[must_use]
    pub fn recent_terminal_operations(&self) -> &[KeyOperationRecord] {
        &self.recent_terminal_operations
    }

    #[must_use]
    pub const fn secure_cleanup_required(&self) -> bool {
        self.secure_cleanup_required
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InterruptedKeyOperation {
    target_key_id: KeyId,
    purpose: KeyPurpose,
    action: KeyProvisioningAction,
    previous_key_id: Option<KeyId>,
    last_durable_stage: KeyOperationStage,
    observation: InterruptedOperationObservation,
    started_at: crate::domain::knowledge_object::manifest::Timestamp,
    updated_at: crate::domain::knowledge_object::manifest::Timestamp,
}

impl InterruptedKeyOperation {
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
    pub const fn previous_key_id(self) -> Option<KeyId> {
        self.previous_key_id
    }
    #[must_use]
    pub const fn last_durable_stage(self) -> KeyOperationStage {
        self.last_durable_stage
    }
    #[must_use]
    pub const fn observation(self) -> InterruptedOperationObservation {
        self.observation
    }
    #[must_use]
    pub const fn started_at(self) -> crate::domain::knowledge_object::manifest::Timestamp {
        self.started_at
    }
    #[must_use]
    pub const fn updated_at(self) -> crate::domain::knowledge_object::manifest::Timestamp {
        self.updated_at
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InterruptedOperationObservation {
    SecureStateUnknown,
    PublishIncomplete,
    CommittedNeedsJournalRepair,
}

fn operation_observation(
    operation: &KeyOperationRecord,
    metadata: &[KeyMetadata],
    active_pointers: &[ActiveKeyPointer],
) -> InterruptedOperationObservation {
    if active_pointers
        .iter()
        .any(|pointer| pointer.key_id() == operation.target_key_id())
    {
        InterruptedOperationObservation::CommittedNeedsJournalRepair
    } else if metadata
        .iter()
        .any(|record| record.key_id() == operation.target_key_id())
    {
        InterruptedOperationObservation::PublishIncomplete
    } else {
        InterruptedOperationObservation::SecureStateUnknown
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyPurposeStatus {
    purpose: KeyPurpose,
    readiness: KeyPurposeReadiness,
    active_pointer: Option<ActiveKeyPointer>,
    review_items: Vec<KeyLifecycleReviewItem>,
    retiring_keys: Vec<KeyId>,
}

impl KeyPurposeStatus {
    #[must_use]
    pub const fn purpose(&self) -> KeyPurpose {
        self.purpose
    }

    #[must_use]
    pub const fn readiness(&self) -> KeyPurposeReadiness {
        self.readiness
    }

    #[must_use]
    pub const fn active_pointer(&self) -> Option<&ActiveKeyPointer> {
        self.active_pointer.as_ref()
    }

    #[must_use]
    pub fn review_items(&self) -> &[KeyLifecycleReviewItem] {
        &self.review_items
    }

    #[must_use]
    pub fn retiring_keys(&self) -> &[KeyId] {
        &self.retiring_keys
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyPurposeReadiness {
    Uninitialized,
    Ready,
    ReviewRequired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyLifecycleReviewItem {
    key_id: KeyId,
    state: KeyState,
    reason: KeyLifecycleReviewReason,
}

impl KeyLifecycleReviewItem {
    #[must_use]
    pub const fn key_id(self) -> KeyId {
        self.key_id
    }

    #[must_use]
    pub const fn state(self) -> KeyState {
        self.state
    }

    #[must_use]
    pub const fn reason(self) -> KeyLifecycleReviewReason {
        self.reason
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyLifecycleReviewReason {
    PublishIncomplete,
    RetirementTransitionIncomplete,
    KeyLost,
}

fn review_reason(
    metadata: &KeyMetadata,
    active_pointer: Option<&ActiveKeyPointer>,
) -> Option<KeyLifecycleReviewReason> {
    match metadata.state() {
        KeyState::Provisioning => Some(KeyLifecycleReviewReason::PublishIncomplete),
        KeyState::Active
            if active_pointer.is_none_or(|pointer| pointer.key_id() != metadata.key_id()) =>
        {
            Some(KeyLifecycleReviewReason::RetirementTransitionIncomplete)
        }
        KeyState::Lost => Some(KeyLifecycleReviewReason::KeyLost),
        KeyState::Active | KeyState::Retiring | KeyState::Retired => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InterruptedOperationObservation, KeyLifecycleReviewReason, KeyLifecycleStatus,
        KeyPurposeReadiness,
    };
    use crate::application::{
        key_operation_journal::{KeyOperationRecord, KeyOperationStage},
        key_provisioning_approval::KeyProvisioningAction,
    };
    use crate::domain::{
        key_lifecycle::{ActiveKeyPointer, KeyMetadata, KeyPurpose, KeyState},
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    };

    fn timestamp(second: u8) -> Timestamp {
        Timestamp::parse(&format!("2026-08-11T00:00:{second:02}Z")).expect("timestamp")
    }

    #[test]
    fn classifies_ready_uninitialized_and_review_required_purposes() {
        let vault_id = VaultId::generate();
        let active = KeyMetadata::provisioning(
            vault_id,
            KeyId::generate(),
            KeyPurpose::ProtectedIndex,
            timestamp(1),
        )
        .transitioned(KeyState::Active, timestamp(2))
        .expect("active");
        let pointer = ActiveKeyPointer::try_bind(&active, 1).expect("pointer");
        let orphan = KeyMetadata::provisioning(
            vault_id,
            KeyId::generate(),
            KeyPurpose::ProtectedIndex,
            timestamp(3),
        );
        let status = KeyLifecycleStatus::from_records(
            vault_id,
            &[active, orphan],
            &[pointer],
            &[],
            &[],
            false,
        );

        assert!(status.review_required());
        assert_eq!(
            status.purposes()[0].readiness(),
            KeyPurposeReadiness::ReviewRequired
        );
        assert_eq!(
            status.purposes()[0].review_items()[0].reason(),
            KeyLifecycleReviewReason::PublishIncomplete
        );
        assert_eq!(
            status.purposes()[1].readiness(),
            KeyPurposeReadiness::Uninitialized
        );
    }

    #[test]
    fn cross_checks_interrupted_operations_without_reading_secure_storage() {
        let vault_id = VaultId::generate();
        let unknown_key_id = KeyId::generate();
        let unpublished = KeyMetadata::provisioning(
            vault_id,
            KeyId::generate(),
            KeyPurpose::VaultKeyEncryption,
            timestamp(1),
        );
        let active = KeyMetadata::provisioning(
            vault_id,
            KeyId::generate(),
            KeyPurpose::ProtectedIndex,
            timestamp(1),
        )
        .transitioned(KeyState::Active, timestamp(2))
        .expect("active");
        let pointer = ActiveKeyPointer::try_bind(&active, 1).expect("pointer");
        let operations = [
            KeyOperationRecord::try_from_stored(
                unknown_key_id,
                vault_id,
                KeyPurpose::ProtectedIndex,
                KeyProvisioningAction::Provision,
                None,
                KeyOperationStage::SecureCreated,
                None,
                timestamp(1),
                timestamp(2),
            )
            .expect("unknown secure state"),
            KeyOperationRecord::try_from_stored(
                unpublished.key_id(),
                vault_id,
                KeyPurpose::VaultKeyEncryption,
                KeyProvisioningAction::Provision,
                None,
                KeyOperationStage::Verified,
                None,
                timestamp(1),
                timestamp(2),
            )
            .expect("unpublished"),
            KeyOperationRecord::try_from_stored(
                active.key_id(),
                vault_id,
                KeyPurpose::ProtectedIndex,
                KeyProvisioningAction::Provision,
                None,
                KeyOperationStage::ActivePublished,
                None,
                timestamp(1),
                timestamp(2),
            )
            .expect("committed"),
        ];
        let status = KeyLifecycleStatus::from_records(
            vault_id,
            &[active, unpublished],
            &[pointer],
            &operations,
            &[],
            false,
        );

        assert!(status.review_required());
        assert_eq!(
            status
                .interrupted_operations()
                .iter()
                .map(|operation| operation.observation())
                .collect::<Vec<_>>(),
            [
                InterruptedOperationObservation::SecureStateUnknown,
                InterruptedOperationObservation::PublishIncomplete,
                InterruptedOperationObservation::CommittedNeedsJournalRepair,
            ]
        );
    }
}
