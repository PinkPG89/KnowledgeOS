use std::{fmt, sync::Arc};

use thiserror::Error;
use zeroize::Zeroizing;

use super::{
    native_secret_store::{self, NativeSecretError},
    protected_payload::ProtectedKeyProvider,
};

const SERVICE_NAME: &str = "io.knowledgeos.secure-vault";
const KEY_BYTES: usize = 32;
const MAX_NAMESPACE_CHARS: usize = 128;
const MAX_KEY_ID_CHARS: usize = 128;

/// OS credential store 안에서 한 Vault의 key들을 격리하는 read-only provider입니다.
///
/// Linux에서는 전용 `0700`/`0600`(선택적 AEAD) keystore, Windows에서는 Credential Manager를
/// 직접 사용합니다. Android PWA는 이 Rust provider를 사용할 수 없으며 browser Web Crypto
/// 경계를 사용해야 합니다. 호출은 blocking I/O이므로 request handler의 async executor가 아니라
/// blocking worker에서 수행해야 합니다.
#[derive(Clone)]
pub struct OsKeyringProvider {
    vault_namespace: String,
    reader: Arc<dyn SecretReader>,
}

impl OsKeyringProvider {
    /// 안정적인 비밀이 아닌 Vault namespace로 provider를 생성합니다.
    ///
    /// namespace는 Vault 경로가 아니라 rename과 이동에도 유지되는 identifier여야 합니다.
    ///
    /// # Errors
    ///
    /// 공식 backend host가 아닌 platform이거나 namespace가 canonical 형식이 아니면 오류를
    /// 반환합니다.
    pub fn new(vault_namespace: String) -> Result<Self, OsKeyringConfigError> {
        if !cfg!(any(target_os = "linux", target_os = "windows")) {
            return Err(OsKeyringConfigError::UnsupportedPlatform);
        }
        validate_component(&vault_namespace, MAX_NAMESPACE_CHARS)
            .map_err(|()| OsKeyringConfigError::InvalidVaultNamespace)?;
        Ok(Self {
            vault_namespace,
            reader: Arc::new(NativeSecretReader),
        })
    }

    #[must_use]
    pub fn vault_namespace(&self) -> &str {
        &self.vault_namespace
    }

    fn account_name(&self, key_id: &str) -> Result<String, OsKeyringProviderError> {
        validate_component(key_id, MAX_KEY_ID_CHARS)
            .map_err(|()| OsKeyringProviderError::InvalidKeyId)?;
        Ok(format!("{}:{key_id}", self.vault_namespace))
    }

    #[cfg(test)]
    fn with_reader(
        vault_namespace: String,
        reader: Arc<dyn SecretReader>,
    ) -> Result<Self, OsKeyringConfigError> {
        validate_component(&vault_namespace, MAX_NAMESPACE_CHARS)
            .map_err(|()| OsKeyringConfigError::InvalidVaultNamespace)?;
        Ok(Self {
            vault_namespace,
            reader,
        })
    }
}

impl fmt::Debug for OsKeyringProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OsKeyringProvider")
            .field("vault_namespace", &self.vault_namespace)
            .field("reader", &"<redacted>")
            .finish()
    }
}

impl ProtectedKeyProvider for OsKeyringProvider {
    type Error = OsKeyringProviderError;

    fn key_for(&self, key_id: &str) -> Result<Zeroizing<[u8; KEY_BYTES]>, Self::Error> {
        let account_name = self.account_name(key_id)?;
        let secret = self.reader.read_secret(SERVICE_NAME, &account_name)?;
        if secret.len() != KEY_BYTES {
            return Err(OsKeyringProviderError::InvalidStoredKeyLength {
                actual: secret.len(),
            });
        }
        let mut key = Zeroizing::new([0_u8; KEY_BYTES]);
        key.copy_from_slice(&secret);
        Ok(key)
    }
}

trait SecretReader: Send + Sync {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, OsKeyringProviderError>;
}

#[derive(Clone, Copy, Debug)]
struct NativeSecretReader;

impl SecretReader for NativeSecretReader {
    fn read_secret(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, OsKeyringProviderError> {
        native_secret_store::read_secret(None, service, account).map_err(map_native_error)
    }
}

fn validate_component(value: &str, maximum: usize) -> Result<(), ()> {
    if value.is_empty()
        || value.len() > maximum
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(());
    }
    Ok(())
}

const fn map_native_error(error: NativeSecretError) -> OsKeyringProviderError {
    match error {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        NativeSecretError::Missing => OsKeyringProviderError::MissingKey,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        NativeSecretError::LockedOrDenied => OsKeyringProviderError::LockedOrDenied,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        NativeSecretError::InvalidLocator => OsKeyringProviderError::InvalidLocator,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        NativeSecretError::InvalidStoredSecret => OsKeyringProviderError::InvalidStoredSecret,
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        NativeSecretError::PlatformFailure => OsKeyringProviderError::PlatformFailure,
        #[cfg(not(target_os = "linux"))]
        NativeSecretError::UnsupportedPlatform => OsKeyringProviderError::UnsupportedPlatform,
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum OsKeyringConfigError {
    #[error("OS keyring provider is unsupported on this platform")]
    UnsupportedPlatform,
    #[error("Vault key namespace must use 1-128 ASCII letters, digits, '.', '_' or '-'")]
    InvalidVaultNamespace,
}

/// 오류에는 key material이나 platform 원문 오류를 포함하지 않습니다.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum OsKeyringProviderError {
    #[error("protected key id is invalid")]
    InvalidKeyId,
    #[error("protected key is missing from OS secure storage")]
    MissingKey,
    #[error("OS secure storage is locked or access was denied")]
    LockedOrDenied,
    #[error("multiple OS secure storage entries matched one protected key")]
    AmbiguousEntry,
    #[error("OS secure storage returned an invalid secret representation")]
    InvalidStoredSecret,
    #[error("OS secure storage locator is invalid")]
    InvalidLocator,
    #[error("OS secure storage operation failed")]
    PlatformFailure,
    #[error("OS keyring provider is unsupported on this platform")]
    UnsupportedPlatform,
    #[error("protected key must be exactly 32 bytes, found {actual}")]
    InvalidStoredKeyLength { actual: usize },
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use super::{OsKeyringConfigError, OsKeyringProvider, OsKeyringProviderError, SecretReader};
    use crate::infrastructure::protected_payload::ProtectedKeyProvider;

    #[derive(Debug, Default)]
    struct FakeSecretReader {
        secrets: Mutex<HashMap<(String, String), Vec<u8>>>,
        error: Mutex<Option<OsKeyringProviderError>>,
    }

    impl FakeSecretReader {
        fn with_secret(service: &str, account: &str, secret: Vec<u8>) -> Self {
            Self {
                secrets: Mutex::new(HashMap::from([(
                    (service.to_owned(), account.to_owned()),
                    secret,
                )])),
                error: Mutex::new(None),
            }
        }

        fn failing(error: OsKeyringProviderError) -> Self {
            Self {
                secrets: Mutex::new(HashMap::new()),
                error: Mutex::new(Some(error)),
            }
        }
    }

    impl SecretReader for FakeSecretReader {
        fn read_secret(
            &self,
            service: &str,
            account: &str,
        ) -> Result<zeroize::Zeroizing<Vec<u8>>, OsKeyringProviderError> {
            if let Some(error) = self.error.lock().expect("error lock").clone() {
                return Err(error);
            }
            self.secrets
                .lock()
                .expect("secret lock")
                .get(&(service.to_owned(), account.to_owned()))
                .cloned()
                .map(zeroize::Zeroizing::new)
                .ok_or(OsKeyringProviderError::MissingKey)
        }
    }

    #[test]
    fn reads_exact_key_from_vault_scoped_account() {
        let reader = FakeSecretReader::with_secret(
            "io.knowledgeos.secure-vault",
            "vault-019:key-v1",
            vec![7; 32],
        );
        let provider = OsKeyringProvider::with_reader("vault-019".to_owned(), Arc::new(reader))
            .expect("provider");

        let key = provider.key_for("key-v1").expect("key");

        assert_eq!(&*key, &[7; 32]);
        assert_eq!(provider.vault_namespace(), "vault-019");
        assert!(!format!("{provider:?}").contains("secret"));
    }

    #[test]
    fn rejects_invalid_namespace_and_key_id_before_storage_access() {
        assert_eq!(
            OsKeyringProvider::with_reader(
                "bad namespace".to_owned(),
                Arc::new(FakeSecretReader::default()),
            )
            .expect_err("invalid namespace"),
            OsKeyringConfigError::InvalidVaultNamespace
        );
        let provider = OsKeyringProvider::with_reader(
            "vault-019".to_owned(),
            Arc::new(FakeSecretReader::default()),
        )
        .expect("provider");
        assert_eq!(
            provider.key_for("../key").expect_err("invalid key id"),
            OsKeyringProviderError::InvalidKeyId
        );
    }

    #[test]
    fn fails_closed_for_missing_locked_and_wrong_length_keys() {
        let missing = OsKeyringProvider::with_reader(
            "vault-019".to_owned(),
            Arc::new(FakeSecretReader::default()),
        )
        .expect("missing provider");
        assert_eq!(
            missing.key_for("key-v1").expect_err("missing"),
            OsKeyringProviderError::MissingKey
        );

        let locked = OsKeyringProvider::with_reader(
            "vault-019".to_owned(),
            Arc::new(FakeSecretReader::failing(
                OsKeyringProviderError::LockedOrDenied,
            )),
        )
        .expect("locked provider");
        assert_eq!(
            locked.key_for("key-v1").expect_err("locked"),
            OsKeyringProviderError::LockedOrDenied
        );

        let short = OsKeyringProvider::with_reader(
            "vault-019".to_owned(),
            Arc::new(FakeSecretReader::with_secret(
                "io.knowledgeos.secure-vault",
                "vault-019:key-v1",
                vec![1; 31],
            )),
        )
        .expect("short provider");
        assert_eq!(
            short.key_for("key-v1").expect_err("wrong length"),
            OsKeyringProviderError::InvalidStoredKeyLength { actual: 31 }
        );
    }

    #[test]
    fn maps_native_errors_without_exposing_platform_details() {
        use super::NativeSecretError;

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            assert_eq!(
                super::map_native_error(NativeSecretError::Missing),
                OsKeyringProviderError::MissingKey
            );
            assert_eq!(
                super::map_native_error(NativeSecretError::LockedOrDenied),
                OsKeyringProviderError::LockedOrDenied
            );
            assert_eq!(
                super::map_native_error(NativeSecretError::InvalidStoredSecret),
                OsKeyringProviderError::InvalidStoredSecret
            );
            assert_eq!(
                super::map_native_error(NativeSecretError::InvalidLocator),
                OsKeyringProviderError::InvalidLocator
            );
            assert_eq!(
                super::map_native_error(NativeSecretError::PlatformFailure),
                OsKeyringProviderError::PlatformFailure
            );
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(
            super::map_native_error(NativeSecretError::UnsupportedPlatform),
            OsKeyringProviderError::UnsupportedPlatform
        );
    }
}
