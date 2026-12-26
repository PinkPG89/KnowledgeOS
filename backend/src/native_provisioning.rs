use std::{fmt, path::Path, sync::Arc};

#[cfg(unix)]
use std::path::PathBuf;

use thiserror::Error;
use time::Duration;

use crate::{
    application::{
        key_lifecycle_service::KeyLifecycleService,
        local_provisioning_bootstrap::TrustedLocalProvisioningBootstrap,
        local_session_handoff::{
            LocalSessionGateway, LocalSessionHandoffConfigurationError,
            TrustedLocalSessionHandoffIssuer, local_session_handoff_pair,
        },
    },
    domain::knowledge_object::identity::{KeyId, VaultId},
    infrastructure::{
        guarded_os_keyring_store::{
            CredentialBackend, GuardedOsKeyringStore, GuardedOsSecretStoreError,
            is_native_keyring_supported,
        },
        key_metadata_store::{KeyMetadataStore, KeyMetadataStoreError},
        local_provisioning_token_store::LocalProvisioningTokenStore,
        os_random_challenge_generator::OsRandomChallengeGenerator,
        os_random_key_generator::OsRandomKeyGenerator,
        vault::VaultRoot,
        vault_identity_store::{ActiveVaultIdentity, VaultIdentityStore, VaultIdentityStoreError},
    },
    native_key_lifecycle_runtime::{NativeKeyLifecycleRuntime, OsNativeKeyLifecycleRuntime},
    native_provisioning_runtime::{
        NativeProvisioningRuntimeConfigurationError, OsNativeProvisioningRuntime,
    },
};

const DEFAULT_BLOCKING_LIMIT: usize = 2;
const DEFAULT_CHALLENGE_TTL: Duration = Duration::minutes(2);
const DEFAULT_MAX_OUTSTANDING_CHALLENGES: usize = 32;
const DEFAULT_HANDOFF_TTL: Duration = Duration::seconds(30);
const DEFAULT_SESSION_TTL: Duration = Duration::minutes(15);
const DEFAULT_MAX_PENDING_HANDOFFS: usize = 8;
const DEFAULT_MAX_LOCAL_SESSIONS: usize = 8;

pub type OsTrustedLocalSessionHandoffIssuer =
    TrustedLocalSessionHandoffIssuer<OsRandomChallengeGenerator>;
pub type OsLocalSessionGateway = LocalSessionGateway<OsRandomChallengeGenerator>;

/// Native provisioning에 필요한 durable identity와 lazy credential adapter를 조립합니다.
///
/// 생성 과정은 identity record와 lock file만 준비합니다. OS credential read/write와 key
/// provisioning은 수행하지 않습니다.
#[derive(Clone)]
pub struct NativeProvisioningResources {
    #[cfg(unix)]
    state_root: PathBuf,
    identity: ActiveVaultIdentity,
    token_store: LocalProvisioningTokenStore,
    trusted_bootstrap: TrustedLocalProvisioningBootstrap<LocalProvisioningTokenStore>,
    runtime: OsNativeProvisioningRuntime,
    key_lifecycle_runtime: OsNativeKeyLifecycleRuntime,
    #[cfg_attr(not(unix), allow(dead_code))]
    trusted_session_issuer: OsTrustedLocalSessionHandoffIssuer,
    session_gateway: OsLocalSessionGateway,
}

impl NativeProvisioningResources {
    /// active Vault와 state root에 결합된 native provisioning resource를 준비합니다.
    ///
    /// # Errors
    ///
    /// Vault identity가 손상됐거나 다른 canonical Vault에 속하거나, native credential adapter의
    /// lock을 안전하게 준비할 수 없으면 fail-closed합니다.
    pub fn prepare(
        state_root: impl AsRef<Path>,
        vault: &VaultRoot,
    ) -> Result<Self, NativeProvisioningResourcesError> {
        if !is_native_keyring_supported() {
            return Err(NativeProvisioningResourcesError::Credential(
                GuardedOsSecretStoreError::UnsupportedPlatform,
            ));
        }
        let identity_store = VaultIdentityStore::open(state_root.as_ref(), vault.canonical_path())?;
        let identity = identity_store.load_or_create()?;
        let token_store = LocalProvisioningTokenStore::new(
            identity.vault_id(),
            identity.provisioning_token_id(),
            identity_store.state_root(),
        )?;
        let key_store =
            GuardedOsKeyringStore::new(identity.vault_id(), identity_store.state_root())?;
        Self::compose(
            identity_store.state_root(),
            identity,
            token_store,
            key_store,
        )
    }

    /// 명시적 [`CredentialBackend`]를 주입해 native provisioning resource를 조립합니다.
    ///
    /// 운영 기동 경로는 OS 지원 정책을 강제하는 [`Self::prepare`]를 사용합니다. 이 생성자는
    /// 플랫폼 독립 계약 테스트에서 OS 실저장소 대신 대역 백엔드를 주입할 때 사용합니다.
    ///
    /// # Errors
    ///
    /// Vault identity, metadata store, 또는 lock file을 안전하게 준비할 수 없으면 fail-closed합니다.
    pub fn prepare_with_credential_backend(
        state_root: impl AsRef<Path>,
        vault: &VaultRoot,
        backend: Arc<dyn CredentialBackend>,
    ) -> Result<Self, NativeProvisioningResourcesError> {
        let identity_store = VaultIdentityStore::open(state_root.as_ref(), vault.canonical_path())?;
        let identity = identity_store.load_or_create()?;
        let token_store = LocalProvisioningTokenStore::with_backend(
            identity.vault_id(),
            identity.provisioning_token_id(),
            identity_store.state_root(),
            backend.clone(),
        )?;
        let key_store = GuardedOsKeyringStore::with_backend(
            identity.vault_id(),
            identity_store.state_root(),
            backend,
        )?;
        Self::compose(
            identity_store.state_root(),
            identity,
            token_store,
            key_store,
        )
    }

    fn compose(
        state_root: &Path,
        identity: ActiveVaultIdentity,
        token_store: LocalProvisioningTokenStore,
        key_store: GuardedOsKeyringStore,
    ) -> Result<Self, NativeProvisioningResourcesError> {
        let runtime = OsNativeProvisioningRuntime::new(
            identity.vault_id(),
            token_store.clone(),
            OsRandomChallengeGenerator,
            DEFAULT_BLOCKING_LIMIT,
            DEFAULT_CHALLENGE_TTL,
            DEFAULT_MAX_OUTSTANDING_CHALLENGES,
        )?;
        let key_metadata = KeyMetadataStore::open(state_root)?;
        let key_lifecycle_runtime = NativeKeyLifecycleRuntime::new(
            KeyLifecycleService::new(key_metadata, key_store, OsRandomKeyGenerator),
            DEFAULT_BLOCKING_LIMIT,
        )
        .map_err(NativeProvisioningResourcesError::LifecycleRuntime)?;
        let trusted_bootstrap = TrustedLocalProvisioningBootstrap::new(
            identity.vault_id(),
            token_store.clone(),
            DEFAULT_BLOCKING_LIMIT,
        )?;
        let (trusted_session_issuer, session_gateway) = local_session_handoff_pair(
            identity.vault_id(),
            OsRandomChallengeGenerator,
            DEFAULT_HANDOFF_TTL,
            DEFAULT_SESSION_TTL,
            DEFAULT_MAX_PENDING_HANDOFFS,
            DEFAULT_MAX_LOCAL_SESSIONS,
        )?;
        Ok(Self {
            #[cfg(unix)]
            state_root: state_root.to_path_buf(),
            identity,
            token_store,
            trusted_bootstrap,
            runtime,
            key_lifecycle_runtime,
            trusted_session_issuer,
            session_gateway,
        })
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.identity.vault_id()
    }

    #[must_use]
    pub const fn provisioning_token_id(&self) -> KeyId {
        self.identity.provisioning_token_id()
    }

    #[must_use]
    pub const fn token_store(&self) -> &LocalProvisioningTokenStore {
        &self.token_store
    }

    /// Trusted native command 전용 bootstrap service입니다. HTTP adapter에서 호출하지 않습니다.
    #[must_use]
    pub const fn trusted_bootstrap(
        &self,
    ) -> &TrustedLocalProvisioningBootstrap<LocalProvisioningTokenStore> {
        &self.trusted_bootstrap
    }

    #[must_use]
    pub const fn runtime(&self) -> &OsNativeProvisioningRuntime {
        &self.runtime
    }

    #[must_use]
    pub const fn key_lifecycle_runtime(&self) -> &OsNativeKeyLifecycleRuntime {
        &self.key_lifecycle_runtime
    }

    /// HTTP adapter가 handoff 교환과 session 인증에 사용할 수 있는 제한된 facade입니다.
    #[must_use]
    pub const fn session_gateway(&self) -> &OsLocalSessionGateway {
        &self.session_gateway
    }

    /// Unix 계열 private IPC listener를 active Vault와 canonical state root에 결합합니다.
    ///
    /// # Errors
    ///
    /// IPC directory/socket이 private하지 않거나 기존 endpoint와 충돌하면 fail-closed합니다.
    #[cfg(unix)]
    pub fn bind_local_session_ipc(
        &self,
    ) -> Result<
        crate::infrastructure::local_session_handoff_ipc::UnixLocalSessionHandoffServer<
            OsRandomChallengeGenerator,
        >,
        crate::infrastructure::local_session_handoff_ipc::UnixLocalSessionHandoffBindError,
    > {
        crate::infrastructure::local_session_handoff_ipc::UnixLocalSessionHandoffServer::bind(
            &self.state_root,
            self.trusted_session_issuer.clone(),
        )
    }
}

impl fmt::Debug for NativeProvisioningResources {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeProvisioningResources")
            .field("vault_id", &self.vault_id())
            .field("provisioning_token_id", &self.provisioning_token_id())
            .field("credential", &"[LAZY; REDACTED]")
            .field("trusted_bootstrap", &self.trusted_bootstrap)
            .field("runtime", &self.runtime)
            .field("key_lifecycle_runtime", &self.key_lifecycle_runtime)
            .field("session_gateway", &self.session_gateway)
            .field("trusted_session_issuer", &"[PRIVATE IPC ONLY]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub enum NativeProvisioningResourcesError {
    #[error("native provisioning Vault identity is unavailable")]
    Identity(#[from] VaultIdentityStoreError),
    #[error("native provisioning credential adapter is unavailable")]
    Credential(#[from] GuardedOsSecretStoreError),
    #[error("native key lifecycle metadata is unavailable")]
    KeyMetadata(#[from] KeyMetadataStoreError),
    #[error("native provisioning runtime configuration is invalid")]
    Runtime(#[from] NativeProvisioningRuntimeConfigurationError),
    #[error("native key lifecycle runtime configuration is invalid")]
    LifecycleRuntime(
        #[source]
        crate::bounded_blocking::BoundedBlockingExecutorConfigurationError,
    ),
    #[error("native provisioning bootstrap configuration is invalid")]
    Bootstrap(#[from] crate::application::local_provisioning_bootstrap::TrustedLocalProvisioningBootstrapConfigurationError),
    #[error("native local session configuration is invalid")]
    Session(#[from] LocalSessionHandoffConfigurationError),
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Arc};

    use tempfile::TempDir;
    use time::Duration;

    use super::{NativeProvisioningResources, NativeProvisioningResourcesError};
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    use crate::infrastructure::guarded_os_keyring_store::GuardedOsSecretStoreError;
    use crate::infrastructure::{
        guarded_os_keyring_store::InMemoryCredentialBackend, vault::VaultRoot,
        vault_identity_store::VaultIdentityStoreError,
    };

    #[test]
    fn prepares_stable_identity_and_lazy_token_locator_without_secret_output() {
        let root = TempDir::new().expect("root");
        let vault_path = root.path().join("vault");
        let state_root = root.path().join("state");
        fs::create_dir(&vault_path).expect("Vault");
        let vault = VaultRoot::open(&vault_path).expect("Vault root");
        let backend = Arc::new(InMemoryCredentialBackend::default());

        let first = NativeProvisioningResources::prepare_with_credential_backend(
            &state_root,
            &vault,
            backend.clone(),
        )
        .expect("first resources");
        let second = NativeProvisioningResources::prepare_with_credential_backend(
            &state_root,
            &vault,
            backend,
        )
        .expect("second resources");
        assert_eq!(first.vault_id(), second.vault_id());
        assert_eq!(
            first.provisioning_token_id(),
            second.provisioning_token_id()
        );
        assert_eq!(first.token_store().vault_id(), first.vault_id());
        assert_eq!(
            first.token_store().token_id(),
            first.provisioning_token_id()
        );
        assert_eq!(first.runtime().blocking_limit(), 2);
        assert_eq!(first.key_lifecycle_runtime().blocking_limit(), 2);
        assert_eq!(first.trusted_bootstrap().blocking_limit(), 2);
        assert_eq!(first.trusted_bootstrap().vault_id(), first.vault_id());
        assert_eq!(first.runtime().vault_id(), first.vault_id());
        assert_eq!(first.runtime().challenge_ttl(), Duration::minutes(2));
        assert_eq!(first.runtime().max_outstanding_challenges(), 32);
        assert_eq!(first.session_gateway().vault_id(), first.vault_id());
        assert_eq!(first.session_gateway().session_ttl(), Duration::minutes(15));
        assert_eq!(first.session_gateway().max_sessions(), 8);
        assert_eq!(
            first.trusted_session_issuer.handoff_ttl(),
            Duration::seconds(30)
        );
        assert_eq!(first.trusted_session_issuer.max_pending_handoffs(), 8);
        let debug = format!("{first:?}");
        assert!(debug.contains("[LAZY; REDACTED]"));
        assert!(!debug.contains("io.knowledgeos.local-provisioning"));
        assert!(state_root.join("vault-identity.json").is_file());
        assert!(state_root.join("keyring-write.lock").is_file());
        assert!(state_root.join("key-metadata.sqlite").is_file());
    }

    #[test]
    fn mismatched_vault_binding_disables_composition_without_replacement() {
        let root = TempDir::new().expect("root");
        let first_path = root.path().join("first");
        let second_path = root.path().join("second");
        let state_root = root.path().join("state");
        fs::create_dir(&first_path).expect("first");
        fs::create_dir(&second_path).expect("second");
        let first = VaultRoot::open(&first_path).expect("first Vault");
        let second = VaultRoot::open(&second_path).expect("second Vault");
        let backend = Arc::new(InMemoryCredentialBackend::default());
        NativeProvisioningResources::prepare_with_credential_backend(
            &state_root,
            &first,
            backend.clone(),
        )
        .expect("first resources");
        let record = fs::read(state_root.join("vault-identity.json")).expect("record");

        assert!(matches!(
            NativeProvisioningResources::prepare_with_credential_backend(
                &state_root,
                &second,
                backend,
            ),
            Err(NativeProvisioningResourcesError::Identity(
                VaultIdentityStoreError::VaultBindingMismatch
            ))
        ));
        assert_eq!(
            fs::read(state_root.join("vault-identity.json")).expect("unchanged"),
            record
        );
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    #[test]
    fn unsupported_platform_disables_native_provisioning_without_creating_state() {
        let root = TempDir::new().expect("root");
        let vault_path = root.path().join("vault");
        let state_root = root.path().join("state");
        fs::create_dir(&vault_path).expect("Vault");
        let vault = VaultRoot::open(&vault_path).expect("Vault root");

        assert!(matches!(
            NativeProvisioningResources::prepare(&state_root, &vault),
            Err(NativeProvisioningResourcesError::Credential(
                GuardedOsSecretStoreError::UnsupportedPlatform
            ))
        ));
        assert!(!state_root.join("vault-identity.json").exists());
        assert!(!state_root.join("keyring-write.lock").exists());
        assert!(!state_root.join("key-metadata.sqlite").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn native_os_prepare_initializes_real_keyring_adapter_lazily() {
        let root = TempDir::new().expect("root");
        let vault_path = root.path().join("vault");
        let state_root = root.path().join("state");
        fs::create_dir(&vault_path).expect("Vault");
        let vault = VaultRoot::open(&vault_path).expect("Vault root");

        let prepared =
            NativeProvisioningResources::prepare(&state_root, &vault).expect("native resources");
        assert!(state_root.join("vault-identity.json").is_file());
        assert!(state_root.join("keyring-write.lock").is_file());
        assert!(state_root.join("key-metadata.sqlite").is_file());
        assert_eq!(prepared.token_store().vault_id(), prepared.vault_id());
    }
}
