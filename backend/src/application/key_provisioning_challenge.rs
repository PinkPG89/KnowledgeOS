use std::{
    collections::{HashMap, hash_map::Entry},
    error::Error as StdError,
    fmt,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use time::Duration;
use zeroize::{Zeroize, Zeroizing};

use super::key_provisioning_approval::{
    ExplicitKeyProvisioningApproval, KeyProvisioningApprovalError, KeyProvisioningRequest,
};
use crate::domain::knowledge_object::manifest::Timestamp;

const MIN_AUTH_TOKEN_BYTES: usize = 32;
const CHALLENGE_BYTES: usize = 32;
const AUTH_DOMAIN: &[u8] = b"knowledgeos:local-provisioning-auth:v1\0";

/// One-time provisioning challenge ID에 사용할 cryptographic random source입니다.
pub trait ProvisioningChallengeGenerator {
    type Error: StdError + Send + Sync + 'static;

    /// # Errors
    ///
    /// cryptographically secure random bytes를 만들 수 없으면 구현체 오류를 반환합니다.
    fn generate(&self) -> Result<[u8; CHALLENGE_BYTES], Self::Error>;
}

/// 인증 후에만 생성되는 요청 단위 capability입니다.
///
/// 직렬화와 복제를 지원하지 않으므로 HTTP client가 직접 만들 수 없습니다.
pub struct AuthenticatedLocalProvisioningRequest {
    authority_digest: [u8; 32],
}

impl Drop for AuthenticatedLocalProvisioningRequest {
    fn drop(&mut self) {
        self.authority_digest.zeroize();
    }
}

/// 사용자에게 표시할 단발성 provisioning challenge입니다.
///
/// confirmation phrase는 응답이 drop될 때 메모리에서 지워집니다. `Debug`, `Clone`, serialization을
/// 의도적으로 구현하지 않으며 HTTP adapter가 명시적으로 DTO로 옮겨야 합니다.
pub struct IssuedKeyProvisioningChallenge {
    id: String,
    required_confirmation: Zeroizing<String>,
    expires_at: Timestamp,
}

impl IssuedKeyProvisioningChallenge {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[must_use]
    pub fn required_confirmation(&self) -> &str {
        self.required_confirmation.as_str()
    }

    #[must_use]
    pub const fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

#[derive(Clone)]
pub struct KeyProvisioningChallengeService<G> {
    authority_digest: [u8; 32],
    registry: KeyProvisioningChallengeRegistry<G>,
}

/// 인증 방식과 분리된 bounded one-time challenge registry입니다.
///
/// 장기 token과 native browser session이 동일한 pending challenge 집합을 사용하도록 하되,
/// 이 타입의 issue/consume 연산은 crate 내부의 인증 adapter만 호출할 수 있습니다.
#[derive(Clone)]
pub struct KeyProvisioningChallengeRegistry<G> {
    generator: G,
    ttl: Duration,
    max_outstanding: usize,
    state: Arc<Mutex<ChallengeState>>,
}

impl<G> fmt::Debug for KeyProvisioningChallengeService<G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KeyProvisioningChallengeService")
            .field("authentication", &"[REDACTED]")
            .field("registry", &self.registry)
            .finish_non_exhaustive()
    }
}

impl<G> fmt::Debug for KeyProvisioningChallengeRegistry<G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KeyProvisioningChallengeRegistry")
            .field("ttl_seconds", &self.ttl.whole_seconds())
            .field("max_outstanding", &self.max_outstanding)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct ChallengeState {
    outstanding: HashMap<String, PendingChallenge>,
}

struct PendingChallenge {
    request: KeyProvisioningRequest,
    expires_at: Timestamp,
}

impl<G> KeyProvisioningChallengeService<G> {
    /// Local provisioning API의 authenticator와 bounded challenge registry를 만듭니다.
    ///
    /// token 원문은 저장하지 않고 domain-separated SHA-256 digest만 보존합니다.
    ///
    /// # Errors
    ///
    /// token이 256-bit보다 짧거나 TTL/capacity가 유효하지 않으면 fail-closed합니다.
    pub fn new(
        authentication_token: &[u8],
        ttl: Duration,
        max_outstanding: usize,
        generator: G,
    ) -> Result<Self, KeyProvisioningChallengeConfigurationError> {
        let registry = KeyProvisioningChallengeRegistry::new(ttl, max_outstanding, generator)?;
        Self::with_registry(authentication_token, registry)
    }

    /// 이미 조립된 registry에 장기 token authenticator를 결합합니다.
    ///
    /// # Errors
    ///
    /// token이 256-bit보다 짧으면 fail-closed합니다.
    pub fn with_registry(
        authentication_token: &[u8],
        registry: KeyProvisioningChallengeRegistry<G>,
    ) -> Result<Self, KeyProvisioningChallengeConfigurationError> {
        if authentication_token.len() < MIN_AUTH_TOKEN_BYTES {
            return Err(KeyProvisioningChallengeConfigurationError::AuthenticationTokenTooShort);
        }
        Ok(Self {
            authority_digest: authentication_digest(authentication_token),
            registry,
        })
    }

    /// 요청의 bearer token을 constant-time digest comparison으로 검증합니다.
    ///
    /// # Errors
    ///
    /// token이 일치하지 않으면 상세 원인을 구분하지 않고 인증 실패를 반환합니다.
    pub fn authenticate(
        &self,
        supplied_token: &[u8],
    ) -> Result<AuthenticatedLocalProvisioningRequest, KeyProvisioningAuthenticationError> {
        let supplied_digest = authentication_digest(supplied_token);
        if !constant_time_eq(&self.authority_digest, &supplied_digest) {
            return Err(KeyProvisioningAuthenticationError::InvalidCredentials);
        }
        Ok(AuthenticatedLocalProvisioningRequest {
            authority_digest: self.authority_digest,
        })
    }

    // Ownership consumption makes each authenticated capability request-scoped by construction.
    #[allow(clippy::needless_pass_by_value)]
    fn validate_authentication(
        &self,
        authentication: AuthenticatedLocalProvisioningRequest,
    ) -> Result<(), KeyProvisioningAuthenticationError> {
        if !constant_time_eq(&self.authority_digest, &authentication.authority_digest) {
            return Err(KeyProvisioningAuthenticationError::InvalidCredentials);
        }
        Ok(())
    }
}

impl<G> KeyProvisioningChallengeRegistry<G> {
    /// 인증 adapter가 공유할 bounded registry를 만듭니다.
    ///
    /// # Errors
    ///
    /// TTL/capacity가 유효하지 않으면 fail-closed합니다.
    pub fn new(
        ttl: Duration,
        max_outstanding: usize,
        generator: G,
    ) -> Result<Self, KeyProvisioningChallengeConfigurationError> {
        if !ttl.is_positive() {
            return Err(KeyProvisioningChallengeConfigurationError::InvalidTimeToLive);
        }
        if max_outstanding == 0 {
            return Err(KeyProvisioningChallengeConfigurationError::ZeroCapacity);
        }
        Ok(Self {
            generator,
            ttl,
            max_outstanding,
            state: Arc::new(Mutex::new(ChallengeState::default())),
        })
    }

    #[must_use]
    pub const fn ttl(&self) -> Duration {
        self.ttl
    }

    #[must_use]
    pub const fn max_outstanding(&self) -> usize {
        self.max_outstanding
    }
}

impl<G> KeyProvisioningChallengeService<G>
where
    G: ProvisioningChallengeGenerator,
{
    /// 인증된 local caller에게 active Vault 작업에 묶인 one-time challenge를 발급합니다.
    ///
    /// # Errors
    ///
    /// 인증 capability가 다른 authority에서 왔거나 registry가 가득 찼거나 entropy/time 계산이
    /// 실패하면 challenge를 발급하지 않습니다.
    pub fn issue(
        &self,
        authentication: AuthenticatedLocalProvisioningRequest,
        request: KeyProvisioningRequest,
        issued_at: Timestamp,
    ) -> Result<IssuedKeyProvisioningChallenge, KeyProvisioningChallengeError<G::Error>> {
        self.validate_authentication(authentication)?;
        self.registry.issue(request, issued_at)
    }

    /// 인증된 local caller의 challenge를 한 번만 소비해 lifecycle approval로 변환합니다.
    ///
    /// # Errors
    ///
    /// 인증, challenge 존재 여부, 만료 또는 exact confirmation 검증이 실패하면 approval을 만들지
    /// 않습니다.
    pub fn consume(
        &self,
        authentication: AuthenticatedLocalProvisioningRequest,
        challenge_id: &str,
        supplied_confirmation: &str,
        consumed_at: Timestamp,
    ) -> Result<ExplicitKeyProvisioningApproval, KeyProvisioningChallengeError<G::Error>> {
        self.validate_authentication(authentication)?;
        self.registry
            .consume(challenge_id, supplied_confirmation, consumed_at)
    }
}

impl<G> KeyProvisioningChallengeRegistry<G>
where
    G: ProvisioningChallengeGenerator,
{
    pub(crate) fn issue(
        &self,
        request: KeyProvisioningRequest,
        issued_at: Timestamp,
    ) -> Result<IssuedKeyProvisioningChallenge, KeyProvisioningChallengeError<G::Error>> {
        let expires_at = issued_at
            .as_datetime()
            .checked_add(self.ttl)
            .and_then(|value| Timestamp::try_from_datetime(value).ok())
            .ok_or(KeyProvisioningChallengeError::ExpirationOverflow)?;
        let id = hex::encode(
            self.generator
                .generate()
                .map_err(KeyProvisioningChallengeError::Generate)?,
        );
        let confirmation = Zeroizing::new(request.required_confirmation());

        let mut state = self
            .state
            .lock()
            .map_err(|_| KeyProvisioningChallengeError::StateUnavailable)?;
        state
            .outstanding
            .retain(|_, challenge| challenge.expires_at > issued_at);
        if state.outstanding.len() >= self.max_outstanding {
            return Err(KeyProvisioningChallengeError::CapacityReached);
        }
        match state.outstanding.entry(id.clone()) {
            Entry::Vacant(entry) => {
                entry.insert(PendingChallenge {
                    request,
                    expires_at,
                });
            }
            Entry::Occupied(_) => {
                return Err(KeyProvisioningChallengeError::IdentifierCollision);
            }
        }

        Ok(IssuedKeyProvisioningChallenge {
            id,
            required_confirmation: confirmation,
            expires_at,
        })
    }

    /// 인증된 local caller의 challenge를 한 번만 소비해 lifecycle approval로 변환합니다.
    ///
    /// challenge는 confirmation과 만료 검증 전에 registry에서 제거합니다. 따라서 잘못된 phrase나
    /// 만료된 challenge도 재사용할 수 없습니다.
    ///
    /// # Errors
    ///
    /// 인증, challenge 존재 여부, 만료 또는 exact confirmation 검증이 실패하면 approval을 만들지
    /// 않습니다.
    pub(crate) fn consume(
        &self,
        challenge_id: &str,
        supplied_confirmation: &str,
        consumed_at: Timestamp,
    ) -> Result<ExplicitKeyProvisioningApproval, KeyProvisioningChallengeError<G::Error>> {
        let challenge = self
            .state
            .lock()
            .map_err(|_| KeyProvisioningChallengeError::StateUnavailable)?
            .outstanding
            .remove(challenge_id)
            .ok_or(KeyProvisioningChallengeError::ChallengeUnavailable)?;

        if consumed_at >= challenge.expires_at {
            return Err(KeyProvisioningChallengeError::ChallengeExpired);
        }
        challenge
            .request
            .confirm(supplied_confirmation)
            .map_err(KeyProvisioningChallengeError::Confirmation)
    }
}

fn authentication_digest(token: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(AUTH_DOMAIN);
    hasher.update(token);
    hasher.finalize().into()
}

fn constant_time_eq(left: &[u8; 32], right: &[u8; 32]) -> bool {
    bool::from(left.ct_eq(right))
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum KeyProvisioningChallengeConfigurationError {
    #[error("local provisioning authentication token must contain at least 32 bytes")]
    AuthenticationTokenTooShort,
    #[error("provisioning challenge time-to-live must be positive")]
    InvalidTimeToLive,
    #[error("provisioning challenge capacity must be positive")]
    ZeroCapacity,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum KeyProvisioningAuthenticationError {
    #[error("local provisioning authentication failed")]
    InvalidCredentials,
}

#[derive(Debug, Error)]
pub enum KeyProvisioningChallengeError<G>
where
    G: StdError + 'static,
{
    #[error(transparent)]
    Authentication(#[from] KeyProvisioningAuthenticationError),
    #[error("provisioning challenge generation failed")]
    Generate(#[source] G),
    #[error("provisioning challenge expiration overflowed")]
    ExpirationOverflow,
    #[error("provisioning challenge capacity is exhausted")]
    CapacityReached,
    #[error("provisioning challenge identifier collision")]
    IdentifierCollision,
    #[error("provisioning challenge state is unavailable")]
    StateUnavailable,
    #[error("provisioning challenge is unavailable")]
    ChallengeUnavailable,
    #[error("provisioning challenge expired")]
    ChallengeExpired,
    #[error("provisioning challenge confirmation failed")]
    Confirmation(#[source] KeyProvisioningApprovalError),
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, convert::Infallible, sync::Mutex};

    use time::Duration;

    use super::{
        KeyProvisioningAuthenticationError, KeyProvisioningChallengeConfigurationError,
        KeyProvisioningChallengeError, KeyProvisioningChallengeService,
        ProvisioningChallengeGenerator,
    };
    use crate::{
        application::key_provisioning_approval::{KeyProvisioningAction, KeyProvisioningRequest},
        domain::{
            key_lifecycle::KeyPurpose,
            knowledge_object::{identity::VaultId, manifest::Timestamp},
        },
    };

    const TOKEN: &[u8] = b"0123456789abcdef0123456789abcdef";

    #[derive(Debug, Default)]
    struct FakeGenerator {
        values: Mutex<VecDeque<[u8; 32]>>,
    }

    impl FakeGenerator {
        fn with(values: impl IntoIterator<Item = [u8; 32]>) -> Self {
            Self {
                values: Mutex::new(values.into_iter().collect()),
            }
        }
    }

    impl ProvisioningChallengeGenerator for FakeGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<[u8; 32], Self::Error> {
            Ok(self
                .values
                .lock()
                .expect("generator")
                .pop_front()
                .unwrap_or([0x7a; 32]))
        }
    }

    fn timestamp(seconds: i64) -> Timestamp {
        Timestamp::parse(&format!("2026-08-09T00:00:{seconds:02}Z")).expect("timestamp")
    }

    fn request(vault_id: VaultId) -> KeyProvisioningRequest {
        KeyProvisioningRequest::new(
            vault_id,
            KeyPurpose::ProtectedIndex,
            KeyProvisioningAction::Provision,
        )
    }

    fn service(generator: FakeGenerator) -> KeyProvisioningChallengeService<FakeGenerator> {
        KeyProvisioningChallengeService::new(TOKEN, Duration::seconds(30), 2, generator)
            .expect("service")
    }

    #[test]
    fn rejects_weak_authentication_and_invalid_registry_limits() {
        assert!(matches!(
            KeyProvisioningChallengeService::new(
                b"short",
                Duration::seconds(30),
                1,
                FakeGenerator::default()
            ),
            Err(KeyProvisioningChallengeConfigurationError::AuthenticationTokenTooShort)
        ));
        assert!(matches!(
            KeyProvisioningChallengeService::new(
                TOKEN,
                Duration::ZERO,
                1,
                FakeGenerator::default()
            ),
            Err(KeyProvisioningChallengeConfigurationError::InvalidTimeToLive)
        ));
        assert!(matches!(
            KeyProvisioningChallengeService::new(
                TOKEN,
                Duration::seconds(30),
                0,
                FakeGenerator::default()
            ),
            Err(KeyProvisioningChallengeConfigurationError::ZeroCapacity)
        ));
    }

    #[test]
    fn authentication_is_required_for_issue_and_consume() {
        let first = service(FakeGenerator::default());
        let second = KeyProvisioningChallengeService::new(
            b"fedcba9876543210fedcba9876543210",
            Duration::seconds(30),
            2,
            FakeGenerator::default(),
        )
        .expect("second");
        assert!(matches!(
            first.authenticate(b"wrong token"),
            Err(KeyProvisioningAuthenticationError::InvalidCredentials)
        ));
        let foreign = second
            .authenticate(b"fedcba9876543210fedcba9876543210")
            .expect("auth");
        assert!(matches!(
            first.issue(foreign, request(VaultId::generate()), timestamp(0)),
            Err(KeyProvisioningChallengeError::Authentication(_))
        ));
    }

    #[test]
    fn issues_bound_challenge_and_consumes_it_once() {
        let service = service(FakeGenerator::with([[0x11; 32]]));
        let vault_id = VaultId::generate();
        let challenge = service
            .issue(
                service.authenticate(TOKEN).expect("auth"),
                request(vault_id),
                timestamp(0),
            )
            .expect("issue");
        assert_eq!(challenge.id(), "11".repeat(32));
        assert_eq!(challenge.expires_at(), timestamp(30));
        let confirmation = challenge.required_confirmation().to_owned();
        let id = challenge.id().to_owned();

        let approval = service
            .consume(
                service.authenticate(TOKEN).expect("auth"),
                &id,
                &confirmation,
                timestamp(1),
            )
            .expect("consume");
        assert_eq!(approval.request(), &request(vault_id));
        assert!(matches!(
            service.consume(
                service.authenticate(TOKEN).expect("auth"),
                &id,
                &confirmation,
                timestamp(2)
            ),
            Err(KeyProvisioningChallengeError::ChallengeUnavailable)
        ));
    }

    #[test]
    fn wrong_confirmation_consumes_challenge() {
        let service = service(FakeGenerator::default());
        let challenge = service
            .issue(
                service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0),
            )
            .expect("issue");
        let id = challenge.id().to_owned();
        assert!(matches!(
            service.consume(
                service.authenticate(TOKEN).expect("auth"),
                &id,
                "PROVISION wrong",
                timestamp(1)
            ),
            Err(KeyProvisioningChallengeError::Confirmation(_))
        ));
        assert!(matches!(
            service.consume(
                service.authenticate(TOKEN).expect("auth"),
                &id,
                challenge.required_confirmation(),
                timestamp(2)
            ),
            Err(KeyProvisioningChallengeError::ChallengeUnavailable)
        ));
    }

    #[test]
    fn expired_challenge_is_consumed_and_old_entries_release_capacity() {
        let service = KeyProvisioningChallengeService::new(
            TOKEN,
            Duration::seconds(2),
            1,
            FakeGenerator::with([[1; 32], [2; 32]]),
        )
        .expect("service");
        let first = service
            .issue(
                service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0),
            )
            .expect("first");
        assert!(matches!(
            service.consume(
                service.authenticate(TOKEN).expect("auth"),
                first.id(),
                first.required_confirmation(),
                timestamp(2)
            ),
            Err(KeyProvisioningChallengeError::ChallengeExpired)
        ));

        service
            .issue(
                service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(3),
            )
            .expect("expired entry should not consume capacity");
    }

    #[test]
    fn capacity_and_identifier_collisions_fail_closed() {
        let bounded_service = service(FakeGenerator::with([[3; 32], [4; 32]]));
        bounded_service
            .issue(
                bounded_service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0),
            )
            .expect("first");
        bounded_service
            .issue(
                bounded_service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0),
            )
            .expect("second");
        assert!(matches!(
            bounded_service.issue(
                bounded_service.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0)
            ),
            Err(KeyProvisioningChallengeError::CapacityReached)
        ));

        let collisions = service(FakeGenerator::with([[9; 32], [9; 32]]));
        let original = collisions
            .issue(
                collisions.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0),
            )
            .expect("first");
        assert!(matches!(
            collisions.issue(
                collisions.authenticate(TOKEN).expect("auth"),
                request(VaultId::generate()),
                timestamp(0)
            ),
            Err(KeyProvisioningChallengeError::IdentifierCollision)
        ));
        collisions
            .consume(
                collisions.authenticate(TOKEN).expect("auth"),
                original.id(),
                original.required_confirmation(),
                timestamp(1),
            )
            .expect("collision must preserve original challenge");
    }

    #[test]
    fn debug_output_redacts_authentication_material() {
        let service = service(FakeGenerator::default());
        let debug = format!("{service:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains(std::str::from_utf8(TOKEN).expect("utf8")));
    }
}
