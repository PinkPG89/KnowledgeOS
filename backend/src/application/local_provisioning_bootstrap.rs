use std::{error::Error as StdError, fmt};

use thiserror::Error;

use crate::{
    bounded_blocking::{
        BoundedBlockingError, BoundedBlockingExecutor, BoundedBlockingExecutorConfigurationError,
    },
    domain::knowledge_object::identity::VaultId,
};

/// Trusted local 실행 경로가 provisioning token의 존재만 보장하기 위한 blocking port입니다.
///
/// 구현은 secret material을 반환하지 않아야 합니다. HTTP request 경로에서는 이 port를 호출하지
/// 않고, 명시적인 native bootstrap command 또는 보호된 IPC adapter만 호출해야 합니다.
pub trait LocalProvisioningTokenBootstrap: Clone + Send + Sync + 'static {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// secure credential을 읽거나 create-only로 초기화할 수 없으면 실패합니다.
    fn ensure_initialized(&self) -> Result<(), Self::Error>;
}

/// Active Vault에 결합된 local authentication credential을 bounded worker에서 초기화합니다.
#[derive(Clone)]
pub struct TrustedLocalProvisioningBootstrap<B> {
    vault_id: VaultId,
    bootstrap: B,
    blocking: BoundedBlockingExecutor,
}

impl<B> TrustedLocalProvisioningBootstrap<B> {
    /// # Errors
    ///
    /// blocking limit이 0이면 command가 영구 대기할 수 있으므로 거부합니다.
    pub fn new(
        vault_id: VaultId,
        bootstrap: B,
        blocking_limit: usize,
    ) -> Result<Self, TrustedLocalProvisioningBootstrapConfigurationError> {
        Ok(Self {
            vault_id,
            bootstrap,
            blocking: BoundedBlockingExecutor::new(blocking_limit)?,
        })
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn blocking_limit(&self) -> usize {
        self.blocking.limit()
    }
}

impl<B> TrustedLocalProvisioningBootstrap<B>
where
    B: LocalProvisioningTokenBootstrap,
{
    /// Credential을 create-only로 준비하고 non-secret receipt만 반환합니다.
    ///
    /// # Errors
    ///
    /// blocking executor 또는 secure credential adapter가 실패하면 세부정보를 노출하지 않는 오류를
    /// 반환합니다.
    pub async fn ensure_initialized(
        &self,
    ) -> Result<LocalProvisioningBootstrapReceipt, TrustedLocalProvisioningBootstrapError<B::Error>>
    {
        let bootstrap = self.bootstrap.clone();
        self.blocking
            .run(move || bootstrap.ensure_initialized())
            .await
            .map_err(TrustedLocalProvisioningBootstrapError::Credential)?;
        Ok(LocalProvisioningBootstrapReceipt {
            vault_id: self.vault_id,
        })
    }
}

impl<B> fmt::Debug for TrustedLocalProvisioningBootstrap<B> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrustedLocalProvisioningBootstrap")
            .field("vault_id", &self.vault_id)
            .field("credential", &"[REDACTED]")
            .field("blocking_limit", &self.blocking_limit())
            .finish_non_exhaustive()
    }
}

/// Secret material을 포함하지 않는 bootstrap 완료 증명입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalProvisioningBootstrapReceipt {
    vault_id: VaultId,
}

impl LocalProvisioningBootstrapReceipt {
    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum TrustedLocalProvisioningBootstrapConfigurationError {
    #[error(transparent)]
    Blocking(#[from] BoundedBlockingExecutorConfigurationError),
}

#[derive(Debug, Error)]
pub enum TrustedLocalProvisioningBootstrapError<E>
where
    E: StdError + 'static,
{
    #[error("local provisioning credential bootstrap failed")]
    Credential(#[source] BoundedBlockingError<E>),
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Mutex},
        thread,
        time::Duration,
    };

    use thiserror::Error;

    use super::{
        LocalProvisioningTokenBootstrap, TrustedLocalProvisioningBootstrap,
        TrustedLocalProvisioningBootstrapError,
    };
    use crate::domain::knowledge_object::identity::VaultId;

    #[derive(Clone)]
    struct RecordingBootstrap {
        calls: Arc<Mutex<usize>>,
        fail: bool,
    }

    #[derive(Clone, Copy, Debug, Error)]
    #[error("platform secret details")]
    struct BootstrapError;

    impl LocalProvisioningTokenBootstrap for RecordingBootstrap {
        type Error = BootstrapError;

        fn ensure_initialized(&self) -> Result<(), Self::Error> {
            thread::sleep(Duration::from_millis(5));
            *self.calls.lock().expect("calls") += 1;
            if self.fail {
                Err(BootstrapError)
            } else {
                Ok(())
            }
        }
    }

    #[tokio::test]
    async fn returns_only_vault_bound_non_secret_receipt() {
        let vault_id = VaultId::generate();
        let calls = Arc::new(Mutex::new(0));
        let bootstrap = TrustedLocalProvisioningBootstrap::new(
            vault_id,
            RecordingBootstrap {
                calls: calls.clone(),
                fail: false,
            },
            1,
        )
        .expect("service");

        let receipt = bootstrap.ensure_initialized().await.expect("bootstrap");

        assert_eq!(receipt.vault_id(), vault_id);
        assert_eq!(*calls.lock().expect("calls"), 1);
        assert!(!format!("{bootstrap:?}").contains("platform secret details"));
    }

    #[tokio::test]
    async fn redacts_platform_failure_and_rejects_zero_limit() {
        let failing = TrustedLocalProvisioningBootstrap::new(
            VaultId::generate(),
            RecordingBootstrap {
                calls: Arc::new(Mutex::new(0)),
                fail: true,
            },
            1,
        )
        .expect("service");
        let error = failing.ensure_initialized().await.expect_err("must fail");

        assert!(matches!(
            error,
            TrustedLocalProvisioningBootstrapError::Credential(_)
        ));
        assert_eq!(
            error.to_string(),
            "local provisioning credential bootstrap failed"
        );
        assert!(!error.to_string().contains("platform secret details"));
        assert!(
            TrustedLocalProvisioningBootstrap::new(
                VaultId::generate(),
                RecordingBootstrap {
                    calls: Arc::new(Mutex::new(0)),
                    fail: false,
                },
                0,
            )
            .is_err()
        );
    }
}
