use std::{fmt, path::Path};

use thiserror::Error;
use time::Duration;

use crate::{
    application::local_provisioning_bootstrap::TrustedLocalProvisioningBootstrap,
    domain::knowledge_object::identity::{KeyId, VaultId},
    infrastructure::{
        guarded_os_keyring_store::GuardedOsSecretStoreError,
        local_provisioning_token_store::LocalProvisioningTokenStore,
        vault::VaultRoot,
        vault_identity_store::{ActiveVaultIdentity, VaultIdentityStore, VaultIdentityStoreError},
    },
    native_provisioning_runtime::{
        NativeProvisioningRuntimeConfigurationError, OsNativeProvisioningRuntime,
    },
};

const DEFAULT_BLOCKING_LIMIT: usize = 2;
const DEFAULT_CHALLENGE_TTL: Duration = Duration::minutes(2);
const DEFAULT_MAX_OUTSTANDING_CHALLENGES: usize = 32;

/// Native provisioning에 필요한 durable identity와 lazy credential adapter를 조립합니다.
///
/// 생성 과정은 identity record와 lock file만 준비합니다. OS credential read/write와 key
/// provisioning은 수행하지 않습니다.
#[derive(Clone)]
pub struct NativeProvisioningResources {
    identity: ActiveVaultIdentity,
    token_store: LocalProvisioningTokenStore,
    trusted_bootstrap: TrustedLocalProvisioningBootstrap<LocalProvisioningTokenStore>,
    runtime: OsNativeProvisioningRuntime,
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
        let identity_store = VaultIdentityStore::open(state_root.as_ref(), vault.canonical_path())?;
        let identity = identity_store.load_or_create()?;
        let token_store = LocalProvisioningTokenStore::new(
            identity.vault_id(),
            identity.provisioning_token_id(),
            identity_store.state_root(),
        )?;
        let runtime = OsNativeProvisioningRuntime::new(
            identity.vault_id(),
            token_store.clone(),
            crate::infrastructure::os_random_challenge_generator::OsRandomChallengeGenerator,
            DEFAULT_BLOCKING_LIMIT,
            DEFAULT_CHALLENGE_TTL,
            DEFAULT_MAX_OUTSTANDING_CHALLENGES,
        )?;
        let trusted_bootstrap = TrustedLocalProvisioningBootstrap::new(
            identity.vault_id(),
            token_store.clone(),
            DEFAULT_BLOCKING_LIMIT,
        )?;
        Ok(Self {
            identity,
            token_store,
            trusted_bootstrap,
            runtime,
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
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub enum NativeProvisioningResourcesError {
    #[error("native provisioning Vault identity is unavailable")]
    Identity(#[from] VaultIdentityStoreError),
    #[error("native provisioning credential adapter is unavailable")]
    Credential(#[from] GuardedOsSecretStoreError),
    #[error("native provisioning runtime configuration is invalid")]
    Runtime(#[from] NativeProvisioningRuntimeConfigurationError),
    #[error("native provisioning bootstrap configuration is invalid")]
    Bootstrap(#[from] crate::application::local_provisioning_bootstrap::TrustedLocalProvisioningBootstrapConfigurationError),
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use time::Duration;

    use super::{NativeProvisioningResources, NativeProvisioningResourcesError};
    use crate::infrastructure::{vault::VaultRoot, vault_identity_store::VaultIdentityStoreError};

    #[test]
    fn prepares_stable_identity_and_lazy_token_locator_without_secret_output() {
        let root = TempDir::new().expect("root");
        let vault_path = root.path().join("vault");
        let state_root = root.path().join("state");
        fs::create_dir(&vault_path).expect("Vault");
        let vault = VaultRoot::open(&vault_path).expect("Vault root");

        let first =
            NativeProvisioningResources::prepare(&state_root, &vault).expect("first resources");
        let second =
            NativeProvisioningResources::prepare(&state_root, &vault).expect("second resources");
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
        assert_eq!(first.trusted_bootstrap().blocking_limit(), 2);
        assert_eq!(first.trusted_bootstrap().vault_id(), first.vault_id());
        assert_eq!(first.runtime().vault_id(), first.vault_id());
        assert_eq!(first.runtime().challenge_ttl(), Duration::minutes(2));
        assert_eq!(first.runtime().max_outstanding_challenges(), 32);
        let debug = format!("{first:?}");
        assert!(debug.contains("[LAZY; REDACTED]"));
        assert!(!debug.contains("io.knowledgeos.local-provisioning"));
        assert!(state_root.join("vault-identity.json").is_file());
        assert!(state_root.join("keyring-write.lock").is_file());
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
        NativeProvisioningResources::prepare(&state_root, &first).expect("first resources");
        let record = fs::read(state_root.join("vault-identity.json")).expect("record");

        assert!(matches!(
            NativeProvisioningResources::prepare(&state_root, &second),
            Err(NativeProvisioningResourcesError::Identity(
                VaultIdentityStoreError::VaultBindingMismatch
            ))
        ));
        assert_eq!(
            fs::read(state_root.join("vault-identity.json")).expect("unchanged"),
            record
        );
    }
}
