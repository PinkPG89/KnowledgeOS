use std::{
    collections::{HashMap, hash_map::Entry},
    error::Error as StdError,
    fmt,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use thiserror::Error;
use time::Duration;
use zeroize::{Zeroize, Zeroizing};

use super::key_provisioning_challenge::ProvisioningChallengeGenerator;
use crate::domain::knowledge_object::{identity::VaultId, manifest::Timestamp};

const HANDOFF_DOMAIN: &[u8] = b"knowledgeos:local-session-handoff:v1\0";
const SESSION_DOMAIN: &[u8] = b"knowledgeos:local-session-auth:v1\0";

/// Native launcher가 browser에 넘길 수 있는 짧은 수명의 one-time capability입니다.
///
/// 장기 provisioning token과 분리된 무작위 값입니다. `Debug`, `Clone`, serialization을 구현하지
/// 않으며 transport adapter가 URL query가 아닌 보호된 IPC와 URL fragment를 사용해야 합니다.
pub struct IssuedLocalSessionHandoff {
    secret: Zeroizing<[u8; 32]>,
    expires_at: Timestamp,
}

impl IssuedLocalSessionHandoff {
    #[must_use]
    pub fn secret(&self) -> &[u8; 32] {
        &self.secret
    }

    #[must_use]
    pub const fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// Handoff 교환 후 HTTP adapter가 `HttpOnly` cookie로만 전달해야 하는 session bearer입니다.
pub struct IssuedLocalSession {
    secret: Zeroizing<[u8; 32]>,
    expires_at: Timestamp,
}

impl IssuedLocalSession {
    #[must_use]
    pub fn secret(&self) -> &[u8; 32] {
        &self.secret
    }

    #[must_use]
    pub const fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

/// 유효한 server-side session을 인증한 request-scoped capability입니다.
///
/// 직접 생성·복제·직렬화할 수 없으므로 이후 provisioning handler는 이 타입의 소유권을 요구할 수
/// 있습니다.
pub struct AuthenticatedLocalSession {
    vault_id: VaultId,
    session_digest: [u8; 32],
    expires_at: Timestamp,
}

impl AuthenticatedLocalSession {
    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

impl Drop for AuthenticatedLocalSession {
    fn drop(&mut self) {
        self.session_digest.zeroize();
    }
}

#[derive(Default)]
struct SessionState {
    handoffs: HashMap<[u8; 32], Timestamp>,
    sessions: HashMap<[u8; 32], Timestamp>,
}

/// Protected native adapter만 소유해야 하는 handoff 발급 권한입니다.
#[derive(Clone)]
pub struct TrustedLocalSessionHandoffIssuer<G> {
    vault_id: VaultId,
    generator: G,
    handoff_ttl: Duration,
    max_pending_handoffs: usize,
    state: Arc<Mutex<SessionState>>,
}

/// HTTP adapter가 one-time handoff 교환과 `HttpOnly` session 인증에 사용하는 제한된 facade입니다.
/// 이 타입에는 handoff 발급 기능이 없습니다.
#[derive(Clone)]
pub struct LocalSessionGateway<G> {
    vault_id: VaultId,
    generator: G,
    session_ttl: Duration,
    max_sessions: usize,
    state: Arc<Mutex<SessionState>>,
}

impl<G> TrustedLocalSessionHandoffIssuer<G> {
    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn handoff_ttl(&self) -> Duration {
        self.handoff_ttl
    }

    #[must_use]
    pub const fn max_pending_handoffs(&self) -> usize {
        self.max_pending_handoffs
    }
}

impl<G> LocalSessionGateway<G> {
    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn session_ttl(&self) -> Duration {
        self.session_ttl
    }

    #[must_use]
    pub const fn max_sessions(&self) -> usize {
        self.max_sessions
    }
}

/// Issuer와 HTTP gateway를 동일한 bounded in-memory registry에 연결합니다.
///
/// # Errors
///
/// TTL이 0/음수거나 capacity가 0이면 fail-closed합니다.
pub fn local_session_handoff_pair<G>(
    vault_id: VaultId,
    generator: G,
    handoff_ttl: Duration,
    session_ttl: Duration,
    max_pending_handoffs: usize,
    max_sessions: usize,
) -> Result<
    (TrustedLocalSessionHandoffIssuer<G>, LocalSessionGateway<G>),
    LocalSessionHandoffConfigurationError,
>
where
    G: Clone,
{
    if !handoff_ttl.is_positive() {
        return Err(LocalSessionHandoffConfigurationError::InvalidHandoffTimeToLive);
    }
    if !session_ttl.is_positive() {
        return Err(LocalSessionHandoffConfigurationError::InvalidSessionTimeToLive);
    }
    if max_pending_handoffs == 0 {
        return Err(LocalSessionHandoffConfigurationError::ZeroHandoffCapacity);
    }
    if max_sessions == 0 {
        return Err(LocalSessionHandoffConfigurationError::ZeroSessionCapacity);
    }
    let state = Arc::new(Mutex::new(SessionState::default()));
    Ok((
        TrustedLocalSessionHandoffIssuer {
            vault_id,
            generator: generator.clone(),
            handoff_ttl,
            max_pending_handoffs,
            state: state.clone(),
        },
        LocalSessionGateway {
            vault_id,
            generator,
            session_ttl,
            max_sessions,
            state,
        },
    ))
}

impl<G> TrustedLocalSessionHandoffIssuer<G>
where
    G: ProvisioningChallengeGenerator,
{
    /// Protected native caller에게만 one-time handoff를 발급합니다.
    ///
    /// # Errors
    ///
    /// entropy, expiration 계산, registry lock/capacity 또는 identifier collision이 실패하면 발급하지
    /// 않습니다.
    pub fn issue(
        &self,
        issued_at: Timestamp,
    ) -> Result<IssuedLocalSessionHandoff, LocalSessionHandoffError<G::Error>> {
        let expires_at = expiration(issued_at, self.handoff_ttl)?;
        let secret = Zeroizing::new(
            self.generator
                .generate()
                .map_err(LocalSessionHandoffError::Generate)?,
        );
        let digest = secret_digest(HANDOFF_DOMAIN, &secret[..]);
        let mut state = self
            .state
            .lock()
            .map_err(|_| LocalSessionHandoffError::StateUnavailable)?;
        state.handoffs.retain(|_, expiry| *expiry > issued_at);
        if state.handoffs.len() >= self.max_pending_handoffs {
            return Err(LocalSessionHandoffError::HandoffCapacityReached);
        }
        match state.handoffs.entry(digest) {
            Entry::Vacant(entry) => {
                entry.insert(expires_at);
            }
            Entry::Occupied(_) => return Err(LocalSessionHandoffError::IdentifierCollision),
        }
        Ok(IssuedLocalSessionHandoff { secret, expires_at })
    }
}

impl<G> LocalSessionGateway<G>
where
    G: ProvisioningChallengeGenerator,
{
    /// One-time handoff를 제거한 뒤 별도의 session bearer로 교환합니다.
    ///
    /// # Errors
    ///
    /// handoff가 없거나 만료됐거나, entropy 또는 registry 작업이 실패하면 session을 발급하지 않습니다.
    #[allow(clippy::needless_pass_by_value)]
    pub fn exchange(
        &self,
        handoff_secret: Zeroizing<[u8; 32]>,
        exchanged_at: Timestamp,
    ) -> Result<IssuedLocalSession, LocalSessionHandoffError<G::Error>> {
        let session_expires_at = expiration(exchanged_at, self.session_ttl)?;
        let session_secret = Zeroizing::new(
            self.generator
                .generate()
                .map_err(LocalSessionHandoffError::Generate)?,
        );
        let handoff_digest = secret_digest(HANDOFF_DOMAIN, &handoff_secret[..]);
        let session_digest = secret_digest(SESSION_DOMAIN, &session_secret[..]);
        let mut state = self
            .state
            .lock()
            .map_err(|_| LocalSessionHandoffError::StateUnavailable)?;
        let handoff_expires_at = state
            .handoffs
            .remove(&handoff_digest)
            .ok_or(LocalSessionHandoffError::HandoffUnavailable)?;
        if exchanged_at >= handoff_expires_at {
            return Err(LocalSessionHandoffError::HandoffExpired);
        }
        state.sessions.retain(|_, expiry| *expiry > exchanged_at);
        if state.sessions.len() >= self.max_sessions {
            return Err(LocalSessionHandoffError::SessionCapacityReached);
        }
        match state.sessions.entry(session_digest) {
            Entry::Vacant(entry) => {
                entry.insert(session_expires_at);
            }
            Entry::Occupied(_) => return Err(LocalSessionHandoffError::IdentifierCollision),
        }
        Ok(IssuedLocalSession {
            secret: session_secret,
            expires_at: session_expires_at,
        })
    }

    /// Server-side session bearer를 검증해 request-scoped capability로 바꿉니다.
    ///
    /// # Errors
    ///
    /// session이 없거나 만료됐거나 registry lock이 손상되면 인증에 실패합니다.
    #[allow(clippy::needless_pass_by_value)]
    pub fn authenticate(
        &self,
        session_secret: Zeroizing<[u8; 32]>,
        authenticated_at: Timestamp,
    ) -> Result<AuthenticatedLocalSession, LocalSessionAuthenticationError> {
        let digest = secret_digest(SESSION_DOMAIN, &session_secret[..]);
        let mut state = self
            .state
            .lock()
            .map_err(|_| LocalSessionAuthenticationError::InvalidSession)?;
        state
            .sessions
            .retain(|_, expiry| *expiry > authenticated_at);
        let expires_at = state
            .sessions
            .get(&digest)
            .copied()
            .ok_or(LocalSessionAuthenticationError::InvalidSession)?;
        Ok(AuthenticatedLocalSession {
            vault_id: self.vault_id,
            session_digest: digest,
            expires_at,
        })
    }

    /// 명시적 logout 시 server-side session을 제거합니다.
    #[allow(clippy::needless_pass_by_value)]
    pub fn revoke(&self, session_secret: Zeroizing<[u8; 32]>) {
        let digest = secret_digest(SESSION_DOMAIN, &session_secret[..]);
        if let Ok(mut state) = self.state.lock() {
            state.sessions.remove(&digest);
        }
    }
}

impl<G> fmt::Debug for TrustedLocalSessionHandoffIssuer<G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrustedLocalSessionHandoffIssuer")
            .field("vault_id", &self.vault_id)
            .field("handoff_ttl_seconds", &self.handoff_ttl.whole_seconds())
            .field("max_pending_handoffs", &self.max_pending_handoffs)
            .field("secrets", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl<G> fmt::Debug for LocalSessionGateway<G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LocalSessionGateway")
            .field("vault_id", &self.vault_id)
            .field("session_ttl_seconds", &self.session_ttl.whole_seconds())
            .field("max_sessions", &self.max_sessions)
            .field("secrets", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn expiration<G>(
    issued_at: Timestamp,
    ttl: Duration,
) -> Result<Timestamp, LocalSessionHandoffError<G>>
where
    G: StdError + 'static,
{
    issued_at
        .as_datetime()
        .checked_add(ttl)
        .and_then(|value| Timestamp::try_from_datetime(value).ok())
        .ok_or(LocalSessionHandoffError::ExpirationOverflow)
}

fn secret_digest(domain: &[u8], secret: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(secret);
    hasher.finalize().into()
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum LocalSessionHandoffConfigurationError {
    #[error("local session handoff time-to-live must be positive")]
    InvalidHandoffTimeToLive,
    #[error("local session time-to-live must be positive")]
    InvalidSessionTimeToLive,
    #[error("local session handoff capacity must be positive")]
    ZeroHandoffCapacity,
    #[error("local session capacity must be positive")]
    ZeroSessionCapacity,
}

#[derive(Debug, Error)]
pub enum LocalSessionHandoffError<G>
where
    G: StdError + 'static,
{
    #[error("local session secure random generation failed")]
    Generate(#[source] G),
    #[error("local session expiration overflowed")]
    ExpirationOverflow,
    #[error("local session state is unavailable")]
    StateUnavailable,
    #[error("local session handoff capacity is exhausted")]
    HandoffCapacityReached,
    #[error("local session capacity is exhausted")]
    SessionCapacityReached,
    #[error("local session identifier collision")]
    IdentifierCollision,
    #[error("local session handoff is unavailable")]
    HandoffUnavailable,
    #[error("local session handoff expired")]
    HandoffExpired,
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum LocalSessionAuthenticationError {
    #[error("local session authentication failed")]
    InvalidSession,
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, convert::Infallible, sync::Mutex};

    use time::Duration;
    use zeroize::Zeroizing;

    use super::{
        LocalSessionAuthenticationError, LocalSessionHandoffError, local_session_handoff_pair,
    };
    use crate::{
        application::key_provisioning_challenge::ProvisioningChallengeGenerator,
        domain::knowledge_object::{identity::VaultId, manifest::Timestamp},
    };

    struct SequenceGenerator {
        values: Mutex<VecDeque<[u8; 32]>>,
    }

    impl Clone for SequenceGenerator {
        fn clone(&self) -> Self {
            Self {
                values: Mutex::new(self.values.lock().expect("values").clone()),
            }
        }
    }

    impl ProvisioningChallengeGenerator for SequenceGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<[u8; 32], Self::Error> {
            Ok(self
                .values
                .lock()
                .expect("values")
                .pop_front()
                .expect("value"))
        }
    }

    fn timestamp(raw: &str) -> Timestamp {
        Timestamp::parse(raw).expect("timestamp")
    }

    fn pair() -> (
        super::TrustedLocalSessionHandoffIssuer<SequenceGenerator>,
        super::LocalSessionGateway<SequenceGenerator>,
        VaultId,
    ) {
        let vault_id = VaultId::generate();
        let generator = SequenceGenerator {
            values: Mutex::new(VecDeque::from([[0x11; 32], [0x22; 32], [0x33; 32]])),
        };
        let (issuer, gateway) = local_session_handoff_pair(
            vault_id,
            generator,
            Duration::seconds(30),
            Duration::minutes(15),
            2,
            2,
        )
        .expect("pair");
        (issuer, gateway, vault_id)
    }

    #[test]
    fn exchanges_once_and_authenticates_vault_bound_session() {
        let (issuer, gateway, vault_id) = pair();
        let issued_at = timestamp("2026-08-09T00:00:00Z");
        let handoff = issuer.issue(issued_at).expect("handoff");
        let handoff_secret = Zeroizing::new(*handoff.secret());
        let replay_secret = Zeroizing::new(*handoff.secret());
        let session = gateway
            .exchange(handoff_secret, timestamp("2026-08-09T00:00:01Z"))
            .expect("session");
        let session_secret = Zeroizing::new(*session.secret());

        let authenticated = gateway
            .authenticate(session_secret, timestamp("2026-08-09T00:01:00Z"))
            .expect("authenticate");

        assert_eq!(authenticated.vault_id(), vault_id);
        assert_eq!(authenticated.expires_at(), session.expires_at());
        assert!(matches!(
            gateway.exchange(replay_secret, timestamp("2026-08-09T00:00:02Z")),
            Err(LocalSessionHandoffError::HandoffUnavailable)
        ));
    }

    #[test]
    fn expired_handoff_and_revoked_session_fail_closed() {
        let (issuer, gateway, _) = pair();
        let handoff = issuer
            .issue(timestamp("2026-08-09T00:00:00Z"))
            .expect("handoff");
        let expired = gateway.exchange(
            Zeroizing::new(*handoff.secret()),
            timestamp("2026-08-09T00:00:30Z"),
        );
        assert!(matches!(
            expired,
            Err(LocalSessionHandoffError::HandoffExpired)
        ));

        let handoff = issuer
            .issue(timestamp("2026-08-09T00:01:00Z"))
            .expect("handoff");
        let session = gateway
            .exchange(
                Zeroizing::new(*handoff.secret()),
                timestamp("2026-08-09T00:01:01Z"),
            )
            .expect("session");
        gateway.revoke(Zeroizing::new(*session.secret()));
        assert!(matches!(
            gateway.authenticate(
                Zeroizing::new(*session.secret()),
                timestamp("2026-08-09T00:01:02Z")
            ),
            Err(LocalSessionAuthenticationError::InvalidSession)
        ));
    }

    #[test]
    fn configuration_and_capacity_are_bounded() {
        let generator = SequenceGenerator {
            values: Mutex::new(VecDeque::from([[1; 32], [2; 32], [3; 32]])),
        };
        assert!(
            local_session_handoff_pair(
                VaultId::generate(),
                generator.clone(),
                Duration::ZERO,
                Duration::minutes(1),
                1,
                1,
            )
            .is_err()
        );
        let (issuer, _) = local_session_handoff_pair(
            VaultId::generate(),
            generator,
            Duration::minutes(1),
            Duration::minutes(1),
            1,
            1,
        )
        .expect("pair");
        issuer
            .issue(timestamp("2026-08-09T00:00:00Z"))
            .expect("first");
        assert!(matches!(
            issuer.issue(timestamp("2026-08-09T00:00:01Z")),
            Err(LocalSessionHandoffError::HandoffCapacityReached)
        ));
        let debug = format!("{issuer:?}");
        assert!(debug.contains("[REDACTED]"));
        assert!(!debug.contains("010101"));
    }
}
