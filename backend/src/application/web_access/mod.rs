//! Browser account lookup, Markdown permissions, hosted auth store, and session lifecycle.

mod accounts;
pub mod hosted;
mod permissions;
pub(crate) mod rate_limit;
mod sessions;

pub use accounts::{InvalidWebAccounts, WebAccounts};
pub(crate) use accounts::{PasswordAccount, validate_account};
pub use hosted::{
    ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest, CreateInviteRequest, CreatedApiToken,
    CreatedInvite, DEFAULT_INVITE_TTL_HOURS, HostedAuthError, HostedAuthOutcome, HostedAuthStore,
    HostedUserRecord, InMemoryHostedAuthStore, InvitePreview, InviteRecord, MAX_INVITE_TTL_HOURS,
    QuotaPatch, RegisterPendingRequest, RegisterWithInviteRequest, UpdateUserOutcome,
    UpdateUserRequest,
};
pub(crate) mod passwords;
pub(crate) use permissions::DirectoryAccess;
pub use permissions::{AccountStatus, PlatformRole, Role, WebAccess};
pub use rate_limit::LoginRateLimiter;
pub(crate) use sessions::{SESSION_TTL, SessionError, WebSessions};

use sha2::{Digest, Sha256};

type TokenDigest = [u8; 32];

fn token_digest(token: &str) -> Option<TokenDigest> {
    (token.len() == 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then(|| Sha256::digest(token.as_bytes()).into())
}
