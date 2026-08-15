use std::error::Error as StdError;

use thiserror::Error;

use super::{
    key_lifecycle_status::{InterruptedOperationObservation, KeyLifecycleStatusRepository},
    key_operation_journal::{KeyOperationOutcome, KeyOperationStage},
};
use crate::domain::knowledge_object::{
    identity::{KeyId, VaultId},
    manifest::Timestamp,
};

/// Exact locator read 결과입니다. Key material은 이 경계를 통과하지 않습니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecureKeyProbeResult {
    Present,
    Missing,
}

/// Secure store 전체 열거 없이 정확한 `(VaultId, KeyId)` 하나만 확인하는 port입니다.
pub trait ExactSecureKeyProbe {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// Secure store가 잠겼거나 결과를 신뢰할 수 없으면 unavailable 오류를 반환합니다.
    fn probe_exact_key(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<SecureKeyProbeResult, Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecureKeyDeleteResult {
    Deleted,
    AlreadyMissing,
}

/// Exact locator 하나만 삭제하고 삭제 후 부재를 검증하는 secure-store port입니다.
pub trait ExactSecureKeyDelete {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// Secure store가 잠겼거나 exact key의 삭제 후 부재를 검증할 수 없으면 실패합니다.
    fn delete_exact_key(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<SecureKeyDeleteResult, Self::Error>;
}

/// 이미 active pointer가 commit된 operation만 transaction으로 마감하는 repository port입니다.
pub trait KeyOperationReconciliationRepository: KeyLifecycleStatusRepository {
    /// Metadata와 active pointer가 없는 `abandoned_present` exact operation인지 확인합니다.
    ///
    /// # Errors
    ///
    /// Durable snapshot을 읽거나 invariant를 검증할 수 없으면 repository 오류를 반환합니다.
    fn abandoned_orphan_cleanup_eligible(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
    ) -> Result<bool, Self::Error>;

    /// Exact orphan의 정리 완료를 audit journal에 terminal outcome으로 남깁니다.
    ///
    /// # Errors
    ///
    /// CAS 조건이 달라졌거나 durable update가 실패하면 repository 오류를 반환합니다.
    fn mark_abandoned_orphan_cleaned(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// Journal/pointer가 예상 상태와 다르거나 rotation의 이전 metadata를 안전하게 전환할 수 없으면
    /// repository 오류를 반환합니다.
    fn complete_committed_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<CommittedOperationRepair, Self::Error>;

    /// # Errors
    ///
    /// Secure key가 present라고 확인된 operation의 metadata/pointer를 현재 상태에서 안전하게
    /// publish할 수 없으면 transaction 전체를 거부합니다.
    fn resume_unpublished_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        changed_at: Timestamp,
    ) -> Result<ResumedOperationRepair, Self::Error>;

    /// # Errors
    ///
    /// Metadata/pointer가 이미 존재하거나 journal CAS가 일치하지 않으면 abandon을 거부합니다.
    fn abandon_unpublished_operation(
        &self,
        vault_id: VaultId,
        target_key_id: KeyId,
        expected_stage: KeyOperationStage,
        outcome: KeyOperationOutcome,
        changed_at: Timestamp,
    ) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommittedOperationRepair {
    previous_key_moved_to_retiring: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResumedOperationRepair {
    generation: u64,
    previous_key_moved_to_retiring: bool,
}

impl ResumedOperationRepair {
    #[must_use]
    pub const fn new(generation: u64, previous_key_moved_to_retiring: bool) -> Self {
        Self {
            generation,
            previous_key_moved_to_retiring,
        }
    }

    #[must_use]
    pub const fn generation(self) -> u64 {
        self.generation
    }

    #[must_use]
    pub const fn previous_key_moved_to_retiring(self) -> bool {
        self.previous_key_moved_to_retiring
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyReconciliationAction {
    CompleteCommitted,
    Resume,
    Abandon,
    DeleteOrphan,
}

impl KeyReconciliationAction {
    #[must_use]
    pub const fn confirmation_verb(self) -> &'static str {
        match self {
            Self::CompleteCommitted => "RECONCILE",
            Self::Resume => "RESUME",
            Self::Abandon => "ABANDON",
            Self::DeleteOrphan => "DELETE-ORPHAN",
        }
    }
}

impl CommittedOperationRepair {
    #[must_use]
    pub const fn new(previous_key_moved_to_retiring: bool) -> Self {
        Self {
            previous_key_moved_to_retiring,
        }
    }

    #[must_use]
    pub const fn previous_key_moved_to_retiring(self) -> bool {
        self.previous_key_moved_to_retiring
    }
}

/// 사용자가 확인할 exact reconciliation 요청입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyReconciliationRequest {
    action: KeyReconciliationAction,
    vault_id: VaultId,
    target_key_id: KeyId,
}

impl KeyReconciliationRequest {
    #[must_use]
    pub const fn complete_committed(vault_id: VaultId, target_key_id: KeyId) -> Self {
        Self {
            action: KeyReconciliationAction::CompleteCommitted,
            vault_id,
            target_key_id,
        }
    }

    #[must_use]
    pub const fn resume(vault_id: VaultId, target_key_id: KeyId) -> Self {
        Self {
            action: KeyReconciliationAction::Resume,
            vault_id,
            target_key_id,
        }
    }

    #[must_use]
    pub const fn abandon(vault_id: VaultId, target_key_id: KeyId) -> Self {
        Self {
            action: KeyReconciliationAction::Abandon,
            vault_id,
            target_key_id,
        }
    }

    #[must_use]
    pub const fn delete_orphan(vault_id: VaultId, target_key_id: KeyId) -> Self {
        Self {
            action: KeyReconciliationAction::DeleteOrphan,
            vault_id,
            target_key_id,
        }
    }

    #[must_use]
    pub const fn action(self) -> KeyReconciliationAction {
        self.action
    }

    #[must_use]
    pub const fn vault_id(self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn target_key_id(self) -> KeyId {
        self.target_key_id
    }

    #[must_use]
    pub fn required_confirmation(self) -> String {
        format!(
            "{} {} {}",
            self.action.confirmation_verb(),
            self.vault_id,
            self.target_key_id
        )
    }

    /// Exact phrase를 single-use capability로 바꿉니다.
    ///
    /// # Errors
    ///
    /// 입력이 byte-for-byte 일치하지 않으면 거부합니다.
    pub fn confirm(
        self,
        supplied_confirmation: &str,
    ) -> Result<ExplicitKeyReconciliationApproval, KeyReconciliationApprovalError> {
        if supplied_confirmation != self.required_confirmation() {
            return Err(KeyReconciliationApprovalError::ConfirmationMismatch);
        }
        Ok(ExplicitKeyReconciliationApproval { request: self })
    }
}

/// 한 reconciliation 호출에서 소비되는 non-clone approval capability입니다.
#[derive(Eq, PartialEq)]
pub struct ExplicitKeyReconciliationApproval {
    request: KeyReconciliationRequest,
}

impl ExplicitKeyReconciliationApproval {
    #[must_use]
    pub const fn request(&self) -> KeyReconciliationRequest {
        self.request
    }

    const fn into_request(self) -> KeyReconciliationRequest {
        self.request
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum KeyReconciliationApprovalError {
    #[error("native key reconciliation confirmation did not match the required phrase")]
    ConfirmationMismatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyReconciliationReport {
    target_key_id: KeyId,
    observation: InterruptedOperationObservation,
    secure_key: SecureKeyProbeResult,
    outcome: KeyReconciliationOutcome,
}

impl KeyReconciliationReport {
    #[must_use]
    pub const fn target_key_id(self) -> KeyId {
        self.target_key_id
    }

    #[must_use]
    pub const fn observation(self) -> InterruptedOperationObservation {
        self.observation
    }

    #[must_use]
    pub const fn secure_key(self) -> SecureKeyProbeResult {
        self.secure_key
    }

    #[must_use]
    pub const fn outcome(self) -> KeyReconciliationOutcome {
        self.outcome
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyReconciliationOutcome {
    CommittedOperationCompleted {
        previous_key_moved_to_retiring: bool,
    },
    UnpublishedOperationResumed {
        generation: u64,
        previous_key_moved_to_retiring: bool,
    },
    OperationAbandoned {
        outcome: KeyOperationOutcome,
    },
    ReviewRequired(KeyReconciliationReviewReason),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OrphanKeyCleanupReport {
    target_key_id: KeyId,
    delete_result: SecureKeyDeleteResult,
}

impl OrphanKeyCleanupReport {
    #[must_use]
    pub const fn target_key_id(self) -> KeyId {
        self.target_key_id
    }

    #[must_use]
    pub const fn delete_result(self) -> SecureKeyDeleteResult {
        self.delete_result
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyReconciliationReviewReason {
    SecureKeyMissing,
    RequestedActionNotAllowed,
}

#[derive(Clone)]
pub struct KeyOperationReconciliationService<R, S> {
    repository: R,
    secure_probe: S,
}

impl<R, S> KeyOperationReconciliationService<R, S> {
    #[must_use]
    pub const fn new(repository: R, secure_probe: S) -> Self {
        Self {
            repository,
            secure_probe,
        }
    }
}

impl<R, S> KeyOperationReconciliationService<R, S>
where
    R: KeyOperationReconciliationRepository,
    S: ExactSecureKeyProbe,
{
    /// Exact key를 probe하고 이미 commit된 operation만 안전하게 마감합니다.
    ///
    /// # Errors
    ///
    /// Target operation이 없거나 status/probe/transaction 검증이 실패하면 mutation 없이 오류를
    /// 반환합니다.
    pub fn reconcile(
        &self,
        approval: ExplicitKeyReconciliationApproval,
        changed_at: Timestamp,
    ) -> Result<KeyReconciliationReport, KeyOperationReconciliationError<R::Error, S::Error>> {
        let request = approval.into_request();
        let status = self
            .repository
            .lifecycle_status(request.vault_id())
            .map_err(KeyOperationReconciliationError::RepositoryRead)?;
        let operation = status
            .interrupted_operations()
            .iter()
            .find(|operation| operation.target_key_id() == request.target_key_id())
            .copied()
            .ok_or(KeyOperationReconciliationError::OperationNotFound(
                request.target_key_id(),
            ))?;
        let secure_key = self
            .secure_probe
            .probe_exact_key(request.vault_id(), request.target_key_id())
            .map_err(KeyOperationReconciliationError::SecureProbe)?;
        let observation = operation.observation();
        let outcome = match (request.action(), secure_key, observation) {
            (
                KeyReconciliationAction::CompleteCommitted,
                SecureKeyProbeResult::Present,
                InterruptedOperationObservation::CommittedNeedsJournalRepair,
            ) => {
                let repair = self
                    .repository
                    .complete_committed_operation(
                        request.vault_id(),
                        request.target_key_id(),
                        operation.last_durable_stage(),
                        changed_at,
                    )
                    .map_err(KeyOperationReconciliationError::RepositoryWrite)?;
                KeyReconciliationOutcome::CommittedOperationCompleted {
                    previous_key_moved_to_retiring: repair.previous_key_moved_to_retiring(),
                }
            }
            (
                KeyReconciliationAction::Resume,
                SecureKeyProbeResult::Present,
                InterruptedOperationObservation::SecureStateUnknown
                | InterruptedOperationObservation::PublishIncomplete,
            ) => {
                let repair = self
                    .repository
                    .resume_unpublished_operation(
                        request.vault_id(),
                        request.target_key_id(),
                        operation.last_durable_stage(),
                        changed_at,
                    )
                    .map_err(KeyOperationReconciliationError::RepositoryWrite)?;
                KeyReconciliationOutcome::UnpublishedOperationResumed {
                    generation: repair.generation(),
                    previous_key_moved_to_retiring: repair.previous_key_moved_to_retiring(),
                }
            }
            (
                KeyReconciliationAction::Abandon,
                secure_key,
                InterruptedOperationObservation::SecureStateUnknown,
            ) => {
                let terminal_outcome = match secure_key {
                    SecureKeyProbeResult::Present => KeyOperationOutcome::AbandonedPresent,
                    SecureKeyProbeResult::Missing => KeyOperationOutcome::AbandonedMissing,
                };
                self.repository
                    .abandon_unpublished_operation(
                        request.vault_id(),
                        request.target_key_id(),
                        operation.last_durable_stage(),
                        terminal_outcome,
                        changed_at,
                    )
                    .map_err(KeyOperationReconciliationError::RepositoryWrite)?;
                KeyReconciliationOutcome::OperationAbandoned {
                    outcome: terminal_outcome,
                }
            }
            (_, SecureKeyProbeResult::Missing, _) => KeyReconciliationOutcome::ReviewRequired(
                KeyReconciliationReviewReason::SecureKeyMissing,
            ),
            _ => KeyReconciliationOutcome::ReviewRequired(
                KeyReconciliationReviewReason::RequestedActionNotAllowed,
            ),
        };
        Ok(KeyReconciliationReport {
            target_key_id: request.target_key_id(),
            observation,
            secure_key,
            outcome,
        })
    }
}

impl<R, S> KeyOperationReconciliationService<R, S>
where
    R: KeyOperationReconciliationRepository,
    S: ExactSecureKeyDelete,
{
    /// 승인된 `abandoned_present` exact orphan만 삭제하고 audit outcome을 전이합니다.
    ///
    /// Secure delete 후 process가 중단되면 journal은 그대로 남고, 재시도 시 `AlreadyMissing`으로
    /// 수렴합니다.
    ///
    /// # Errors
    ///
    /// 대상이 orphan cleanup invariant를 만족하지 않거나 delete/audit write가 실패하면 오류를
    /// 반환합니다.
    pub fn cleanup_orphan(
        &self,
        approval: ExplicitKeyReconciliationApproval,
        changed_at: Timestamp,
    ) -> Result<OrphanKeyCleanupReport, KeyOperationReconciliationError<R::Error, S::Error>> {
        let request = approval.into_request();
        if request.action() != KeyReconciliationAction::DeleteOrphan
            || !self
                .repository
                .abandoned_orphan_cleanup_eligible(request.vault_id(), request.target_key_id())
                .map_err(KeyOperationReconciliationError::RepositoryRead)?
        {
            return Err(KeyOperationReconciliationError::OrphanCleanupNotAllowed(
                request.target_key_id(),
            ));
        }
        let delete_result = self
            .secure_probe
            .delete_exact_key(request.vault_id(), request.target_key_id())
            .map_err(KeyOperationReconciliationError::SecureDelete)?;
        self.repository
            .mark_abandoned_orphan_cleaned(request.vault_id(), request.target_key_id(), changed_at)
            .map_err(KeyOperationReconciliationError::RepositoryWrite)?;
        Ok(OrphanKeyCleanupReport {
            target_key_id: request.target_key_id(),
            delete_result,
        })
    }
}

#[derive(Debug, Error)]
pub enum KeyOperationReconciliationError<R, S>
where
    R: StdError + 'static,
    S: StdError + 'static,
{
    #[error("interrupted key operation was not found: {0}")]
    OperationNotFound(KeyId),
    #[error("abandoned secure-key orphan cleanup was not allowed: {0}")]
    OrphanCleanupNotAllowed(KeyId),
    #[error("key reconciliation status read failed")]
    RepositoryRead(#[source] R),
    #[error("exact secure key probe failed")]
    SecureProbe(#[source] S),
    #[error("exact secure key deletion failed")]
    SecureDelete(#[source] S),
    #[error("committed key operation repair failed")]
    RepositoryWrite(#[source] R),
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use tempfile::TempDir;

    use super::{
        ExactSecureKeyDelete, ExactSecureKeyProbe, KeyOperationReconciliationService,
        KeyReconciliationApprovalError, KeyReconciliationOutcome, KeyReconciliationRequest,
        SecureKeyDeleteResult, SecureKeyProbeResult,
    };
    use crate::{
        application::{
            key_operation_audit::KeyOperationAuditRepository,
            key_operation_journal::{
                KeyOperationJournal, KeyOperationOutcome, KeyOperationRecord, KeyOperationStage,
            },
            key_provisioning_approval::KeyProvisioningAction,
        },
        domain::{
            key_lifecycle::{KeyMetadata, KeyPurpose, KeyState},
            knowledge_object::{
                identity::{KeyId, VaultId},
                manifest::Timestamp,
            },
        },
        infrastructure::key_metadata_store::KeyMetadataStore,
    };

    #[derive(Clone, Copy)]
    struct FixedProbe(SecureKeyProbeResult);

    impl ExactSecureKeyProbe for FixedProbe {
        type Error = Infallible;

        fn probe_exact_key(
            &self,
            _vault_id: VaultId,
            _key_id: KeyId,
        ) -> Result<SecureKeyProbeResult, Self::Error> {
            Ok(self.0)
        }
    }

    #[derive(Clone, Copy)]
    struct FixedDelete(SecureKeyDeleteResult);

    impl ExactSecureKeyDelete for FixedDelete {
        type Error = Infallible;

        fn delete_exact_key(
            &self,
            _vault_id: VaultId,
            _key_id: KeyId,
        ) -> Result<SecureKeyDeleteResult, Self::Error> {
            Ok(self.0)
        }
    }

    fn timestamp(second: u8) -> Timestamp {
        Timestamp::parse(&format!("2026-08-13T00:00:{second:02}Z")).expect("timestamp")
    }

    fn committed_provision(store: &KeyMetadataStore, vault_id: VaultId, key_id: KeyId) {
        let operation = KeyOperationRecord::planned(
            key_id,
            vault_id,
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Provision,
            None,
            timestamp(1),
        );
        store.begin_operation(&operation).expect("begin");
        store
            .advance_operation(
                key_id,
                KeyOperationStage::Planned,
                KeyOperationStage::SecureCreated,
                timestamp(1),
            )
            .expect("secure created");
        store
            .advance_operation(
                key_id,
                KeyOperationStage::SecureCreated,
                KeyOperationStage::Verified,
                timestamp(1),
            )
            .expect("verified");
        let metadata =
            KeyMetadata::provisioning(vault_id, key_id, KeyPurpose::ProtectedIndex, timestamp(1));
        store.insert_provisioning(&metadata).expect("metadata");
        store
            .advance_operation(
                key_id,
                KeyOperationStage::Verified,
                KeyOperationStage::MetadataInserted,
                timestamp(1),
            )
            .expect("metadata inserted");
        store
            .activate_and_compare_swap_pointer(vault_id, key_id, 1, None, timestamp(2))
            .expect("pointer committed");
    }

    #[test]
    fn approval_is_bound_to_exact_vault_and_key() {
        let request =
            KeyReconciliationRequest::complete_committed(VaultId::generate(), KeyId::generate());
        let phrase = request.required_confirmation();
        assert!(request.confirm(&phrase).is_ok());
        assert!(matches!(
            request.confirm(&phrase.to_lowercase()),
            Err(KeyReconciliationApprovalError::ConfirmationMismatch)
        ));

        let cleanup =
            KeyReconciliationRequest::delete_orphan(VaultId::generate(), KeyId::generate());
        assert_eq!(
            cleanup.required_confirmation(),
            format!(
                "DELETE-ORPHAN {} {}",
                cleanup.vault_id(),
                cleanup.target_key_id()
            )
        );
    }

    #[test]
    fn present_committed_operation_is_completed_but_missing_key_is_not_mutated() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        committed_provision(&store, vault_id, key_id);

        let missing_service = KeyOperationReconciliationService::new(
            store.clone(),
            FixedProbe(SecureKeyProbeResult::Missing),
        );
        let request = KeyReconciliationRequest::complete_committed(vault_id, key_id);
        let report = missing_service
            .reconcile(
                request
                    .confirm(&request.required_confirmation())
                    .expect("approval"),
                timestamp(3),
            )
            .expect("missing report");
        assert!(matches!(
            report.outcome(),
            KeyReconciliationOutcome::ReviewRequired(_)
        ));
        assert_eq!(
            store
                .incomplete_operations(vault_id)
                .expect("still incomplete")
                .len(),
            1
        );

        let present_service = KeyOperationReconciliationService::new(
            store.clone(),
            FixedProbe(SecureKeyProbeResult::Present),
        );
        let request = KeyReconciliationRequest::complete_committed(vault_id, key_id);
        let report = present_service
            .reconcile(
                request
                    .confirm(&request.required_confirmation())
                    .expect("approval"),
                timestamp(3),
            )
            .expect("reconciled");
        assert_eq!(
            report.outcome(),
            KeyReconciliationOutcome::CommittedOperationCompleted {
                previous_key_moved_to_retiring: false,
            }
        );
        assert!(
            store
                .incomplete_operations(vault_id)
                .expect("completed")
                .is_empty()
        );
    }

    #[test]
    fn committed_rotation_moves_previous_key_to_retiring_atomically() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let previous_key_id = KeyId::generate();
        let previous = KeyMetadata::provisioning(
            vault_id,
            previous_key_id,
            KeyPurpose::ProtectedIndex,
            timestamp(1),
        );
        store.insert_provisioning(&previous).expect("previous");
        store
            .activate_and_compare_swap_pointer(vault_id, previous_key_id, 1, None, timestamp(2))
            .expect("previous pointer");

        let target_key_id = KeyId::generate();
        let operation = KeyOperationRecord::planned(
            target_key_id,
            vault_id,
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Rotate,
            Some(previous_key_id),
            timestamp(3),
        );
        store.begin_operation(&operation).expect("begin");
        for (expected, next) in [
            (KeyOperationStage::Planned, KeyOperationStage::SecureCreated),
            (
                KeyOperationStage::SecureCreated,
                KeyOperationStage::Verified,
            ),
        ] {
            store
                .advance_operation(target_key_id, expected, next, timestamp(3))
                .expect("advance");
        }
        let target = KeyMetadata::provisioning(
            vault_id,
            target_key_id,
            KeyPurpose::ProtectedIndex,
            timestamp(3),
        );
        store.insert_provisioning(&target).expect("target");
        store
            .advance_operation(
                target_key_id,
                KeyOperationStage::Verified,
                KeyOperationStage::MetadataInserted,
                timestamp(3),
            )
            .expect("metadata stage");
        store
            .activate_and_compare_swap_pointer(vault_id, target_key_id, 1, Some(1), timestamp(4))
            .expect("rotation committed");

        let service = KeyOperationReconciliationService::new(
            store.clone(),
            FixedProbe(SecureKeyProbeResult::Present),
        );
        let request = KeyReconciliationRequest::complete_committed(vault_id, target_key_id);
        let report = service
            .reconcile(
                request
                    .confirm(&request.required_confirmation())
                    .expect("approval"),
                timestamp(5),
            )
            .expect("reconciled");
        assert_eq!(
            report.outcome(),
            KeyReconciliationOutcome::CommittedOperationCompleted {
                previous_key_moved_to_retiring: true,
            }
        );
        assert_eq!(
            store
                .get(previous_key_id)
                .expect("previous get")
                .expect("previous metadata")
                .state(),
            KeyState::Retiring
        );
        assert!(
            store
                .incomplete_operations(vault_id)
                .expect("completed")
                .is_empty()
        );
    }

    #[test]
    fn present_uncommitted_operation_can_resume_to_active() {
        let root = TempDir::new().expect("tempdir");
        let store = KeyMetadataStore::open(root.path()).expect("store");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let operation = KeyOperationRecord::planned(
            key_id,
            vault_id,
            KeyPurpose::VaultKeyEncryption,
            KeyProvisioningAction::Provision,
            None,
            timestamp(1),
        );
        store.begin_operation(&operation).expect("begin");
        store
            .advance_operation(
                key_id,
                KeyOperationStage::Planned,
                KeyOperationStage::SecureCreated,
                timestamp(1),
            )
            .expect("secure created");
        let service = KeyOperationReconciliationService::new(
            store.clone(),
            FixedProbe(SecureKeyProbeResult::Present),
        );
        let request = KeyReconciliationRequest::resume(vault_id, key_id);
        let report = service
            .reconcile(
                request
                    .confirm(&request.required_confirmation())
                    .expect("approval"),
                timestamp(2),
            )
            .expect("resume report");

        assert!(matches!(
            report.outcome(),
            KeyReconciliationOutcome::UnpublishedOperationResumed { generation: 1, .. }
        ));
        assert!(
            store
                .incomplete_operations(vault_id)
                .expect("completed")
                .is_empty()
        );
        assert_eq!(
            store
                .active_pointer(vault_id, KeyPurpose::VaultKeyEncryption)
                .expect("pointer")
                .expect("active")
                .key_id(),
            key_id
        );
    }

    #[test]
    fn abandon_records_present_or_missing_without_creating_metadata() {
        for (probe, expected_outcome) in [
            (
                SecureKeyProbeResult::Present,
                KeyOperationOutcome::AbandonedPresent,
            ),
            (
                SecureKeyProbeResult::Missing,
                KeyOperationOutcome::AbandonedMissing,
            ),
        ] {
            let root = TempDir::new().expect("tempdir");
            let store = KeyMetadataStore::open(root.path()).expect("store");
            let vault_id = VaultId::generate();
            let key_id = KeyId::generate();
            store
                .begin_operation(&KeyOperationRecord::planned(
                    key_id,
                    vault_id,
                    KeyPurpose::ProtectedIndex,
                    KeyProvisioningAction::Provision,
                    None,
                    timestamp(1),
                ))
                .expect("begin");
            let service = KeyOperationReconciliationService::new(store.clone(), FixedProbe(probe));
            let request = KeyReconciliationRequest::abandon(vault_id, key_id);
            let report = service
                .reconcile(
                    request
                        .confirm(&request.required_confirmation())
                        .expect("approval"),
                    timestamp(2),
                )
                .expect("abandoned");

            assert_eq!(
                report.outcome(),
                KeyReconciliationOutcome::OperationAbandoned {
                    outcome: expected_outcome,
                }
            );
            assert!(store.get(key_id).expect("metadata").is_none());
            assert!(
                store
                    .incomplete_operations(vault_id)
                    .expect("terminal")
                    .is_empty()
            );
            let status = store.lifecycle_status(vault_id).expect("status");
            assert_eq!(status.recent_terminal_operations().len(), 1);
            assert_eq!(
                status.secure_cleanup_required(),
                probe == SecureKeyProbeResult::Present
            );
            let connection = rusqlite::Connection::open(store.database_path()).expect("database");
            let stored: String = connection
                .query_row(
                    "SELECT outcome FROM key_operation_journal WHERE target_key_id = ?1",
                    [key_id.to_string()],
                    |row| row.get(0),
                )
                .expect("outcome");
            assert_eq!(stored, expected_outcome.as_str());
        }
    }

    #[test]
    fn approved_orphan_cleanup_is_audited_and_clears_required_status() {
        for delete_result in [
            SecureKeyDeleteResult::Deleted,
            SecureKeyDeleteResult::AlreadyMissing,
        ] {
            let root = TempDir::new().expect("tempdir");
            let store = KeyMetadataStore::open(root.path()).expect("store");
            let vault_id = VaultId::generate();
            let key_id = KeyId::generate();
            store
                .begin_operation(&KeyOperationRecord::planned(
                    key_id,
                    vault_id,
                    KeyPurpose::ProtectedIndex,
                    KeyProvisioningAction::Provision,
                    None,
                    timestamp(1),
                ))
                .expect("begin");
            let abandon = KeyOperationReconciliationService::new(
                store.clone(),
                FixedProbe(SecureKeyProbeResult::Present),
            );
            let request = KeyReconciliationRequest::abandon(vault_id, key_id);
            abandon
                .reconcile(
                    request
                        .confirm(&request.required_confirmation())
                        .expect("approval"),
                    timestamp(2),
                )
                .expect("abandon");

            let cleanup =
                KeyOperationReconciliationService::new(store.clone(), FixedDelete(delete_result));
            let request = KeyReconciliationRequest::delete_orphan(vault_id, key_id);
            let report = cleanup
                .cleanup_orphan(
                    request
                        .confirm(&request.required_confirmation())
                        .expect("approval"),
                    timestamp(3),
                )
                .expect("cleanup");
            assert_eq!(report.delete_result(), delete_result);
            let status = store.lifecycle_status(vault_id).expect("status");
            assert!(!status.secure_cleanup_required());
            assert_eq!(
                status.recent_terminal_operations()[0].outcome(),
                Some(KeyOperationOutcome::AbandonedCleaned)
            );
            let audit = store
                .terminal_audit_page(vault_id, None, 10)
                .expect("audit");
            assert_eq!(audit.events().len(), 2);
            assert_eq!(
                audit.events()[0].outcome(),
                KeyOperationOutcome::AbandonedCleaned
            );
            assert_eq!(
                audit.events()[1].outcome(),
                KeyOperationOutcome::AbandonedPresent
            );
            assert!(
                audit
                    .events()
                    .iter()
                    .all(|event| event.origin().as_str() == "recorded")
            );
        }
    }
}
