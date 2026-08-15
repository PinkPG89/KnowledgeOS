use std::{error::Error as StdError, fmt};

use thiserror::Error;

use crate::{
    application::{
        key_lifecycle_service::{
            KeyLifecycleRepository, KeyLifecycleService, KeyLifecycleServiceError,
            KeyMaterialGenerator, ProvisionedKey, RotatedKey, SecureKeyStore,
        },
        key_lifecycle_status::{KeyLifecycleStatus, KeyLifecycleStatusRepository},
        key_operation_audit::{KeyOperationAuditPage, KeyOperationAuditRepository},
        key_operation_journal::KeyOperationJournal,
        key_operation_reconciliation::{
            ExactSecureKeyDelete, ExactSecureKeyProbe, ExplicitKeyReconciliationApproval,
            KeyOperationReconciliationError, KeyOperationReconciliationRepository,
            KeyOperationReconciliationService, KeyReconciliationReport, OrphanKeyCleanupReport,
        },
        key_provisioning_approval::{ExplicitKeyProvisioningApproval, KeyProvisioningAction},
    },
    bounded_blocking::{
        BoundedBlockingError, BoundedBlockingExecutor, BoundedBlockingExecutorConfigurationError,
    },
    domain::{
        key_lifecycle::{ActiveKeyPointer, KeyPurpose},
        knowledge_object::{
            identity::{KeyId, VaultId},
            manifest::Timestamp,
        },
    },
    infrastructure::{
        guarded_os_keyring_store::GuardedOsKeyringStore, key_metadata_store::KeyMetadataStore,
        os_random_key_generator::OsRandomKeyGenerator,
    },
};

pub type OsNativeKeyLifecycleRuntime =
    NativeKeyLifecycleRuntime<KeyMetadataStore, GuardedOsKeyringStore, OsRandomKeyGenerator>;

/// Native lifecycle 실행 결과의 non-secret receipt입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompletedNativeKeyOperation {
    Provisioned(ProvisionedKey),
    Rotated(RotatedKey),
    RotationCommitted {
        previous_key_id: KeyId,
        active_pointer: ActiveKeyPointer,
    },
}

impl CompletedNativeKeyOperation {
    #[must_use]
    pub const fn action(&self) -> KeyProvisioningAction {
        match self {
            Self::Provisioned(_) => KeyProvisioningAction::Provision,
            Self::Rotated(_) | Self::RotationCommitted { .. } => KeyProvisioningAction::Rotate,
        }
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.active_pointer().vault_id()
    }

    #[must_use]
    pub const fn purpose(&self) -> KeyPurpose {
        self.active_pointer().purpose()
    }

    #[must_use]
    pub const fn key_id(&self) -> KeyId {
        self.active_pointer().key_id()
    }

    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.active_pointer().generation()
    }

    #[must_use]
    pub const fn previous_key_id(&self) -> Option<KeyId> {
        match self {
            Self::Provisioned(_) => None,
            Self::Rotated(result) => Some(result.previous_key_id()),
            Self::RotationCommitted {
                previous_key_id, ..
            } => Some(*previous_key_id),
        }
    }

    #[must_use]
    pub const fn retirement_pending(&self) -> bool {
        matches!(self, Self::RotationCommitted { .. })
    }

    const fn active_pointer(&self) -> &ActiveKeyPointer {
        match self {
            Self::Provisioned(result) => result.active_pointer(),
            Self::Rotated(result) => result.provisioned().active_pointer(),
            Self::RotationCommitted { active_pointer, .. } => active_pointer,
        }
    }
}

/// 승인 capability를 bounded blocking worker에서 실제 lifecycle operation으로 소비합니다.
#[derive(Clone)]
pub struct NativeKeyLifecycleRuntime<R, S, G> {
    service: KeyLifecycleService<R, S, G>,
    blocking: BoundedBlockingExecutor,
}

impl<R, S, G> NativeKeyLifecycleRuntime<R, S, G> {
    /// # Errors
    ///
    /// blocking limit가 0이면 runtime을 만들지 않습니다.
    pub fn new(
        service: KeyLifecycleService<R, S, G>,
        blocking_limit: usize,
    ) -> Result<Self, BoundedBlockingExecutorConfigurationError> {
        Ok(Self {
            service,
            blocking: BoundedBlockingExecutor::new(blocking_limit)?,
        })
    }

    #[must_use]
    pub const fn blocking_limit(&self) -> usize {
        self.blocking.limit()
    }
}

impl<R, S, G> NativeKeyLifecycleRuntime<R, S, G>
where
    R: KeyLifecycleRepository + KeyOperationJournal + Clone + Send + Sync + 'static,
    S: SecureKeyStore + Clone + Send + Sync + 'static,
    G: KeyMaterialGenerator + Clone + Send + Sync + 'static,
{
    /// 단발성 approval을 정확히 한 lifecycle operation으로 소비합니다.
    ///
    /// # Errors
    ///
    /// blocking executor 또는 lifecycle 단계가 실패하면 단계가 보존된 redacted 오류를 반환합니다.
    pub async fn execute(
        &self,
        approval: ExplicitKeyProvisioningApproval,
        changed_at: Timestamp,
    ) -> Result<
        CompletedNativeKeyOperation,
        NativeKeyLifecycleRuntimeError<G::Error, S::Error, R::Error>,
    > {
        let action = approval.request().action();
        let service = self.service.clone();
        self.blocking
            .run(move || match action {
                KeyProvisioningAction::Provision => service
                    .provision(approval, changed_at, changed_at)
                    .map(CompletedNativeKeyOperation::Provisioned),
                KeyProvisioningAction::Rotate => {
                    match service.rotate(approval, changed_at, changed_at, changed_at) {
                        Ok(result) => Ok(CompletedNativeKeyOperation::Rotated(result)),
                        Err(KeyLifecycleServiceError::RotationCommitted {
                            previous_key_id,
                            active_pointer,
                            ..
                        }) => Ok(CompletedNativeKeyOperation::RotationCommitted {
                            previous_key_id,
                            active_pointer,
                        }),
                        Err(error) => Err(error),
                    }
                }
            })
            .await
            .map_err(NativeKeyLifecycleRuntimeError::Operation)
    }

    /// Key material을 읽지 않고 active Vault의 non-secret lifecycle status를 조회합니다.
    ///
    /// # Errors
    ///
    /// blocking executor나 metadata snapshot 조회가 실패하면 partial status를 반환하지 않습니다.
    pub async fn status(
        &self,
        vault_id: VaultId,
    ) -> Result<KeyLifecycleStatus, NativeKeyLifecycleRuntimeError<G::Error, S::Error, R::Error>>
    where
        R: KeyLifecycleStatusRepository,
    {
        let repository = self.service.repository().clone();
        self.blocking
            .run(move || repository.lifecycle_status(vault_id))
            .await
            .map_err(NativeKeyLifecycleRuntimeError::Status)
    }

    /// Immutable terminal audit event를 newest-first cursor page로 조회합니다.
    ///
    /// # Errors
    ///
    /// Blocking executor 또는 durable audit snapshot read가 실패하면 오류를 반환합니다.
    pub async fn terminal_audit_page(
        &self,
        vault_id: VaultId,
        before_sequence: Option<u64>,
        limit: usize,
    ) -> Result<
        KeyOperationAuditPage,
        NativeKeyLifecycleRuntimeError<G::Error, S::Error, <R as KeyLifecycleRepository>::Error>,
    >
    where
        R: KeyOperationAuditRepository<Error = <R as KeyLifecycleRepository>::Error>,
    {
        let repository = self.service.repository().clone();
        self.blocking
            .run(move || repository.terminal_audit_page(vault_id, before_sequence, limit))
            .await
            .map_err(NativeKeyLifecycleRuntimeError::Status)
    }

    /// Exact key approval을 소비해 committed interrupted operation만 reconciliation합니다.
    ///
    /// # Errors
    ///
    /// Blocking executor, secure probe 또는 repository transaction이 실패하면 redacted 오류를
    /// 반환합니다.
    pub async fn reconcile(
        &self,
        approval: ExplicitKeyReconciliationApproval,
        changed_at: Timestamp,
    ) -> Result<
        KeyReconciliationReport,
        NativeKeyLifecycleRuntimeError<G::Error, <S as SecureKeyStore>::Error, R::Error>,
    >
    where
        R: KeyOperationReconciliationRepository,
        S: ExactSecureKeyProbe<Error = <S as SecureKeyStore>::Error>,
    {
        let service = KeyOperationReconciliationService::new(
            self.service.repository().clone(),
            self.service.secure_store().clone(),
        );
        self.blocking
            .run(move || service.reconcile(approval, changed_at))
            .await
            .map_err(NativeKeyLifecycleRuntimeError::Reconciliation)
    }

    /// Exact approval을 소비해 audit상 `abandoned_present`인 orphan key 하나만 정리합니다.
    ///
    /// # Errors
    ///
    /// Blocking executor, secure delete/verification 또는 audit write가 실패하면 redacted 오류를
    /// 반환합니다.
    pub async fn cleanup_orphan(
        &self,
        approval: ExplicitKeyReconciliationApproval,
        changed_at: Timestamp,
    ) -> Result<
        OrphanKeyCleanupReport,
        NativeKeyLifecycleRuntimeError<G::Error, <S as SecureKeyStore>::Error, R::Error>,
    >
    where
        R: KeyOperationReconciliationRepository,
        S: ExactSecureKeyDelete<Error = <S as SecureKeyStore>::Error>,
    {
        let service = KeyOperationReconciliationService::new(
            self.service.repository().clone(),
            self.service.secure_store().clone(),
        );
        self.blocking
            .run(move || service.cleanup_orphan(approval, changed_at))
            .await
            .map_err(NativeKeyLifecycleRuntimeError::Reconciliation)
    }
}

impl<R, S, G> fmt::Debug for NativeKeyLifecycleRuntime<R, S, G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeKeyLifecycleRuntime")
            .field("service", &"[REDACTED]")
            .field("blocking_limit", &self.blocking_limit())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub enum NativeKeyLifecycleRuntimeError<G, S, R>
where
    G: StdError + 'static,
    S: StdError + 'static,
    R: StdError + 'static,
{
    #[error("native key lifecycle execution failed")]
    Operation(#[source] BoundedBlockingError<KeyLifecycleServiceError<G, S, R>>),
    #[error("native key lifecycle status is unavailable")]
    Status(#[source] BoundedBlockingError<R>),
    #[error("native key lifecycle reconciliation failed")]
    Reconciliation(#[source] BoundedBlockingError<KeyOperationReconciliationError<R, S>>),
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        convert::Infallible,
        sync::{Arc, Mutex},
    };

    use tempfile::TempDir;
    use thiserror::Error;
    use zeroize::Zeroizing;

    use super::{CompletedNativeKeyOperation, NativeKeyLifecycleRuntime};
    use crate::{
        application::{
            key_lifecycle_service::{
                KeyLifecycleRepository, KeyLifecycleService, KeyMaterialGenerator, SecureKeyStore,
            },
            key_lifecycle_status::{
                KeyLifecycleReviewReason, KeyLifecycleStatus, KeyLifecycleStatusRepository,
                KeyPurposeReadiness,
            },
            key_operation_journal::{KeyOperationJournal, KeyOperationRecord, KeyOperationStage},
            key_provisioning_approval::{KeyProvisioningAction, KeyProvisioningRequest},
        },
        domain::{
            key_lifecycle::{ActiveKeyPointer, KeyMetadata, KeyPurpose, KeyState},
            knowledge_object::{
                identity::{KeyId, VaultId},
                manifest::Timestamp,
            },
        },
        infrastructure::key_metadata_store::{KeyMetadataStore, KeyMetadataStoreError},
    };

    #[derive(Clone, Default)]
    struct MemorySecureStore {
        keys: Arc<Mutex<HashMap<KeyId, [u8; 32]>>>,
    }

    impl SecureKeyStore for MemorySecureStore {
        type Error = Infallible;

        fn create(
            &self,
            _vault_id: VaultId,
            key_id: KeyId,
            material: &[u8; 32],
        ) -> Result<(), Self::Error> {
            self.keys.lock().expect("keys").insert(key_id, *material);
            Ok(())
        }

        fn read(
            &self,
            _vault_id: VaultId,
            key_id: KeyId,
        ) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            Ok(Zeroizing::new(
                *self.keys.lock().expect("keys").get(&key_id).expect("key"),
            ))
        }
    }

    #[derive(Clone, Copy)]
    struct FixedGenerator;

    impl KeyMaterialGenerator for FixedGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            Ok(Zeroizing::new([0x91; 32]))
        }
    }

    #[derive(Clone)]
    struct RetirementFailingRepository(KeyMetadataStore);

    #[derive(Debug, Error)]
    enum RetirementRepositoryError {
        #[error(transparent)]
        Store(#[from] KeyMetadataStoreError),
        #[error("retirement transition failed")]
        Retirement,
    }

    impl KeyLifecycleRepository for RetirementFailingRepository {
        type Error = RetirementRepositoryError;

        fn insert_provisioning(&self, metadata: &KeyMetadata) -> Result<(), Self::Error> {
            self.0.insert_provisioning(metadata).map_err(Into::into)
        }

        fn get(&self, key_id: KeyId) -> Result<Option<KeyMetadata>, Self::Error> {
            self.0.get(key_id).map_err(Into::into)
        }

        fn active_pointer(
            &self,
            vault_id: VaultId,
            purpose: KeyPurpose,
        ) -> Result<Option<ActiveKeyPointer>, Self::Error> {
            self.0.active_pointer(vault_id, purpose).map_err(Into::into)
        }

        fn activate_and_compare_swap_pointer(
            &self,
            vault_id: VaultId,
            key_id: KeyId,
            expected_metadata_revision: u64,
            expected_generation: Option<u64>,
            changed_at: Timestamp,
        ) -> Result<ActiveKeyPointer, Self::Error> {
            self.0
                .activate_and_compare_swap_pointer(
                    vault_id,
                    key_id,
                    expected_metadata_revision,
                    expected_generation,
                    changed_at,
                )
                .map_err(Into::into)
        }

        fn compare_and_swap_state(
            &self,
            _vault_id: VaultId,
            _key_id: KeyId,
            _expected_revision: u64,
            _next_state: KeyState,
            _changed_at: Timestamp,
        ) -> Result<KeyMetadata, Self::Error> {
            Err(RetirementRepositoryError::Retirement)
        }
    }

    impl KeyLifecycleStatusRepository for RetirementFailingRepository {
        fn lifecycle_status(&self, vault_id: VaultId) -> Result<KeyLifecycleStatus, Self::Error> {
            self.0.lifecycle_status(vault_id).map_err(Into::into)
        }
    }

    impl KeyOperationJournal for RetirementFailingRepository {
        fn begin_operation(&self, operation: &KeyOperationRecord) -> Result<(), Self::Error> {
            self.0.begin_operation(operation).map_err(Into::into)
        }

        fn advance_operation(
            &self,
            target_key_id: KeyId,
            expected: KeyOperationStage,
            next: KeyOperationStage,
            changed_at: Timestamp,
        ) -> Result<(), Self::Error> {
            self.0
                .advance_operation(target_key_id, expected, next, changed_at)
                .map_err(Into::into)
        }

        fn incomplete_operations(
            &self,
            vault_id: VaultId,
        ) -> Result<Vec<KeyOperationRecord>, Self::Error> {
            self.0.incomplete_operations(vault_id).map_err(Into::into)
        }
    }

    fn timestamp(second: u8) -> Timestamp {
        Timestamp::parse(&format!("2026-08-11T00:00:{second:02}Z")).expect("timestamp")
    }

    fn approval(
        vault_id: VaultId,
        action: KeyProvisioningAction,
    ) -> crate::application::key_provisioning_approval::ExplicitKeyProvisioningApproval {
        let request = KeyProvisioningRequest::new(vault_id, KeyPurpose::ProtectedIndex, action);
        request
            .confirm(&request.required_confirmation())
            .expect("approval")
    }

    #[tokio::test]
    async fn executes_single_use_provision_and_rotation_on_bounded_worker() {
        let directory = TempDir::new().expect("state");
        let vault_id = VaultId::generate();
        let runtime = NativeKeyLifecycleRuntime::new(
            KeyLifecycleService::new(
                KeyMetadataStore::open(directory.path()).expect("metadata"),
                MemorySecureStore::default(),
                FixedGenerator,
            ),
            1,
        )
        .expect("runtime");

        let provisioned = runtime
            .execute(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(1),
            )
            .await
            .expect("provision");
        assert_eq!(provisioned.action(), KeyProvisioningAction::Provision);
        assert_eq!(provisioned.generation(), 1);
        assert!(!provisioned.retirement_pending());
        let provisioned_status = runtime.status(vault_id).await.expect("provision status");
        assert_eq!(
            provisioned_status.purposes()[0].readiness(),
            KeyPurposeReadiness::Ready
        );

        let rotated = runtime
            .execute(
                approval(vault_id, KeyProvisioningAction::Rotate),
                timestamp(2),
            )
            .await
            .expect("rotate");
        assert!(matches!(rotated, CompletedNativeKeyOperation::Rotated(_)));
        assert_eq!(rotated.generation(), 2);
        assert_eq!(rotated.previous_key_id(), Some(provisioned.key_id()));
        assert!(!rotated.retirement_pending());
        let rotated_status = runtime.status(vault_id).await.expect("status");
        assert!(!rotated_status.review_required());
        assert_eq!(rotated_status.purposes()[0].retiring_keys().len(), 1);
    }

    #[tokio::test]
    async fn reports_committed_rotation_as_success_with_retirement_pending() {
        let directory = TempDir::new().expect("state");
        let vault_id = VaultId::generate();
        let runtime = NativeKeyLifecycleRuntime::new(
            KeyLifecycleService::new(
                RetirementFailingRepository(
                    KeyMetadataStore::open(directory.path()).expect("metadata"),
                ),
                MemorySecureStore::default(),
                FixedGenerator,
            ),
            1,
        )
        .expect("runtime");
        let provisioned = runtime
            .execute(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(1),
            )
            .await
            .expect("provision");
        let rotated = runtime
            .execute(
                approval(vault_id, KeyProvisioningAction::Rotate),
                timestamp(2),
            )
            .await
            .expect("committed rotation receipt");

        assert!(matches!(
            rotated,
            CompletedNativeKeyOperation::RotationCommitted { .. }
        ));
        assert_eq!(rotated.generation(), 2);
        assert_eq!(rotated.previous_key_id(), Some(provisioned.key_id()));
        assert!(rotated.retirement_pending());
        let status = runtime.status(vault_id).await.expect("review status");
        assert!(status.review_required());
        assert_eq!(
            status.purposes()[0].review_items()[0].reason(),
            KeyLifecycleReviewReason::RetirementTransitionIncomplete
        );
    }
}
