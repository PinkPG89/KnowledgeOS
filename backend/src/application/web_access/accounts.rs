use std::{collections::HashMap, fmt, sync::Arc};

use serde::Deserialize;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::domain::path::CanonicalPath;

use super::{Role, WebAccess, passwords, token_digest};

#[derive(Clone, Copy, Debug, Error)]
#[error("invalid web account configuration")]
pub struct InvalidWebAccounts;

#[derive(Clone, Default)]
pub struct WebAccounts {
    accounts: Arc<HashMap<String, Account>>,
    dummy_password_hash: Option<Arc<str>>,
}

impl fmt::Debug for WebAccounts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebAccounts")
            .field("count", &self.accounts.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
struct Account {
    access: WebAccess,
    login_digest: Option<[u8; 32]>,
    password_hash: Option<String>,
}

#[cfg(test)]
pub(crate) struct PasswordAccount {
    pub id: String,
    pub role: Role,
    pub root: String,
    pub hash: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountConfig {
    id: String,
    role: Role,
    root: String,
    login_token_sha256: String,
}

impl WebAccounts {
    /// Loads an array of accounts without retaining the original configuration text.
    ///
    /// # Errors
    /// Rejects invalid account fields, paths, and duplicate account IDs or credentials.
    pub fn from_json(source: &[u8]) -> Result<Self, InvalidWebAccounts> {
        let entries: Vec<AccountConfig> =
            serde_json::from_slice(source).map_err(|_| InvalidWebAccounts)?;
        let mut accounts = HashMap::<String, Account>::new();
        for entry in entries {
            let mut login_digest = [0; 32];
            hex::decode_to_slice(entry.login_token_sha256, &mut login_digest)
                .map_err(|_| InvalidWebAccounts)?;
            if accounts.contains_key(&entry.id)
                || accounts
                    .values()
                    .any(|account| account.login_digest == Some(login_digest))
            {
                return Err(InvalidWebAccounts);
            }
            let access = validate_account(&entry.id, entry.role, &entry.root)?;
            accounts.insert(
                entry.id,
                Account {
                    access,
                    login_digest: Some(login_digest),
                    password_hash: None,
                },
            );
        }
        Ok(Self {
            accounts: Arc::new(accounts),
            dummy_password_hash: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_password_accounts(
        mut self,
        entries: Vec<PasswordAccount>,
    ) -> Result<Self, InvalidWebAccounts> {
        let accounts = Arc::make_mut(&mut self.accounts);
        for entry in entries {
            if accounts.contains_key(&entry.id)
                || passwords::parse_password_hash(&entry.hash).is_none()
            {
                return Err(InvalidWebAccounts);
            }
            let access = validate_account(&entry.id, entry.role, &entry.root)?;
            accounts.insert(
                entry.id,
                Account {
                    access,
                    login_digest: None,
                    password_hash: Some(entry.hash),
                },
            );
        }
        self.dummy_password_hash = Some(passwords::dummy_hash().ok_or(InvalidWebAccounts)?.into());
        Ok(self)
    }

    pub(crate) fn authenticate_token(&self, id: &str, token: &str) -> Option<WebAccess> {
        let presented = token_digest(token)?;
        let account = self.accounts.get(id);
        let digest = account.and_then(|account| account.login_digest.as_ref());
        let expected = digest.unwrap_or(&[0; 32]);
        let matches = bool::from(presented.ct_eq(expected));
        account
            .filter(|_| matches && digest.is_some())
            .map(|account| account.access.clone())
    }

    pub(crate) fn authenticate_login(
        &self,
        id: &str,
        secret: &str,
        password_only: bool,
    ) -> Option<WebAccess> {
        let account = self.accounts.get(id);
        if !password_only && self.dummy_password_hash.is_none() {
            return self.authenticate_token(id, secret);
        }
        let hash = account.and_then(|account| account.password_hash.as_deref());
        let candidate = hash.or(self.dummy_password_hash.as_deref());
        if candidate.is_some_and(|candidate| passwords::verify_password(secret, candidate))
            && hash.is_some()
        {
            return account.map(|account| account.access.clone());
        }
        None
    }

    pub(crate) fn resolve_access(&self, id: &str) -> Option<WebAccess> {
        self.accounts.get(id).map(|account| account.access.clone())
    }

    pub(crate) fn has_password_verifier(&self) -> bool {
        self.dummy_password_hash.is_some()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    #[must_use]
    pub fn has_editor(&self) -> bool {
        self.accounts
            .values()
            .any(|account| account.access.can_edit())
    }
}

pub(crate) fn validate_account(
    id: &str,
    role: Role,
    root: &str,
) -> Result<WebAccess, InvalidWebAccounts> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(InvalidWebAccounts);
    }
    let root = if root.is_empty() {
        None
    } else {
        Some(CanonicalPath::parse(root).map_err(|_| InvalidWebAccounts)?)
    };
    Ok(WebAccess::new(id.to_owned(), role, root))
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn hosted_passwords_and_mcp_tokens_are_separate() {
        let password = "  테스트 password with spaces  ";
        let token = "a".repeat(64);
        let legacy = serde_json::json!([{
            "id": "agent",
            "role": "reader",
            "root": "team",
            "login_token_sha256": hex::encode(Sha256::digest(token.as_bytes())),
        }]);
        let legacy = WebAccounts::from_json(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        let hash = passwords::hash_password(password).unwrap();
        assert_ne!(hash, passwords::hash_password(password).unwrap());
        let hosted = legacy
            .with_password_accounts(vec![PasswordAccount {
                id: "editor".into(),
                role: Role::Editor,
                root: "team".into(),
                hash,
            }])
            .unwrap();
        assert!(
            hosted
                .authenticate_login("editor", password, true)
                .is_some()
        );
        assert!(
            hosted
                .authenticate_login("editor", password, false)
                .is_some()
        );
        assert!(
            hosted
                .authenticate_login("editor", password.trim(), true)
                .is_none()
        );
        assert!(
            hosted
                .authenticate_login("unknown", password, true)
                .is_none()
        );
        assert!(hosted.authenticate_token("editor", password).is_none());
        assert!(hosted.authenticate_token("agent", &token).is_some());
        assert!(hosted.authenticate_login("agent", &token, false).is_none());
    }
}
