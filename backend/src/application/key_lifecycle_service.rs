use std::error::Error as StdError;

use thiserror::Error;
use zeroize::Zeroizing;

use super::key_operation_journal::{KeyOperationJournal, KeyOperationRecord, KeyOperationStage};
use super::key_provisioning_approval::{ExplicitKeyProvisioningApproval, KeyProvisioningAction};
use crate::domain::{
    key_lifecycle::{ActiveKeyPointer, KeyMetadata, KeyPurpose, KeyState},
    knowledge_object::{
        identity::{KeyId, VaultId},
        manifest::Timestamp,
    },
};

const KEY_BYTES: usize = 32;

/// cryptographically secure key material을 생성하는 application port입니다.
pub trait KeyMaterialGenerator {
    type Error: StdError + Send + Sync + 'static;

    /// 새 256-bit key를 zeroizing buffer로 반환합니다.
    ///
    /// # Errors
    ///
    /// OS CSPRNG를 사용할 수 없으면 구현체 오류를 반환합니다.
    fn generate(&self) -> Result<Zeroizing<[u8; KEY_BYTES]>, Self::Error>;
}

/// Vault-scoped secure storage의 create-only application port입니다.
///
/// 구현체는 같은 `(VaultId, KeyId)`를 절대 덮어쓰지 않아야 합니다. `create` 오류는 저장 여부가
/// 불명확할 수 있으므로 서비스는 해당 key ID를 review 대상으로 보고 자동 삭제하지 않습니다.
pub trait SecureKeyStore {
    type Error: StdError + Send + Sync + 'static;

    /// 새 key를 create-only로 저장합니다.
    ///
    /// # Errors
    ///
    /// 동일 locator가 존재하거나 secure storage가 잠겼으면 구현체 오류를 반환합니다.
    fn create(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        material: &[u8; KEY_BYTES],
    ) -> Result<(), Self::Error>;

    /// 방금 기록했거나 rotation 동안 참조하는 key를 읽습니다.
    ///
    /// # Errors
    ///
    /// key가 없거나 secure storage를 읽을 수 없으면 구현체 오류를 반환합니다.
    fn read(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<Zeroizing<[u8; KEY_BYTES]>, Self::Error>;
}

/// application service가 사용하는 non-secret lifecycle repository port입니다.
pub trait KeyLifecycleRepository {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// create-only metadata insert가 실패하면 repository 오류를 반환합니다.
    fn insert_provisioning(&self, metadata: &KeyMetadata) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// metadata 조회 또는 검증이 실패하면 repository 오류를 반환합니다.
    fn get(&self, key_id: KeyId) -> Result<Option<KeyMetadata>, Self::Error>;

    /// # Errors
    ///
    /// pointer 조회 또는 참조 무결성 검증이 실패하면 repository 오류를 반환합니다.
    fn active_pointer(
        &self,
        vault_id: VaultId,
        purpose: KeyPurpose,
    ) -> Result<Option<ActiveKeyPointer>, Self::Error>;

    /// # Errors
    ///
    /// metadata revision이나 pointer generation CAS가 실패하면 repository 오류를 반환합니다.
    fn activate_and_compare_swap_pointer(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_metadata_revision: u64,
        expected_generation: Option<u64>,
        changed_at: Timestamp,
    ) -> Result<ActiveKeyPointer, Self::Error>;

    /// # Errors
    ///
    /// metadata revision CAS 또는 lifecycle 전이가 실패하면 repository 오류를 반환합니다.
    fn compare_and_swap_state(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        expected_revision: u64,
        next_state: KeyState,
        changed_at: Timestamp,
    ) -> Result<KeyMetadata, Self::Error>;
}

pub type KeyLifecycleResult<T, R, S, G> = Result<
    T,
    KeyLifecycleServiceError<
        <G as KeyMaterialGenerator>::Error,
        <S as SecureKeyStore>::Error,
        <R as KeyLifecycleRepository>::Error,
    >,
>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProvisionedKey {
    key_id: KeyId,
    active_pointer: ActiveKeyPointer,
}

impl ProvisionedKey {
    #[must_use]
    pub const fn key_id(&self) -> KeyId {
        self.key_id
    }

    #[must_use]
    pub const fn active_pointer(&self) -> &ActiveKeyPointer {
        &self.active_pointer
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RotatedKey {
    previous_key_id: KeyId,
    provisioned: ProvisionedKey,
}

impl RotatedKey {
    #[must_use]
    pub const fn previous_key_id(&self) -> KeyId {
        self.previous_key_id
    }

    #[must_use]
    pub const fn provisioned(&self) -> &ProvisionedKey {
        &self.provisioned
    }
}

/// secure key operation과 durable metadata publish를 crash-safe 순서로 조립합니다.
#[derive(Clone)]
pub struct KeyLifecycleService<R, S, G> {
    repository: R,
    secure_store: S,
    generator: G,
}

#[derive(Clone, Copy)]
struct KeyProvisioningAttempt {
    vault_id: VaultId,
    purpose: KeyPurpose,
    action: KeyProvisioningAction,
    created_at: Timestamp,
    activated_at: Timestamp,
    expected_generation: Option<u64>,
    previous_key_id: Option<KeyId>,
}

impl<R, S, G> KeyLifecycleService<R, S, G> {
    #[must_use]
    pub const fn new(repository: R, secure_store: S, generator: G) -> Self {
        Self {
            repository,
            secure_store,
            generator,
        }
    }

    #[must_use]
    pub const fn repository(&self) -> &R {
        &self.repository
    }

    #[must_use]
    pub const fn secure_store(&self) -> &S {
        &self.secure_store
    }
}

impl<R, S, G> KeyLifecycleService<R, S, G>
where
    R: KeyLifecycleRepository + KeyOperationJournal,
    S: SecureKeyStore,
    G: KeyMaterialGenerator,
{
    /// active key가 없는 `(Vault, purpose)`에 최초 key를 provision합니다.
    ///
    /// # Errors
    ///
    /// active key가 이미 있거나 generation, secure store, read-back 또는 metadata publish가
    /// 실패하면 단계가 구분된 [`KeyLifecycleServiceError`]를 반환합니다.
    pub fn provision(
        &self,
        approval: ExplicitKeyProvisioningApproval,
        created_at: Timestamp,
        activated_at: Timestamp,
    ) -> KeyLifecycleResult<ProvisionedKey, R, S, G> {
        let request = approval.into_request();
        if request.action() != KeyProvisioningAction::Provision {
            return Err(KeyLifecycleServiceError::ApprovalActionMismatch {
                expected: KeyProvisioningAction::Provision,
                actual: request.action(),
            });
        }
        let vault_id = request.vault_id();
        let purpose = request.purpose();
        if let Some(pointer) = self
            .repository
            .active_pointer(vault_id, purpose)
            .map_err(KeyLifecycleServiceError::RepositoryRead)?
        {
            return Err(KeyLifecycleServiceError::ActiveKeyAlreadyExists {
                key_id: pointer.key_id(),
                generation: pointer.generation(),
            });
        }
        let provisioned = self.provision_with_expected(KeyProvisioningAttempt {
            vault_id,
            purpose,
            action: KeyProvisioningAction::Provision,
            created_at,
            activated_at,
            expected_generation: None,
            previous_key_id: None,
        })?;
        self.repository
            .advance_operation(
                provisioned.key_id(),
                KeyOperationStage::ActivePublished,
                KeyOperationStage::Completed,
                activated_at,
            )
            .map_err(|source| KeyLifecycleServiceError::JournalAdvance {
                key_id: provisioned.key_id(),
                stage: KeyOperationStage::Completed,
                source,
            })?;
        Ok(provisioned)
    }

    /// 현재 active key를 유지한 채 새 key를 provision하고 pointer를 CAS로 교체합니다.
    ///
    /// pointer commit 뒤 이전 key의 `Retiring` 전이가 실패하면 새 active key는 이미 durable한
    /// 상태입니다. 이 경우 재시도 시 또 rotation하지 않도록 `RotationCommitted` 오류에 새
    /// pointer를 포함합니다.
    ///
    /// # Errors
    ///
    /// active key가 없거나 secure store, metadata publish, 이전 key retirement가 실패하면
    /// 단계가 구분된 오류를 반환합니다.
    pub fn rotate(
        &self,
        approval: ExplicitKeyProvisioningApproval,
        created_at: Timestamp,
        activated_at: Timestamp,
        retiring_at: Timestamp,
    ) -> KeyLifecycleResult<RotatedKey, R, S, G> {
        let request = approval.into_request();
        if request.action() != KeyProvisioningAction::Rotate {
            return Err(KeyLifecycleServiceError::ApprovalActionMismatch {
                expected: KeyProvisioningAction::Rotate,
                actual: request.action(),
            });
        }
        let vault_id = request.vault_id();
        let purpose = request.purpose();
        let current_pointer = self
            .repository
            .active_pointer(vault_id, purpose)
            .map_err(KeyLifecycleServiceError::RepositoryRead)?
            .ok_or(KeyLifecycleServiceError::ActiveKeyMissing)?;
        let current_metadata = self
            .repository
            .get(current_pointer.key_id())
            .map_err(KeyLifecycleServiceError::RepositoryRead)?
            .ok_or(KeyLifecycleServiceError::ActiveMetadataMissing(
                current_pointer.key_id(),
            ))?;

        let provisioned = self.provision_with_expected(KeyProvisioningAttempt {
            vault_id,
            purpose,
            action: KeyProvisioningAction::Rotate,
            created_at,
            activated_at,
            expected_generation: Some(current_pointer.generation()),
            previous_key_id: Some(current_pointer.key_id()),
        })?;
        if let Err(source) = self.repository.compare_and_swap_state(
            vault_id,
            current_pointer.key_id(),
            current_metadata.revision(),
            KeyState::Retiring,
            retiring_at,
        ) {
            return Err(KeyLifecycleServiceError::RotationCommitted {
                previous_key_id: current_pointer.key_id(),
                active_pointer: provisioned.active_pointer,
                source,
            });
        }
        self.repository
            .advance_operation(
                provisioned.key_id(),
                KeyOperationStage::ActivePublished,
                KeyOperationStage::Completed,
                retiring_at,
            )
            .map_err(|source| KeyLifecycleServiceError::JournalAdvance {
                key_id: provisioned.key_id(),
                stage: KeyOperationStage::Completed,
                source,
            })?;
        Ok(RotatedKey {
            previous_key_id: current_pointer.key_id(),
            provisioned,
        })
    }

    fn provision_with_expected(
        &self,
        attempt: KeyProvisioningAttempt,
    ) -> KeyLifecycleResult<ProvisionedKey, R, S, G> {
        let KeyProvisioningAttempt {
            vault_id,
            purpose,
            action,
            created_at,
            activated_at,
            expected_generation,
            previous_key_id,
        } = attempt;
        let key_id = KeyId::generate();
        let material = self
            .generator
            .generate()
            .map_err(KeyLifecycleServiceError::Generate)?;
        let operation = KeyOperationRecord::planned(
            key_id,
            vault_id,
            purpose,
            action,
            previous_key_id,
            created_at,
        );
        self.repository
            .begin_operation(&operation)
            .map_err(|source| KeyLifecycleServiceError::JournalBegin { key_id, source })?;
        self.secure_store
            .create(vault_id, key_id, &material)
            .map_err(|source| KeyLifecycleServiceError::SecureCreate { key_id, source })?;
        self.advance_operation(
            key_id,
            KeyOperationStage::Planned,
            KeyOperationStage::SecureCreated,
            created_at,
        )?;
        let read_back = self
            .secure_store
            .read(vault_id, key_id)
            .map_err(|source| KeyLifecycleServiceError::SecureReadBack { key_id, source })?;
        if read_back.as_ref() != material.as_ref() {
            return Err(KeyLifecycleServiceError::SecureReadBackMismatch(key_id));
        }
        self.advance_operation(
            key_id,
            KeyOperationStage::SecureCreated,
            KeyOperationStage::Verified,
            created_at,
        )?;
        drop(read_back);
        drop(material);

        let metadata = KeyMetadata::provisioning(vault_id, key_id, purpose, created_at);
        self.repository
            .insert_provisioning(&metadata)
            .map_err(|source| KeyLifecycleServiceError::MetadataInsert { key_id, source })?;
        self.advance_operation(
            key_id,
            KeyOperationStage::Verified,
            KeyOperationStage::MetadataInserted,
            created_at,
        )?;
        let active_pointer = self
            .repository
            .activate_and_compare_swap_pointer(
                vault_id,
                key_id,
                metadata.revision(),
                expected_generation,
                activated_at,
            )
            .map_err(|source| KeyLifecycleServiceError::Publish { key_id, source })?;
        self.advance_operation(
            key_id,
            KeyOperationStage::MetadataInserted,
            KeyOperationStage::ActivePublished,
            activated_at,
        )?;
        Ok(ProvisionedKey {
            key_id,
            active_pointer,
        })
    }

    fn advance_operation(
        &self,
        key_id: KeyId,
        expected: KeyOperationStage,
        next: KeyOperationStage,
        changed_at: Timestamp,
    ) -> KeyLifecycleResult<(), R, S, G> {
        self.repository
            .advance_operation(key_id, expected, next, changed_at)
            .map_err(|source| KeyLifecycleServiceError::JournalAdvance {
                key_id,
                stage: next,
                source,
            })
    }
}

#[derive(Debug, Error)]
pub enum KeyLifecycleServiceError<G, S, R>
where
    G: StdError + 'static,
    S: StdError + 'static,
    R: StdError + 'static,
{
    #[error("key material generation failed: {0}")]
    Generate(#[source] G),
    #[error("key approval action mismatch: expected {expected:?}, actual {actual:?}")]
    ApprovalActionMismatch {
        expected: KeyProvisioningAction,
        actual: KeyProvisioningAction,
    },
    #[error("active key already exists: {key_id} at generation {generation}")]
    ActiveKeyAlreadyExists { key_id: KeyId, generation: u64 },
    #[error("active key is missing")]
    ActiveKeyMissing,
    #[error("active key metadata is missing: {0}")]
    ActiveMetadataMissing(KeyId),
    #[error("key lifecycle repository read failed: {0}")]
    RepositoryRead(#[source] R),
    #[error("key operation journal begin failed for {key_id}")]
    JournalBegin {
        key_id: KeyId,
        #[source]
        source: R,
    },
    #[error("key operation journal advance to {stage:?} failed for {key_id}")]
    JournalAdvance {
        key_id: KeyId,
        stage: KeyOperationStage,
        #[source]
        source: R,
    },
    #[error("secure key create may require review for {key_id}: {source}")]
    SecureCreate {
        key_id: KeyId,
        #[source]
        source: S,
    },
    #[error("secure key read-back failed; review key {key_id}: {source}")]
    SecureReadBack {
        key_id: KeyId,
        #[source]
        source: S,
    },
    #[error("secure key read-back did not match generated material; review key {0}")]
    SecureReadBackMismatch(KeyId),
    #[error("provisioning metadata insert failed; review secure key {key_id}: {source}")]
    MetadataInsert {
        key_id: KeyId,
        #[source]
        source: R,
    },
    #[error(
        "active key publish failed; key remains reviewable as Provisioning: {key_id}: {source}"
    )]
    Publish {
        key_id: KeyId,
        #[source]
        source: R,
    },
    #[error(
        "rotation committed to key {active_key}; previous key {previous_key_id} retirement is pending: {source}",
        active_key = active_pointer.key_id()
    )]
    RotationCommitted {
        previous_key_id: KeyId,
        active_pointer: ActiveKeyPointer,
        #[source]
        source: R,
    },
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, hash_map::Entry},
        convert::Infallible,
        sync::{Arc, Mutex},
    };

    use tempfile::TempDir;
    use thiserror::Error;
    use zeroize::Zeroizing;

    use super::{
        KeyLifecycleRepository, KeyLifecycleService, KeyLifecycleServiceError,
        KeyMaterialGenerator, SecureKeyStore,
    };
    use crate::{
        application::{
            key_operation_journal::{KeyOperationJournal, KeyOperationRecord, KeyOperationStage},
            key_provisioning_approval::{
                ExplicitKeyProvisioningApproval, KeyProvisioningAction, KeyProvisioningRequest,
            },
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

    #[derive(Clone, Copy, Debug)]
    struct FixedGenerator;

    impl KeyMaterialGenerator for FixedGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            Ok(Zeroizing::new([0x5a; 32]))
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum ReadBehavior {
        Normal,
        Fail,
        Mismatch,
    }

    type StoredKeys = Arc<Mutex<HashMap<(VaultId, KeyId), [u8; 32]>>>;

    #[derive(Clone, Debug)]
    struct FakeSecureStore {
        keys: StoredKeys,
        read_behavior: Arc<Mutex<ReadBehavior>>,
    }

    impl Default for FakeSecureStore {
        fn default() -> Self {
            Self {
                keys: Arc::new(Mutex::new(HashMap::new())),
                read_behavior: Arc::new(Mutex::new(ReadBehavior::Normal)),
            }
        }
    }

    impl FakeSecureStore {
        fn set_read_behavior(&self, behavior: ReadBehavior) {
            *self.read_behavior.lock().expect("behavior lock") = behavior;
        }

        fn key_count(&self) -> usize {
            self.keys.lock().expect("keys lock").len()
        }

        fn contains(&self, vault_id: VaultId, key_id: KeyId) -> bool {
            self.keys
                .lock()
                .expect("keys lock")
                .contains_key(&(vault_id, key_id))
        }
    }

    impl SecureKeyStore for FakeSecureStore {
        type Error = FakeSecureStoreError;

        fn create(
            &self,
            vault_id: VaultId,
            key_id: KeyId,
            material: &[u8; 32],
        ) -> Result<(), Self::Error> {
            match self
                .keys
                .lock()
                .expect("keys lock")
                .entry((vault_id, key_id))
            {
                Entry::Vacant(entry) => {
                    entry.insert(*material);
                    Ok(())
                }
                Entry::Occupied(_) => Err(FakeSecureStoreError::AlreadyExists),
            }
        }

        fn read(
            &self,
            vault_id: VaultId,
            key_id: KeyId,
        ) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            match *self.read_behavior.lock().expect("behavior lock") {
                ReadBehavior::Fail => return Err(FakeSecureStoreError::InjectedReadFailure),
                ReadBehavior::Normal | ReadBehavior::Mismatch => {}
            }
            let mut material = *self
                .keys
                .lock()
                .expect("keys lock")
                .get(&(vault_id, key_id))
                .ok_or(FakeSecureStoreError::Missing)?;
            if *self.read_behavior.lock().expect("behavior lock") == ReadBehavior::Mismatch {
                material[0] ^= 0xff;
            }
            Ok(Zeroizing::new(material))
        }
    }

    #[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
    enum FakeSecureStoreError {
        #[error("secure key already exists")]
        AlreadyExists,
        #[error("secure key is missing")]
        Missing,
        #[error("injected secure read failure")]
        InjectedReadFailure,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum RepositoryFault {
        Insert,
        Publish,
        Retire,
    }

    #[derive(Clone, Debug)]
    struct FaultRepository {
        inner: KeyMetadataStore,
        fault: Arc<Mutex<Option<RepositoryFault>>>,
    }

    impl FaultRepository {
        fn new(inner: KeyMetadataStore) -> Self {
            Self {
                inner,
                fault: Arc::new(Mutex::new(None)),
            }
        }

        fn inject(&self, fault: RepositoryFault) {
            *self.fault.lock().expect("fault lock") = Some(fault);
        }

        fn fail_if(&self, operation: RepositoryFault) -> Result<(), FaultRepositoryError> {
            let mut fault = self.fault.lock().expect("fault lock");
            if *fault == Some(operation) {
                *fault = None;
                return Err(FaultRepositoryError::Injected(operation));
            }
            Ok(())
        }
    }

    impl KeyLifecycleRepository for FaultRepository {
        type Error = FaultRepositoryError;

        fn insert_provisioning(&self, metadata: &KeyMetadata) -> Result<(), Self::Error> {
            self.fail_if(RepositoryFault::Insert)?;
            self.inner
                .insert_provisioning(metadata)
                .map_err(FaultRepositoryError::Store)
        }

        fn get(&self, key_id: KeyId) -> Result<Option<KeyMetadata>, Self::Error> {
            self.inner.get(key_id).map_err(FaultRepositoryError::Store)
        }

        fn active_pointer(
            &self,
            vault_id: VaultId,
            purpose: KeyPurpose,
        ) -> Result<Option<ActiveKeyPointer>, Self::Error> {
            self.inner
                .active_pointer(vault_id, purpose)
                .map_err(FaultRepositoryError::Store)
        }

        fn activate_and_compare_swap_pointer(
            &self,
            vault_id: VaultId,
            key_id: KeyId,
            expected_metadata_revision: u64,
            expected_generation: Option<u64>,
            changed_at: Timestamp,
        ) -> Result<ActiveKeyPointer, Self::Error> {
            self.fail_if(RepositoryFault::Publish)?;
            self.inner
                .activate_and_compare_swap_pointer(
                    vault_id,
                    key_id,
                    expected_metadata_revision,
                    expected_generation,
                    changed_at,
                )
                .map_err(FaultRepositoryError::Store)
        }

        fn compare_and_swap_state(
            &self,
            vault_id: VaultId,
            key_id: KeyId,
            expected_revision: u64,
            next_state: KeyState,
            changed_at: Timestamp,
        ) -> Result<KeyMetadata, Self::Error> {
            self.fail_if(RepositoryFault::Retire)?;
            self.inner
                .compare_and_swap_state(vault_id, key_id, expected_revision, next_state, changed_at)
                .map_err(FaultRepositoryError::Store)
        }
    }

    impl KeyOperationJournal for FaultRepository {
        fn begin_operation(&self, operation: &KeyOperationRecord) -> Result<(), Self::Error> {
            self.inner
                .begin_operation(operation)
                .map_err(FaultRepositoryError::Store)
        }

        fn advance_operation(
            &self,
            target_key_id: KeyId,
            expected: KeyOperationStage,
            next: KeyOperationStage,
            changed_at: Timestamp,
        ) -> Result<(), Self::Error> {
            self.inner
                .advance_operation(target_key_id, expected, next, changed_at)
                .map_err(FaultRepositoryError::Store)
        }

        fn incomplete_operations(
            &self,
            vault_id: VaultId,
        ) -> Result<Vec<KeyOperationRecord>, Self::Error> {
            self.inner
                .incomplete_operations(vault_id)
                .map_err(FaultRepositoryError::Store)
        }
    }

    #[derive(Debug, Error)]
    enum FaultRepositoryError {
        #[error("key metadata store failed: {0}")]
        Store(#[source] KeyMetadataStoreError),
        #[error("injected repository failure at {0:?}")]
        Injected(RepositoryFault),
    }

    fn timestamp(minute: u8) -> Timestamp {
        Timestamp::parse(&format!("2026-08-07T02:{minute:02}:00Z")).expect("timestamp")
    }

    fn approval(
        vault_id: VaultId,
        action: KeyProvisioningAction,
    ) -> ExplicitKeyProvisioningApproval {
        let request = KeyProvisioningRequest::new(vault_id, KeyPurpose::ProtectedIndex, action);
        request
            .confirm(&request.required_confirmation())
            .expect("explicit approval")
    }

    fn service(
        root: &TempDir,
    ) -> (
        KeyLifecycleService<FaultRepository, FakeSecureStore, FixedGenerator>,
        FaultRepository,
        FakeSecureStore,
    ) {
        let repository =
            FaultRepository::new(KeyMetadataStore::open(root.path()).expect("key metadata store"));
        let secure_store = FakeSecureStore::default();
        (
            KeyLifecycleService::new(repository.clone(), secure_store.clone(), FixedGenerator),
            repository,
            secure_store,
        )
    }

    #[test]
    fn provisions_create_only_key_after_read_back_verification() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();

        let provisioned = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect("provision");

        assert!(secure_store.contains(vault_id, provisioned.key_id()));
        assert_eq!(provisioned.active_pointer().generation(), 1);
        assert_eq!(
            repository
                .get(provisioned.key_id())
                .expect("metadata")
                .expect("present")
                .state(),
            KeyState::Active
        );
        assert!(matches!(
            service.provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(2),
                timestamp(3)
            ),
            Err(KeyLifecycleServiceError::ActiveKeyAlreadyExists { .. })
        ));
        assert_eq!(secure_store.key_count(), 1);
    }

    #[test]
    fn approval_action_mismatch_is_rejected_before_key_generation_or_storage() {
        let root = TempDir::new().expect("tempdir");
        let (service, _repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();

        assert!(matches!(
            service.provision(
                approval(vault_id, KeyProvisioningAction::Rotate),
                timestamp(0),
                timestamp(1)
            ),
            Err(KeyLifecycleServiceError::ApprovalActionMismatch {
                expected: KeyProvisioningAction::Provision,
                actual: KeyProvisioningAction::Rotate,
            })
        ));
        assert_eq!(secure_store.key_count(), 0);
    }

    #[test]
    fn read_back_failure_leaves_reviewable_secure_key_without_metadata() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();
        secure_store.set_read_behavior(ReadBehavior::Fail);

        let error = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect_err("read-back failure");
        let key_id = match error {
            KeyLifecycleServiceError::SecureReadBack { key_id, .. } => key_id,
            other => panic!("unexpected error: {other}"),
        };
        assert!(secure_store.contains(vault_id, key_id));
        assert_eq!(repository.get(key_id).expect("metadata"), None);
    }

    #[test]
    fn read_back_mismatch_never_publishes_metadata() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();
        secure_store.set_read_behavior(ReadBehavior::Mismatch);

        let error = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect_err("mismatch");
        let key_id = match error {
            KeyLifecycleServiceError::SecureReadBackMismatch(key_id) => key_id,
            other => panic!("unexpected error: {other}"),
        };
        assert!(secure_store.contains(vault_id, key_id));
        assert_eq!(repository.get(key_id).expect("metadata"), None);
    }

    #[test]
    fn metadata_insert_fault_leaves_reviewable_secure_key_without_metadata() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();
        repository.inject(RepositoryFault::Insert);

        let error = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect_err("insert fault");
        let key_id = match error {
            KeyLifecycleServiceError::MetadataInsert { key_id, .. } => key_id,
            other => panic!("unexpected error: {other}"),
        };
        assert!(secure_store.contains(vault_id, key_id));
        assert_eq!(repository.get(key_id).expect("metadata"), None);
    }

    #[test]
    fn publish_fault_keeps_key_in_provisioning_and_pointer_unchanged() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();
        repository.inject(RepositoryFault::Publish);

        let error = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect_err("publish fault");
        let key_id = match error {
            KeyLifecycleServiceError::Publish { key_id, .. } => key_id,
            other => panic!("unexpected error: {other}"),
        };
        assert!(secure_store.contains(vault_id, key_id));
        assert_eq!(
            repository
                .get(key_id)
                .expect("metadata")
                .expect("present")
                .state(),
            KeyState::Provisioning
        );
        assert_eq!(
            repository
                .active_pointer(vault_id, KeyPurpose::ProtectedIndex)
                .expect("pointer"),
            None
        );
    }

    #[test]
    fn rotation_moves_pointer_then_retires_previous_key() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, secure_store) = service(&root);
        let vault_id = VaultId::generate();
        let first = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect("first provision");

        let rotated = service
            .rotate(
                approval(vault_id, KeyProvisioningAction::Rotate),
                timestamp(2),
                timestamp(3),
                timestamp(4),
            )
            .expect("rotate");

        assert_eq!(rotated.previous_key_id(), first.key_id());
        assert_eq!(rotated.provisioned().active_pointer().generation(), 2);
        assert_eq!(secure_store.key_count(), 2);
        assert_eq!(
            repository
                .get(first.key_id())
                .expect("old metadata")
                .expect("present")
                .state(),
            KeyState::Retiring
        );
    }

    #[test]
    fn retirement_fault_reports_committed_rotation_without_reverting_pointer() {
        let root = TempDir::new().expect("tempdir");
        let (service, repository, _secure_store) = service(&root);
        let vault_id = VaultId::generate();
        let first = service
            .provision(
                approval(vault_id, KeyProvisioningAction::Provision),
                timestamp(0),
                timestamp(1),
            )
            .expect("first provision");
        repository.inject(RepositoryFault::Retire);

        let error = service
            .rotate(
                approval(vault_id, KeyProvisioningAction::Rotate),
                timestamp(2),
                timestamp(3),
                timestamp(4),
            )
            .expect_err("retirement fault");
        let new_pointer = match error {
            KeyLifecycleServiceError::RotationCommitted {
                previous_key_id,
                active_pointer,
                ..
            } => {
                assert_eq!(previous_key_id, first.key_id());
                active_pointer
            }
            other => panic!("unexpected error: {other}"),
        };
        assert_eq!(new_pointer.generation(), 2);
        assert_eq!(
            repository
                .active_pointer(vault_id, KeyPurpose::ProtectedIndex)
                .expect("pointer"),
            Some(new_pointer)
        );
        assert_eq!(
            repository
                .get(first.key_id())
                .expect("old metadata")
                .expect("present")
                .state(),
            KeyState::Active
        );
    }
}
