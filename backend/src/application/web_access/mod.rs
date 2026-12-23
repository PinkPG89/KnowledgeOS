//! Browser account lookup, Markdown permissions, and session lifecycle.

mod accounts;
mod permissions;
mod sessions;

pub use accounts::{InvalidWebAccounts, WebAccounts};
pub(crate) use accounts::{PasswordAccount, validate_account};
pub(crate) mod passwords;
pub(crate) use permissions::DirectoryAccess;
pub use permissions::{Role, WebAccess};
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
