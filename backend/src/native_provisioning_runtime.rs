use std::{error::Error as StdError, fmt, sync::Arc};

use thiserror::Error;
use time::Duration;
use tokio::sync::OnceCell;
use zeroize::Zeroizing;

use crate::{
    application::{
        key_provisioning_approval::{
            ExplicitKeyProvisioningApproval, KeyProvisioningAction, KeyProvisioningRequest,
        },
        key_provisioning_challenge::{
            IssuedKeyProvisioningChallenge, KeyProvisioningAuthenticationError,
            KeyProvisioningChallengeConfigurationError, KeyProvisioningChallengeError,
            KeyProvisioningChallengeService, ProvisioningChallengeGenerator,
        },
        local_provisioning_token::LocalProvisioningTokenSource,
    },
    bounded_blocking::{
        BoundedBlockingError, BoundedBlockingExecutor, BoundedBlockingExecutorConfigurationError,
    },
    domain::{
        key_lifecycle::KeyPurpose,
        knowledge_object::{identity::VaultId, manifest::Timestamp},
    },
    infrastructure::{
        local_provisioning_token_store::LocalProvisioningTokenStore,
        os_random_challenge_generator::OsRandomChallengeGenerator,
    },
};

pub type OsNativeProvisioningRuntime =
    NativeProvisioningRuntime<LocalProvisioningTokenStore, OsRandomChallengeGenerator>;

/// Secure token을 blocking worker에서 한 번만 지연 로드하고 one-time challenge 인증에 사용합니다.
#[derive(Clone)]
pub struct NativeProvisioningRuntime<S, G> {
    vault_id: VaultId,
    token_source: S,
    challenge_generator: G,
    blocking: BoundedBlockingExecutor,
    challenge_ttl: Duration,
    max_outstanding_challenges: usize,
    challenge_service: Arc<OnceCell<Arc<KeyProvisioningChallengeService<G>>>>,
}

impl<S, G> NativeProvisioningRuntime<S, G> {
    /// # Errors
    ///
    /// blocking limit, challenge TTL 또는 outstanding capacity가 0/음수이면 거부합니다.
    pub fn new(
        vault_id: VaultId,
        token_source: S,
        challenge_generator: G,
        blocking_limit: usize,
        challenge_ttl: Duration,
        max_outstanding_challenges: usize,
    ) -> Result<Self, NativeProvisioningRuntimeConfigurationError> {
        let blocking = BoundedBlockingExecutor::new(blocking_limit)?;
        if !challenge_ttl.is_positive() {
            return Err(NativeProvisioningRuntimeConfigurationError::InvalidChallengeTimeToLive);
        }
        if max_outstanding_challenges == 0 {
            return Err(NativeProvisioningRuntimeConfigurationError::ZeroChallengeCapacity);
        }
        Ok(Self {
            vault_id,
            token_source,
            challenge_generator,
            blocking,
            challenge_ttl,
            max_outstanding_challenges,
            challenge_service: Arc::new(OnceCell::new()),
        })
    }

    #[must_use]
    pub const fn blocking_limit(&self) -> usize {
        self.blocking.limit()
    }

    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn challenge_ttl(&self) -> Duration {
        self.challenge_ttl
    }

    #[must_use]
    pub const fn max_outstanding_challenges(&self) -> usize {
        self.max_outstanding_challenges
    }
}

impl<S, G> NativeProvisioningRuntime<S, G>
where
    S: LocalProvisioningTokenSource,
    G: ProvisioningChallengeGenerator + Clone + Send + Sync + 'static,
{
    /// 인증된 one-time challenge를 발급합니다. request의 Vault ID는 runtime에 결합된 active
    /// identity를 사용하며 caller는 action과 purpose만 선택합니다.
    ///
    /// # Errors
    ///
    /// token load, authentication, challenge generation 또는 registry 작업이 실패하면 fail-closed합니다.
    pub async fn issue_challenge(
        &self,
        supplied_token: Zeroizing<[u8; 32]>,
        action: KeyProvisioningAction,
        purpose: KeyPurpose,
        issued_at: Timestamp,
    ) -> Result<IssuedKeyProvisioningChallenge, NativeProvisioningRuntimeError<S::Error, G::Error>>
    {
        let service = self.challenge_service().await?;
        let authentication = service
            .authenticate(&supplied_token[..])
            .map_err(NativeProvisioningRuntimeError::Authentication)?;
        let request = KeyProvisioningRequest::new(self.vault_id, purpose, action);
        service
            .issue(authentication, request, issued_at)
            .map_err(NativeProvisioningRuntimeError::Challenge)
    }

    /// challenge를 한 번 소비해 lifecycle service 전용 approval capability로 변환합니다.
    ///
    /// # Errors
    ///
    /// token load, authentication, 만료, 재사용 또는 confirmation 검증이 실패하면 approval을 만들지
    /// 않습니다.
    pub async fn consume_challenge(
        &self,
        supplied_token: Zeroizing<[u8; 32]>,
        challenge_id: &str,
        supplied_confirmation: &str,
        consumed_at: Timestamp,
    ) -> Result<ExplicitKeyProvisioningApproval, NativeProvisioningRuntimeError<S::Error, G::Error>>
    {
        let service = self.challenge_service().await?;
        let authentication = service
            .authenticate(&supplied_token[..])
            .map_err(NativeProvisioningRuntimeError::Authentication)?;
        service
            .consume(
                authentication,
                challenge_id,
                supplied_confirmation,
                consumed_at,
            )
            .map_err(NativeProvisioningRuntimeError::Challenge)
    }

    async fn challenge_service(
        &self,
    ) -> Result<
        Arc<KeyProvisioningChallengeService<G>>,
        NativeProvisioningRuntimeError<S::Error, G::Error>,
    > {
        self.challenge_service
            .get_or_try_init(|| async {
                let source = self.token_source.clone();
                let token = self
                    .blocking
                    .run(move || source.load())
                    .await
                    .map_err(NativeProvisioningRuntimeError::TokenLoad)?;
                let service = KeyProvisioningChallengeService::new(
                    &token[..],
                    self.challenge_ttl,
                    self.max_outstanding_challenges,
                    self.challenge_generator.clone(),
                )
                .map_err(NativeProvisioningRuntimeError::ChallengeConfiguration)?;
                Ok(Arc::new(service))
            })
            .await
            .cloned()
    }
}

impl<S, G> fmt::Debug for NativeProvisioningRuntime<S, G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeProvisioningRuntime")
            .field("vault_id", &self.vault_id)
            .field("token_source", &"[REDACTED]")
            .field("challenge_generator", &"[REDACTED]")
            .field("blocking_limit", &self.blocking_limit())
            .field("challenge_ttl_seconds", &self.challenge_ttl.whole_seconds())
            .field(
                "max_outstanding_challenges",
                &self.max_outstanding_challenges,
            )
            .field(
                "authentication_initialized",
                &self.challenge_service.initialized(),
            )
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum NativeProvisioningRuntimeConfigurationError {
    #[error(transparent)]
    Blocking(#[from] BoundedBlockingExecutorConfigurationError),
    #[error("native provisioning challenge time-to-live must be positive")]
    InvalidChallengeTimeToLive,
    #[error("native provisioning challenge capacity must be positive")]
    ZeroChallengeCapacity,
}

#[derive(Debug, Error)]
pub enum NativeProvisioningRuntimeError<S, G>
where
    S: StdError + 'static,
    G: StdError + 'static,
{
    #[error("native provisioning token load failed")]
    TokenLoad(#[source] BoundedBlockingError<S>),
    #[error("native provisioning challenge configuration failed")]
    ChallengeConfiguration(#[source] KeyProvisioningChallengeConfigurationError),
    #[error("native provisioning authentication failed")]
    Authentication(#[source] KeyProvisioningAuthenticationError),
    #[error("native provisioning challenge operation failed")]
    Challenge(#[source] KeyProvisioningChallengeError<G>),
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use thiserror::Error;
    use time::Duration;
    use zeroize::Zeroizing;

    use super::{
        NativeProvisioningRuntime, NativeProvisioningRuntimeConfigurationError,
        NativeProvisioningRuntimeError,
    };
    use crate::{
        application::{
            key_provisioning_approval::KeyProvisioningAction,
            key_provisioning_challenge::ProvisioningChallengeGenerator,
            local_provisioning_token::LocalProvisioningTokenSource,
        },
        domain::{
            key_lifecycle::KeyPurpose,
            knowledge_object::{identity::VaultId, manifest::Timestamp},
        },
    };

    const TOKEN: [u8; 32] = [0x61; 32];

    #[derive(Clone, Debug)]
    struct FixedTokenSource {
        loads: Arc<AtomicUsize>,
        result: Result<[u8; 32], TokenSourceError>,
    }

    impl LocalProvisioningTokenSource for FixedTokenSource {
        type Error = TokenSourceError;

        fn load(&self) -> Result<Zeroizing<[u8; 32]>, Self::Error> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            self.result.map(Zeroizing::new)
        }
    }

    #[derive(Clone, Copy, Debug, Error)]
    #[error("token source unavailable")]
    struct TokenSourceError;

    #[derive(Clone, Debug)]
    struct SequenceGenerator {
        values: Arc<Mutex<VecDeque<[u8; 32]>>>,
    }

    impl Default for SequenceGenerator {
        fn default() -> Self {
            Self {
                values: Arc::new(Mutex::new((1_u8..=64).map(|value| [value; 32]).collect())),
            }
        }
    }

    impl ProvisioningChallengeGenerator for SequenceGenerator {
        type Error = TokenSourceError;

        fn generate(&self) -> Result<[u8; 32], Self::Error> {
            self.values
                .lock()
                .expect("generator")
                .pop_front()
                .ok_or(TokenSourceError)
        }
    }

    fn timestamp(seconds: i64) -> Timestamp {
        Timestamp::parse(&format!("2026-08-09T00:00:{seconds:02}Z")).expect("timestamp")
    }

    fn runtime(
        result: Result<[u8; 32], TokenSourceError>,
        loads: Arc<AtomicUsize>,
    ) -> NativeProvisioningRuntime<FixedTokenSource, SequenceGenerator> {
        NativeProvisioningRuntime::new(
            VaultId::generate(),
            FixedTokenSource { loads, result },
            SequenceGenerator::default(),
            2,
            Duration::seconds(30),
            32,
        )
        .expect("runtime")
    }

    #[tokio::test]
    async fn lazily_loads_once_and_completes_one_time_challenge_flow() {
        let loads = Arc::new(AtomicUsize::new(0));
        let runtime = runtime(Ok(TOKEN), loads.clone());
        let vault_id = runtime.vault_id();
        assert!(!format!("{runtime:?}").contains("616161"));
        let issued = runtime
            .issue_challenge(
                Zeroizing::new(TOKEN),
                KeyProvisioningAction::Provision,
                KeyPurpose::ProtectedIndex,
                timestamp(0),
            )
            .await
            .expect("issue");
        let approval = runtime
            .consume_challenge(
                Zeroizing::new(TOKEN),
                issued.id(),
                issued.required_confirmation(),
                timestamp(1),
            )
            .await
            .expect("consume");

        assert_eq!(approval.request().vault_id(), vault_id);
        assert_eq!(
            approval.request().action(),
            KeyProvisioningAction::Provision
        );
        assert_eq!(approval.request().purpose(), KeyPurpose::ProtectedIndex);
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(format!("{runtime:?}").contains("authentication_initialized: true"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_requests_share_one_lazy_token_load() {
        let loads = Arc::new(AtomicUsize::new(0));
        let runtime = runtime(Ok(TOKEN), loads.clone());
        let tasks = (0..16)
            .map(|_| {
                let runtime = runtime.clone();
                tokio::spawn(async move {
                    runtime
                        .issue_challenge(
                            Zeroizing::new(TOKEN),
                            KeyProvisioningAction::Provision,
                            KeyPurpose::ProtectedIndex,
                            timestamp(0),
                        )
                        .await
                })
            })
            .collect::<Vec<_>>();
        for task in tasks {
            task.await.expect("join").expect("challenge");
        }
        assert_eq!(loads.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn wrong_token_and_missing_bootstrap_fail_without_secret_details() {
        let loads = Arc::new(AtomicUsize::new(0));
        let ready = runtime(Ok(TOKEN), loads);
        let Err(wrong) = ready
            .issue_challenge(
                Zeroizing::new([0x72; 32]),
                KeyProvisioningAction::Provision,
                KeyPurpose::ProtectedIndex,
                timestamp(0),
            )
            .await
        else {
            panic!("wrong token must fail");
        };
        assert!(matches!(
            wrong,
            NativeProvisioningRuntimeError::Authentication(_)
        ));
        assert!(!wrong.to_string().contains("72"));

        let missing = runtime(Err(TokenSourceError), Arc::new(AtomicUsize::new(0)));
        let Err(error) = missing
            .issue_challenge(
                Zeroizing::new(TOKEN),
                KeyProvisioningAction::Provision,
                KeyPurpose::ProtectedIndex,
                timestamp(0),
            )
            .await
        else {
            panic!("missing token must fail");
        };
        assert!(matches!(
            error,
            NativeProvisioningRuntimeError::TokenLoad(_)
        ));
        assert_eq!(error.to_string(), "native provisioning token load failed");
    }

    #[test]
    fn rejects_invalid_runtime_limits() {
        let source = FixedTokenSource {
            loads: Arc::new(AtomicUsize::new(0)),
            result: Ok(TOKEN),
        };
        assert!(matches!(
            NativeProvisioningRuntime::new(
                VaultId::generate(),
                source.clone(),
                SequenceGenerator::default(),
                0,
                Duration::seconds(30),
                1
            ),
            Err(NativeProvisioningRuntimeConfigurationError::Blocking(_))
        ));
        assert!(matches!(
            NativeProvisioningRuntime::new(
                VaultId::generate(),
                source.clone(),
                SequenceGenerator::default(),
                1,
                Duration::ZERO,
                1
            ),
            Err(NativeProvisioningRuntimeConfigurationError::InvalidChallengeTimeToLive)
        ));
        assert!(matches!(
            NativeProvisioningRuntime::new(
                VaultId::generate(),
                source,
                SequenceGenerator::default(),
                1,
                Duration::seconds(30),
                0
            ),
            Err(NativeProvisioningRuntimeConfigurationError::ZeroChallengeCapacity)
        ));
    }
}
