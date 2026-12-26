use std::{
    collections::HashMap,
    fmt, fs,
    fs::{File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use fs4::FileExt;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::{
    application::{
        key_lifecycle_service::SecureKeyStore,
        key_operation_reconciliation::{
            ExactSecureKeyDelete, ExactSecureKeyProbe, SecureKeyDeleteResult, SecureKeyProbeResult,
        },
    },
    domain::knowledge_object::identity::{KeyId, VaultId},
};

const SERVICE_NAME: &str = "io.knowledgeos.secure-vault";
const LOCK_FILE_NAME: &str = "keyring-write.lock";
const KEY_BYTES: usize = 32;

/// 현재 실행 플랫폼이 공식 OS credential store(Linux Secret Service, Windows Credential Manager)를
/// 지원하는지 반환합니다.
///
/// macOS를 포함한 미지원 OS에서는 보호 기능을 fail-closed로 비활성화합니다.
#[must_use]
pub const fn is_native_keyring_supported() -> bool {
    cfg!(any(target_os = "linux", target_os = "windows"))
}

/// `KnowledgeOS` 프로세스가 수행하는 OS credential write를 하나로 직렬화하는 내부 core입니다.
///
/// `keyring`의 write API는 기존 locator를 교체하므로 lock 내부에서 먼저 존재 여부를 확인합니다.
/// 동일 state root를 사용하는 `KnowledgeOS` backend와 local command 사이에는 create-only를
/// 보장합니다. OS credential store를 직접 수정하는 외부 프로그램은 이 advisory lock에 참여하지
/// 않으므로 별도 threat boundary입니다.
#[derive(Clone)]
pub(super) struct GuardedOsSecretStore {
    vault_id: VaultId,
    service_name: &'static str,
    lock_path: PathBuf,
    backend: Arc<dyn CredentialBackend>,
}

impl GuardedOsSecretStore {
    pub(super) fn new(
        vault_id: VaultId,
        state_root: impl AsRef<Path>,
        service_name: &'static str,
    ) -> Result<Self, GuardedOsKeyringStoreError> {
        if !is_native_keyring_supported() {
            return Err(GuardedOsKeyringStoreError::UnsupportedPlatform);
        }
        Self::with_service_and_backend(
            vault_id,
            state_root,
            service_name,
            Arc::new(NativeCredentialBackend),
        )
    }

    pub(super) const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    pub(super) fn lock_path(&self) -> &Path {
        &self.lock_path
    }

    fn account_name(&self, key_id: KeyId) -> String {
        format!("{}:{key_id}", self.vault_id)
    }

    pub(super) fn read(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<Zeroizing<[u8; 32]>, GuardedOsKeyringStoreError> {
        if vault_id != self.vault_id {
            return Err(GuardedOsKeyringStoreError::VaultMismatch {
                expected: self.vault_id,
                actual: vault_id,
            });
        }
        let account = self.account_name(key_id);
        let secret = self.backend.read_secret(self.service_name, &account)?;
        if secret.len() != KEY_BYTES {
            return Err(GuardedOsKeyringStoreError::InvalidStoredKeyLength {
                actual: secret.len(),
            });
        }
        let mut key = Zeroizing::new([0_u8; KEY_BYTES]);
        key.copy_from_slice(&secret);
        Ok(key)
    }

    pub(super) fn with_service_and_backend(
        vault_id: VaultId,
        state_root: impl AsRef<Path>,
        service_name: &'static str,
        backend: Arc<dyn CredentialBackend>,
    ) -> Result<Self, GuardedOsKeyringStoreError> {
        let state_root = prepare_state_root(state_root.as_ref())?;
        let lock_path = state_root.join(LOCK_FILE_NAME);
        prepare_lock_file(&lock_path)?;
        Ok(Self {
            vault_id,
            service_name,
            lock_path,
            backend,
        })
    }

    pub(super) fn create(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        material: &[u8; KEY_BYTES],
    ) -> Result<(), GuardedOsKeyringStoreError> {
        if vault_id != self.vault_id {
            return Err(GuardedOsKeyringStoreError::VaultMismatch {
                expected: self.vault_id,
                actual: vault_id,
            });
        }
        let lock_file = open_lock_file(&self.lock_path)?;
        FileExt::lock(&lock_file).map_err(|source| GuardedOsKeyringStoreError::Lock {
            path: self.lock_path.clone(),
            source,
        })?;

        let account = self.account_name(key_id);
        match self.backend.read_secret(self.service_name, &account) {
            Ok(_) => return Err(GuardedOsKeyringStoreError::KeyAlreadyExists(key_id)),
            Err(GuardedOsKeyringStoreError::MissingKey) => {}
            Err(error) => return Err(error),
        }
        self.backend
            .write_secret(self.service_name, &account, material)?;
        let verified = self.read(vault_id, key_id)?;
        if verified.as_ref() != material {
            return Err(GuardedOsKeyringStoreError::WriteVerificationMismatch(
                key_id,
            ));
        }
        Ok(())
    }

    pub(super) fn delete_exact(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<SecureKeyDeleteResult, GuardedOsKeyringStoreError> {
        if vault_id != self.vault_id {
            return Err(GuardedOsKeyringStoreError::VaultMismatch {
                expected: self.vault_id,
                actual: vault_id,
            });
        }
        let lock_file = open_lock_file(&self.lock_path)?;
        FileExt::lock(&lock_file).map_err(|source| GuardedOsKeyringStoreError::Lock {
            path: self.lock_path.clone(),
            source,
        })?;
        let account = self.account_name(key_id);
        match self.backend.read_secret(self.service_name, &account) {
            Ok(material) => drop(material),
            Err(GuardedOsKeyringStoreError::MissingKey) => {
                return Ok(SecureKeyDeleteResult::AlreadyMissing);
            }
            Err(error) => return Err(error),
        }
        self.backend.delete_secret(self.service_name, &account)?;
        match self.backend.read_secret(self.service_name, &account) {
            Err(GuardedOsKeyringStoreError::MissingKey) => Ok(SecureKeyDeleteResult::Deleted),
            Ok(material) => {
                drop(material);
                Err(GuardedOsKeyringStoreError::DeleteVerificationFailed(key_id))
            }
            Err(error) => Err(error),
        }
    }
}

impl fmt::Debug for GuardedOsSecretStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GuardedOsSecretStore")
            .field("vault_id", &self.vault_id)
            .field("service_name", &self.service_name)
            .field("lock_path", &self.lock_path)
            .field("backend", &"<redacted>")
            .finish()
    }
}

/// Vault encryption key application port에 결합된 guarded OS credential adapter입니다.
#[derive(Clone)]
pub struct GuardedOsKeyringStore {
    inner: GuardedOsSecretStore,
}

impl GuardedOsKeyringStore {
    /// Vault와 durable state root에 결합된 native secure store를 만듭니다.
    ///
    /// 이 생성자는 credential을 읽거나 쓰지 않습니다. lock file만 준비하며 실제 write는 명시적
    /// approval을 소비하는 lifecycle service가 `create`를 호출할 때 발생합니다.
    ///
    /// # Errors
    ///
    /// Linux/Windows가 아니거나 state root와 lock file을 안전하게 준비할 수 없으면 거부합니다.
    pub fn new(
        vault_id: VaultId,
        state_root: impl AsRef<Path>,
    ) -> Result<Self, GuardedOsKeyringStoreError> {
        Ok(Self {
            inner: GuardedOsSecretStore::new(vault_id, state_root, SERVICE_NAME)?,
        })
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.inner.vault_id()
    }

    #[must_use]
    pub fn lock_path(&self) -> &Path {
        self.inner.lock_path()
    }

    /// 지정된 [`CredentialBackend`]를 주입해 guarded store를 구성합니다.
    ///
    /// 운영 코드는 OS 지원 정책을 강제하는 [`Self::new`]를 사용해야 하며, 이 생성자는
    /// 플랫폼 독립 계약 테스트에서 대역 저장소를 주입할 때 사용합니다.
    ///
    /// # Errors
    ///
    /// state root 또는 lock file을 안전하게 준비할 수 없으면 거부합니다.
    pub fn with_backend(
        vault_id: VaultId,
        state_root: impl AsRef<Path>,
        backend: Arc<dyn CredentialBackend>,
    ) -> Result<Self, GuardedOsKeyringStoreError> {
        Ok(Self {
            inner: GuardedOsSecretStore::with_service_and_backend(
                vault_id,
                state_root,
                SERVICE_NAME,
                backend,
            )?,
        })
    }
}

impl fmt::Debug for GuardedOsKeyringStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GuardedOsKeyringStore")
            .field("vault_id", &self.vault_id())
            .field("lock_path", &self.lock_path())
            .field("backend", &"<redacted>")
            .finish()
    }
}

impl SecureKeyStore for GuardedOsKeyringStore {
    type Error = GuardedOsKeyringStoreError;

    fn create(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
        material: &[u8; KEY_BYTES],
    ) -> Result<(), Self::Error> {
        self.inner.create(vault_id, key_id, material)
    }

    fn read(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<Zeroizing<[u8; KEY_BYTES]>, Self::Error> {
        self.inner.read(vault_id, key_id)
    }
}

impl ExactSecureKeyProbe for GuardedOsKeyringStore {
    type Error = GuardedOsKeyringStoreError;

    fn probe_exact_key(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<SecureKeyProbeResult, Self::Error> {
        match self.inner.read(vault_id, key_id) {
            Ok(material) => {
                drop(material);
                Ok(SecureKeyProbeResult::Present)
            }
            Err(GuardedOsKeyringStoreError::MissingKey) => Ok(SecureKeyProbeResult::Missing),
            Err(error) => Err(error),
        }
    }
}

impl ExactSecureKeyDelete for GuardedOsKeyringStore {
    type Error = GuardedOsKeyringStoreError;

    fn delete_exact_key(
        &self,
        vault_id: VaultId,
        key_id: KeyId,
    ) -> Result<SecureKeyDeleteResult, Self::Error> {
        self.inner.delete_exact(vault_id, key_id)
    }
}

/// OS credential store 호출을 추상화하는 하위 백엔드 포트입니다.
pub trait CredentialBackend: Send + Sync {
    /// 지정된 `(service, account)`의 secret 바이트를 읽습니다.
    ///
    /// # Errors
    ///
    /// 항목이 없거나 저장소에 접근할 수 없으면 [`GuardedOsKeyringStoreError`]를 반환합니다.
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, GuardedOsKeyringStoreError>;

    /// 지정된 `(service, account)`에 secret 바이트를 기록합니다.
    ///
    /// # Errors
    ///
    /// 저장소 쓰기 또는 플랫폼 호출이 실패하면 [`GuardedOsKeyringStoreError`]를 반환합니다.
    fn write_secret(
        &self,
        service: &str,
        account: &str,
        material: &[u8],
    ) -> Result<(), GuardedOsKeyringStoreError>;

    /// 지정된 `(service, account)`의 secret을 삭제합니다.
    ///
    /// # Errors
    ///
    /// 항목이 없거나 삭제에 실패하면 [`GuardedOsKeyringStoreError`]를 반환합니다.
    fn delete_secret(&self, service: &str, account: &str)
    -> Result<(), GuardedOsKeyringStoreError>;
}

type SecretMap = HashMap<(String, String), Zeroizing<Vec<u8>>>;

/// 플랫폼 독립 계약 테스트에서 OS keyring 대신 주입하는 메모리 기반 대역 백엔드입니다.
#[derive(Default)]
pub struct InMemoryCredentialBackend {
    secrets: Mutex<SecretMap>,
}

impl fmt::Debug for InMemoryCredentialBackend {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("InMemoryCredentialBackend")
            .field("secrets", &"[REDACTED]")
            .finish()
    }
}

impl CredentialBackend for InMemoryCredentialBackend {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, GuardedOsKeyringStoreError> {
        let guard = self
            .secrets
            .lock()
            .map_err(|_| GuardedOsKeyringStoreError::PlatformFailure)?;
        guard
            .get(&(service.to_owned(), account.to_owned()))
            .cloned()
            .ok_or(GuardedOsKeyringStoreError::MissingKey)
    }

    fn write_secret(
        &self,
        service: &str,
        account: &str,
        material: &[u8],
    ) -> Result<(), GuardedOsKeyringStoreError> {
        let mut guard = self
            .secrets
            .lock()
            .map_err(|_| GuardedOsKeyringStoreError::PlatformFailure)?;
        guard.insert(
            (service.to_owned(), account.to_owned()),
            Zeroizing::new(material.to_vec()),
        );
        Ok(())
    }

    fn delete_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<(), GuardedOsKeyringStoreError> {
        let mut guard = self
            .secrets
            .lock()
            .map_err(|_| GuardedOsKeyringStoreError::PlatformFailure)?;
        guard
            .remove(&(service.to_owned(), account.to_owned()))
            .map(|_| ())
            .ok_or(GuardedOsKeyringStoreError::MissingKey)
    }
}

#[derive(Clone, Copy, Debug)]
struct NativeCredentialBackend;

impl CredentialBackend for NativeCredentialBackend {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, GuardedOsKeyringStoreError> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let entry =
                keyring::Entry::new(service, account).map_err(|error| map_keyring_error(&error))?;
            entry
                .get_secret()
                .map(Zeroizing::new)
                .map_err(|error| map_keyring_error(&error))
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (service, account);
            Err(GuardedOsKeyringStoreError::UnsupportedPlatform)
        }
    }

    fn write_secret(
        &self,
        service: &str,
        account: &str,
        material: &[u8],
    ) -> Result<(), GuardedOsKeyringStoreError> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let entry =
                keyring::Entry::new(service, account).map_err(|error| map_keyring_error(&error))?;
            entry
                .set_secret(material)
                .map_err(|error| map_keyring_error(&error))
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (service, account, material);
            Err(GuardedOsKeyringStoreError::UnsupportedPlatform)
        }
    }

    fn delete_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<(), GuardedOsKeyringStoreError> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            let entry =
                keyring::Entry::new(service, account).map_err(|error| map_keyring_error(&error))?;
            entry
                .delete_credential()
                .map_err(|error| map_keyring_error(&error))
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (service, account);
            Err(GuardedOsKeyringStoreError::UnsupportedPlatform)
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn map_keyring_error(error: &keyring::Error) -> GuardedOsKeyringStoreError {
    match error {
        keyring::Error::NoEntry => GuardedOsKeyringStoreError::MissingKey,
        keyring::Error::NoStorageAccess(_) => GuardedOsKeyringStoreError::LockedOrDenied,
        keyring::Error::Ambiguous(_) => GuardedOsKeyringStoreError::AmbiguousEntry,
        keyring::Error::BadEncoding(_) => GuardedOsKeyringStoreError::InvalidStoredSecret,
        keyring::Error::TooLong(_, _) | keyring::Error::Invalid(_, _) => {
            GuardedOsKeyringStoreError::InvalidLocator
        }
        _ => GuardedOsKeyringStoreError::PlatformFailure,
    }
}

fn prepare_state_root(configured: &Path) -> Result<PathBuf, GuardedOsKeyringStoreError> {
    match fs::metadata(configured) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(GuardedOsKeyringStoreError::StateRootNotDirectory(
                configured.to_path_buf(),
            ));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(configured).map_err(|source| GuardedOsKeyringStoreError::Io {
                path: configured.to_path_buf(),
                source,
            })?;
        }
        Err(source) => {
            return Err(GuardedOsKeyringStoreError::Io {
                path: configured.to_path_buf(),
                source,
            });
        }
    }
    let canonical =
        fs::canonicalize(configured).map_err(|source| GuardedOsKeyringStoreError::Io {
            path: configured.to_path_buf(),
            source,
        })?;
    fs::read_dir(&canonical).map_err(|source| GuardedOsKeyringStoreError::Io {
        path: canonical.clone(),
        source,
    })?;
    Ok(canonical)
}

fn prepare_lock_file(path: &Path) -> Result<(), GuardedOsKeyringStoreError> {
    let file = open_lock_file(path)?;
    set_private_permissions(path, &file)
}

fn open_lock_file(path: &Path) -> Result<File, GuardedOsKeyringStoreError> {
    reject_symlink_if_present(path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|source| GuardedOsKeyringStoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let metadata = file
        .metadata()
        .map_err(|source| GuardedOsKeyringStoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if !metadata.is_file() {
        return Err(GuardedOsKeyringStoreError::LockPathNotFile(
            path.to_path_buf(),
        ));
    }
    reject_symlink_if_present(path)?;
    Ok(file)
}

fn reject_symlink_if_present(path: &Path) -> Result<(), GuardedOsKeyringStoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(
            GuardedOsKeyringStoreError::SymlinkNotAllowed(path.to_path_buf()),
        ),
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(GuardedOsKeyringStoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_private_permissions(path: &Path, file: &File) -> Result<(), GuardedOsKeyringStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = file
            .metadata()
            .map_err(|source| GuardedOsKeyringStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .permissions();
        permissions.set_mode(0o600);
        file.set_permissions(permissions)
            .map_err(|source| GuardedOsKeyringStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, file);
    }
    Ok(())
}

#[derive(Debug, Error)]
pub enum GuardedOsKeyringStoreError {
    #[error("guarded OS keyring store is unsupported on this platform")]
    UnsupportedPlatform,
    #[error("keyring state root is not a directory: {0}")]
    StateRootNotDirectory(PathBuf),
    #[error("keyring lock paths must not be symbolic links: {0}")]
    SymlinkNotAllowed(PathBuf),
    #[error("keyring lock path is not a regular file: {0}")]
    LockPathNotFile(PathBuf),
    #[error("keyring lock filesystem operation failed for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("keyring lock acquisition failed for {path}: {source}")]
    Lock {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("secure store is bound to Vault {expected}, not {actual}")]
    VaultMismatch { expected: VaultId, actual: VaultId },
    #[error("secure key already exists and was not overwritten: {0}")]
    KeyAlreadyExists(KeyId),
    #[error("secure key is missing from OS credential storage")]
    MissingKey,
    #[error("OS credential storage is locked or access was denied")]
    LockedOrDenied,
    #[error("multiple OS credential entries matched one key")]
    AmbiguousEntry,
    #[error("OS credential storage returned an invalid secret representation")]
    InvalidStoredSecret,
    #[error("OS credential locator is invalid")]
    InvalidLocator,
    #[error("OS credential operation failed")]
    PlatformFailure,
    #[error("secure key must be exactly 32 bytes, found {actual}")]
    InvalidStoredKeyLength { actual: usize },
    #[error("secure key write verification failed for {0}")]
    WriteVerificationMismatch(KeyId),
    #[error("secure key deletion verification failed for {0}")]
    DeleteVerificationFailed(KeyId),
}

/// Encryption key와 local authentication token이 공유하는 guarded OS secret core 오류입니다.
/// 기존 public keyring adapter 이름은 호환성을 위해 유지합니다.
pub type GuardedOsSecretStoreError = GuardedOsKeyringStoreError;

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fs;
    use std::{
        collections::HashMap,
        sync::{Arc, Barrier, Mutex},
        thread,
        time::Duration,
    };

    use tempfile::TempDir;
    use zeroize::Zeroizing;

    use super::{
        CredentialBackend, GuardedOsKeyringStore, GuardedOsKeyringStoreError, SERVICE_NAME,
    };
    use crate::{
        application::{
            key_lifecycle_service::SecureKeyStore,
            key_operation_reconciliation::{
                ExactSecureKeyDelete, ExactSecureKeyProbe, SecureKeyDeleteResult,
                SecureKeyProbeResult,
            },
        },
        domain::knowledge_object::identity::{KeyId, VaultId},
    };

    #[derive(Debug, Default)]
    struct FakeCredentialBackend {
        secrets: Mutex<HashMap<(String, String), Vec<u8>>>,
        writes: Mutex<usize>,
        slow_write: bool,
        corrupt_write: bool,
    }

    impl FakeCredentialBackend {
        fn slow() -> Self {
            Self {
                slow_write: true,
                ..Self::default()
            }
        }

        fn corrupting() -> Self {
            Self {
                corrupt_write: true,
                ..Self::default()
            }
        }

        fn insert(&self, service: &str, account: &str, material: Vec<u8>) {
            self.secrets
                .lock()
                .expect("secrets lock")
                .insert((service.to_owned(), account.to_owned()), material);
        }

        fn write_count(&self) -> usize {
            *self.writes.lock().expect("writes lock")
        }
    }

    impl CredentialBackend for FakeCredentialBackend {
        fn read_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<Zeroizing<Vec<u8>>, GuardedOsKeyringStoreError> {
            self.secrets
                .lock()
                .expect("secrets lock")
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
            if self.slow_write {
                thread::sleep(Duration::from_millis(20));
            }
            let mut stored = material.to_vec();
            if self.corrupt_write {
                stored[0] ^= 0xff;
            }
            self.secrets
                .lock()
                .expect("secrets lock")
                .insert((service.to_owned(), account.to_owned()), stored);
            *self.writes.lock().expect("writes lock") += 1;
            Ok(())
        }

        fn delete_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<(), GuardedOsKeyringStoreError> {
            self.secrets
                .lock()
                .expect("secrets lock")
                .remove(&(service.to_owned(), account.to_owned()))
                .map(|_| ())
                .ok_or(GuardedOsKeyringStoreError::MissingKey)
        }
    }

    #[test]
    fn creates_and_reads_vault_scoped_key_without_debug_secret() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::default());
        let store = GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend.clone())
            .expect("store");

        store.create(vault_id, key_id, &[0x4a; 32]).expect("create");
        assert_eq!(&*store.read(vault_id, key_id).expect("read"), &[0x4a; 32]);
        assert_eq!(backend.write_count(), 1);
        assert!(!format!("{store:?}").contains("4a4a"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(store.lock_path())
                    .expect("lock metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn exact_probe_returns_only_presence_and_missing_state() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let present_key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::default());
        backend.insert(
            SERVICE_NAME,
            &format!("{vault_id}:{present_key_id}"),
            vec![0x77; 32],
        );
        let store =
            GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend).expect("store");

        assert_eq!(
            store
                .probe_exact_key(vault_id, present_key_id)
                .expect("present"),
            SecureKeyProbeResult::Present
        );
        assert_eq!(
            store
                .probe_exact_key(vault_id, KeyId::generate())
                .expect("missing"),
            SecureKeyProbeResult::Missing
        );
    }

    #[test]
    fn exact_delete_is_verified_and_missing_retry_is_idempotent() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::default());
        backend.insert(
            SERVICE_NAME,
            &format!("{vault_id}:{key_id}"),
            vec![0x22; 32],
        );
        let store =
            GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend).expect("store");

        assert_eq!(
            store.delete_exact_key(vault_id, key_id).expect("delete"),
            SecureKeyDeleteResult::Deleted
        );
        assert_eq!(
            store
                .delete_exact_key(vault_id, key_id)
                .expect("idempotent retry"),
            SecureKeyDeleteResult::AlreadyMissing
        );
        assert_eq!(
            store.probe_exact_key(vault_id, key_id).expect("probe"),
            SecureKeyProbeResult::Missing
        );
    }

    #[test]
    fn existing_key_is_never_passed_to_overwriting_backend() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::default());
        let account = format!("{vault_id}:{key_id}");
        backend.insert(SERVICE_NAME, &account, vec![0x11; 32]);
        let store = GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend.clone())
            .expect("store");

        assert!(matches!(
            store.create(vault_id, key_id, &[0x22; 32]),
            Err(GuardedOsKeyringStoreError::KeyAlreadyExists(id)) if id == key_id
        ));
        assert_eq!(backend.write_count(), 0);
        assert_eq!(&*store.read(vault_id, key_id).expect("read"), &[0x11; 32]);
    }

    #[test]
    fn write_read_back_mismatch_fails_without_exposing_material() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::corrupting());
        let store =
            GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend).expect("store");

        let error = store
            .create(vault_id, key_id, &[0x55; 32])
            .expect_err("verification mismatch");
        assert!(matches!(
            &error,
            GuardedOsKeyringStoreError::WriteVerificationMismatch(id) if *id == key_id
        ));
        assert!(!error.to_string().contains("5555"));
    }

    #[test]
    fn separate_store_instances_serialize_same_key_creation() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let backend = Arc::new(FakeCredentialBackend::slow());
        let first = GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend.clone())
            .expect("first store");
        let second = GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend.clone())
            .expect("second store");
        let barrier = Arc::new(Barrier::new(3));

        let handles = [first, second].map(|store| {
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                store.create(vault_id, key_id, &[0x33; 32])
            })
        });
        barrier.wait();
        let results = handles.map(|handle| handle.join().expect("thread"));

        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(
                    result,
                    Err(GuardedOsKeyringStoreError::KeyAlreadyExists(id)) if *id == key_id
                ))
                .count(),
            1
        );
        assert_eq!(backend.write_count(), 1);
    }

    #[test]
    fn rejects_wrong_vault_before_storage_access() {
        let root = TempDir::new().expect("tempdir");
        let vault_id = VaultId::generate();
        let other_vault = VaultId::generate();
        let backend = Arc::new(FakeCredentialBackend::default());
        let store = GuardedOsKeyringStore::with_backend(vault_id, root.path(), backend.clone())
            .expect("store");

        assert!(matches!(
            store.create(other_vault, KeyId::generate(), &[0x44; 32]),
            Err(GuardedOsKeyringStoreError::VaultMismatch { .. })
        ));
        assert_eq!(backend.write_count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_lock_file() {
        use std::os::unix::fs::symlink;

        let root = TempDir::new().expect("tempdir");
        let target = root.path().join("target.lock");
        fs::write(&target, []).expect("target");
        symlink(&target, root.path().join("keyring-write.lock")).expect("symlink");

        assert!(matches!(
            GuardedOsKeyringStore::with_backend(
                VaultId::generate(),
                root.path(),
                Arc::new(FakeCredentialBackend::default())
            ),
            Err(GuardedOsKeyringStoreError::SymlinkNotAllowed(_))
        ));
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    #[test]
    fn unsupported_platform_fails_closed_without_creating_lock_file() {
        let root = TempDir::new().expect("tempdir");
        let error = GuardedOsKeyringStore::new(VaultId::generate(), root.path())
            .expect_err("unsupported platform must fail closed");
        assert!(matches!(
            error,
            GuardedOsKeyringStoreError::UnsupportedPlatform
        ));
        assert!(!root.path().join("keyring-write.lock").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn maps_native_errors_without_platform_or_secret_details() {
        assert!(matches!(
            super::map_keyring_error(&keyring::Error::NoEntry),
            GuardedOsKeyringStoreError::MissingKey
        ));
        let denied = keyring::Error::NoStorageAccess(Box::new(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "platform detail",
        )));
        let mapped = super::map_keyring_error(&denied);
        assert!(matches!(mapped, GuardedOsKeyringStoreError::LockedOrDenied));
        assert!(!mapped.to_string().contains("platform detail"));

        let malformed = keyring::Error::BadEncoding(b"secret bytes".to_vec());
        let mapped = super::map_keyring_error(&malformed);
        assert!(matches!(
            mapped,
            GuardedOsKeyringStoreError::InvalidStoredSecret
        ));
        assert!(!mapped.to_string().contains("secret bytes"));
    }
}
