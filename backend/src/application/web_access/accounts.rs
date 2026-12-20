use std::{collections::HashMap, fmt, sync::Arc};

use serde::Deserialize;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::domain::path::CanonicalPath;

use super::{Role, WebAccess, token_digest};

#[derive(Clone, Copy, Debug, Error)]
#[error("invalid web account configuration")]
pub struct InvalidWebAccounts;

#[derive(Clone, Default)]
pub struct WebAccounts(Arc<HashMap<String, Account>>);

impl fmt::Debug for WebAccounts {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WebAccounts")
            .field("count", &self.0.len())
            .finish()
    }
}

struct Account {
    access: WebAccess,
    login_digest: [u8; 32],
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
            if entry.id.is_empty()
                || entry.id.len() > 64
                || !entry
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            {
                return Err(InvalidWebAccounts);
            }
            let mut login_digest = [0; 32];
            hex::decode_to_slice(entry.login_token_sha256, &mut login_digest)
                .map_err(|_| InvalidWebAccounts)?;
            if accounts.contains_key(&entry.id)
                || accounts
                    .values()
                    .any(|account| account.login_digest == login_digest)
            {
                return Err(InvalidWebAccounts);
            }
            let root = if entry.root.is_empty() {
                None
            } else {
                Some(CanonicalPath::parse(&entry.root).map_err(|_| InvalidWebAccounts)?)
            };
            let access = WebAccess {
                id: entry.id.clone(),
                role: entry.role,
                root,
            };
            accounts.insert(
                entry.id,
                Account {
                    access,
                    login_digest,
                },
            );
        }
        Ok(Self(Arc::new(accounts)))
    }

    pub(crate) fn authenticate(&self, id: &str, token: &str) -> Option<WebAccess> {
        let presented = token_digest(token)?;
        let account = self.0.get(id);
        let expected = account.map_or(&[0; 32], |account| &account.login_digest);
        let matches = bool::from(presented.ct_eq(expected));
        account
            .filter(|_| matches)
            .map(|account| account.access.clone())
    }

    pub(crate) fn resolve_access(&self, id: &str) -> Option<WebAccess> {
        self.0.get(id).map(|account| account.access.clone())
    }
}
