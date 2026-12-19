use std::{error::Error as StdError, fmt, path::Path};

use thiserror::Error;
use zeroize::Zeroizing;

use crate::{
    application::{
        key_lifecycle_service::KeyMaterialGenerator,
        local_provisioning_bootstrap::LocalProvisioningTokenBootstrap,
        local_provisioning_token::LocalProvisioningTokenSource,
    },
    domain::knowledge_object::identity::{KeyId, VaultId},
};

use super::guarded_os_keyring_store::{GuardedOsSecretStore, GuardedOsSecretStoreError};
use super::os_random_key_generator::OsRandomKeyGenerator;

const SERVICE_NAME: &str = "io.knowledgeos.local-provisioning";

/// Local provisioning bearer token을 Vault encryption key와 분리된 OS credential namespace에
/// create-only로 bootstrap합니다.
#[derive(Clone)]
pub struct LocalProvisioningTokenStore {
    vault_id: VaultId,
    token_id: KeyId,
    secure_store: GuardedOsSecretStore,
}

impl LocalProvisioningTokenStore {
    /// identity record가 지정한 Vault와 token locator에 store를 결합합니다.
    ///
    /// 생성자는 lock file만 준비하며 OS credential을 읽거나 쓰지 않습니다.
    ///
    /// # Errors
    ///
    /// 현재 플랫폼이나 state root에서 guarded OS credential store를 준비할 수 없으면 실패합니다.
    pub fn new(
        vault_id: VaultId,
        token_id: KeyId,
        state_root: impl AsRef<Path>,
    ) -> Result<Self, GuardedOsSecretStoreError> {
        let secure_store = GuardedOsSecretStore::new(vault_id, state_root, SERVICE_NAME)?;
        Ok(Self {
            vault_id,
            token_id,
            secure_store,
        })
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn token_id(&self) -> KeyId {
        self.token_id
    }

    /// 기존 token을 읽거나 없을 때만 OS CSPRNG token을 생성해 create-only로 기록합니다.
    ///
    /// 별도 프로세스가 preflight 이후 먼저 생성하면 해당 프로세스가 publish한 token을 다시 읽습니다.
    /// 기존 credential을 덮어쓰거나 token 값을 log/file에 기록하지 않습니다.
    ///
    /// # Errors
    ///
    /// entropy, credential read/create/read-back 검증이 실패하면 단계별 오류를 반환합니다.
    pub fn load_or_create<G>(
        &self,
        generator: &G,
    ) -> Result<Zeroizing<[u8; 32]>, LocalProvisioningTokenStoreError<G::Error>>
    where
        G: KeyMaterialGenerator,
    {
        match self.load() {
            Ok(existing) => return Ok(existing),
            Err(GuardedOsSecretStoreError::MissingKey) => {}
            Err(source) => return Err(LocalProvisioningTokenStoreError::Read(source)),
        }

        let generated = generator
            .generate()
            .map_err(LocalProvisioningTokenStoreError::Generate)?;
        match self
            .secure_store
            .create(self.vault_id, self.token_id, &generated)
        {
            Ok(()) => Ok(generated),
            Err(GuardedOsSecretStoreError::KeyAlreadyExists(_)) => self
                .secure_store
                .read(self.vault_id, self.token_id)
                .map_err(LocalProvisioningTokenStoreError::ConcurrentRead),
            Err(source) => Err(LocalProvisioningTokenStoreError::Create(source)),
        }
    }

    /// 지정된 [`super::guarded_os_keyring_store::CredentialBackend`]를 주입해 token store를 생성합니다.
    ///
    /// 운영 코드는 [`Self::new`]를 사용하며, 이 생성자는 플랫폼 독립 계약 테스트에서 사용합니다.
    ///
    /// # Errors
    ///
    /// state root나 lock file을 안전하게 준비할 수 없으면 실패합니다.
    pub fn with_backend(
        vault_id: VaultId,
        token_id: KeyId,
        state_root: impl AsRef<Path>,
        backend: std::sync::Arc<dyn super::guarded_os_keyring_store::CredentialBackend>,
    ) -> Result<Self, GuardedOsSecretStoreError> {
        let secure_store = GuardedOsSecretStore::with_service_and_backend(
            vault_id,
            state_root,
            SERVICE_NAME,
            backend,
        )?;
        Ok(Self {
            vault_id,
            token_id,
            secure_store,
        })
    }
}

impl LocalProvisioningTokenSource for LocalProvisioningTokenStore {
    type Error = GuardedOsSecretStoreError;

    fn load(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
        self.secure_store.read(self.vault_id, self.token_id)
    }
}

impl LocalProvisioningTokenBootstrap for LocalProvisioningTokenStore {
    type Error =
        LocalProvisioningTokenStoreError<<OsRandomKeyGenerator as KeyMaterialGenerator>::Error>;

    fn ensure_initialized(&self) -> Result<(), Self::Error> {
        let token = self.load_or_create(&OsRandomKeyGenerator)?;
        drop(token);
        Ok(())
    }
}

impl fmt::Debug for LocalProvisioningTokenStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalProvisioningTokenStore")
            .field("vault_id", &self.vault_id)
            .field("token_id", &self.token_id)
            .field("credential", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Error)]
pub enum LocalProvisioningTokenStoreError<G>
where
    G: StdError + 'static,
{
    #[error("local provisioning token read failed")]
    Read(#[source] GuardedOsSecretStoreError),
    #[error("local provisioning token generation failed")]
    Generate(#[source] G),
    #[error("local provisioning token create or verification failed")]
    Create(#[source] GuardedOsSecretStoreError),
    #[error("concurrent local provisioning token publish could not be read")]
    ConcurrentRead(#[source] GuardedOsSecretStoreError),
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, hash_map::Entry},
        convert::Infallible,
        sync::{Arc, Barrier, Mutex},
        thread,
    };

    use tempfile::TempDir;
    use thiserror::Error;
    use zeroize::Zeroizing;

    use super::{LocalProvisioningTokenStore, LocalProvisioningTokenStoreError, SERVICE_NAME};
    use crate::{
        application::key_lifecycle_service::KeyMaterialGenerator,
        domain::knowledge_object::identity::{KeyId, VaultId},
        infrastructure::guarded_os_keyring_store::{CredentialBackend, GuardedOsKeyringStoreError},
    };

    type Secrets = Arc<Mutex<HashMap<(String, String), Vec<u8>>>>;

    #[derive(Debug, Default)]
    struct FakeBackend {
        secrets: Secrets,
        writes: Mutex<usize>,
    }

    impl CredentialBackend for FakeBackend {
        fn read_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<Zeroizing<Vec<u8>>, GuardedOsKeyringStoreError> {
            self.secrets
                .lock()
                .expect("secrets")
                .get(&(service.to_owned(), account.to_owned()))
                .cloned()
                .map(Zeroizing::new)
                .ok_or(GuardedOsKeyringStoreError::MissingKey)
        }

        fn write_secret(
            &self,
            service: &str,
            account: &str,
            material: &[u8],
        ) -> Result<(), GuardedOsKeyringStoreError> {
            *self.writes.lock().expect("writes") += 1;
            match self
                .secrets
                .lock()
                .expect("secrets")
                .entry((service.to_owned(), account.to_owned()))
            {
                Entry::Vacant(entry) => {
                    entry.insert(material.to_vec());
                    Ok(())
                }
                Entry::Occupied(_) => Err(GuardedOsKeyringStoreError::PlatformFailure),
            }
        }

        fn delete_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<(), GuardedOsKeyringStoreError> {
            self.secrets
                .lock()
                .expect("secrets")
                .remove(&(service.to_owned(), account.to_owned()))
                .map(|_| ())
                .ok_or(GuardedOsKeyringStoreError::MissingKey)
        }
    }

    #[derive(Clone, Copy, Debug)]
    struct FixedGenerator([u8; 32]);

    impl KeyMaterialGenerator for FixedGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            Ok(Zeroizing::new(self.0))
        }
    }

    #[derive(Clone, Copy, Debug)]
    struct FailingGenerator;

    #[derive(Clone, Copy, Debug, Error)]
    #[error("entropy failed")]
    struct EntropyError;

    impl KeyMaterialGenerator for FailingGenerator {
        type Error = EntropyError;

        fn generate(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            Err(EntropyError)
        }
    }

    fn store(
        root: &TempDir,
        backend: Arc<FakeBackend>,
    ) -> (LocalProvisioningTokenStore, VaultId, KeyId) {
        let vault_id = VaultId::generate();
        let token_id = KeyId::generate();
        (
            LocalProvisioningTokenStore::with_backend(vault_id, token_id, root.path(), backend)
                .expect("store"),
            vault_id,
            token_id,
        )
    }

    #[test]
    fn creates_once_in_dedicated_service_and_loads_without_regeneration() {
        let root = TempDir::new().expect("root");
        let backend = Arc::new(FakeBackend::default());
        let (store, vault_id, token_id) = store(&root, backend.clone());
        let account = format!("{vault_id}:{token_id}");
        backend.secrets.lock().expect("secrets").insert(
            ("io.knowledgeos.secure-vault".to_owned(), account),
            vec![0x99; 32],
        );
        let token = store
            .load_or_create(&FixedGenerator([0x35; 32]))
            .expect("create");
        assert_eq!(&*token, &[0x35; 32]);
        assert_eq!(store.vault_id(), vault_id);
        assert_eq!(store.token_id(), token_id);

        let existing = store
            .load_or_create(&FailingGenerator)
            .expect("existing token does not generate");
        assert_eq!(&*existing, &[0x35; 32]);
        assert_eq!(*backend.writes.lock().expect("writes"), 1);
        let keys = backend.secrets.lock().expect("secrets");
        assert_eq!(keys.len(), 2);
        assert!(keys.keys().any(|(service, _)| service == SERVICE_NAME));
    }

    #[test]
    fn generation_failure_does_not_write() {
        let root = TempDir::new().expect("root");
        let backend = Arc::new(FakeBackend::default());
        let (store, _, _) = store(&root, backend.clone());
        assert!(matches!(
            store.load_or_create(&FailingGenerator),
            Err(LocalProvisioningTokenStoreError::Generate(EntropyError))
        ));
        assert_eq!(*backend.writes.lock().expect("writes"), 0);
    }

    #[test]
    fn separate_instances_converge_on_one_cross_process_guarded_token() {
        let root = TempDir::new().expect("root");
        let backend = Arc::new(FakeBackend::default());
        let vault_id = VaultId::generate();
        let token_id = KeyId::generate();
        let first = LocalProvisioningTokenStore::with_backend(
            vault_id,
            token_id,
            root.path(),
            backend.clone(),
        )
        .expect("first");
        let second = LocalProvisioningTokenStore::with_backend(
            vault_id,
            token_id,
            root.path(),
            backend.clone(),
        )
        .expect("second");
        let barrier = Arc::new(Barrier::new(2));
        let handles = [(first, [0x41; 32]), (second, [0x52; 32])]
            .into_iter()
            .map(|(store, material)| {
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    store
                        .load_or_create(&FixedGenerator(material))
                        .expect("bootstrap")
                })
            })
            .collect::<Vec<_>>();
        let values = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread"))
            .collect::<Vec<_>>();

        assert_eq!(&*values[0], &*values[1]);
        assert_eq!(*backend.writes.lock().expect("writes"), 1);
    }

    #[test]
    fn debug_does_not_expose_token_material_or_backend() {
        let root = TempDir::new().expect("root");
        let backend = Arc::new(FakeBackend::default());
        let (store, _, _) = store(&root, backend);
        let debug = format!("{store:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("FakeBackend"));
    }
}
