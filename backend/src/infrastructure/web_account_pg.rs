use std::{
    env, fmt,
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use postgres::Client;

use crate::{
    application::web_access::{PasswordAccount, Role, WebAccounts, passwords, validate_account},
    error::AppError,
};

use super::pg_tls::connect_tls_required;

const URL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL";
const RELOAD_TTL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_RELOAD_TTL_SECS";
const DEFAULT_RELOAD_TTL_SECS: u64 = 30;
const MIN_RELOAD_TTL_SECS: u64 = 5;
const MAX_RELOAD_TTL_SECS: u64 = 3600;

fn connect(url: &str) -> Result<Client, AppError> {
    connect_tls_required(url, &["KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE"])
        .map_err(|_| AppError::WebAccountStore)
}

fn account_role(role: &str) -> Result<Role, AppError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(AppError::WebAccountStore),
    }
}

fn fetch_password_accounts(url: &str) -> Result<Vec<PasswordAccount>, AppError> {
    let mut client = connect(url)?;
    let rows = client
        .query(
            "SELECT id, role, scope_root, password_hash FROM knowledgeos_auth.knowledgeos_web_accounts",
            &[],
        )
        .map_err(|_| AppError::WebAccountStore)?;
    rows.into_iter()
        .map(|row| {
            let role: String = row.try_get(1).map_err(|_| AppError::WebAccountStore)?;
            Ok(PasswordAccount {
                id: row.try_get(0).map_err(|_| AppError::WebAccountStore)?,
                role: account_role(&role)?,
                root: row.try_get(2).map_err(|_| AppError::WebAccountStore)?,
                hash: row.try_get(3).map_err(|_| AppError::WebAccountStore)?,
            })
        })
        .collect()
}

/// Loads the hosted account snapshot with a TLS-verified connection.
///
/// # Errors
/// Returns a redacted error for connection, schema, and account validation errors.
pub fn load_web_accounts(
    fallback: WebAccounts,
    https_origin: bool,
) -> Result<WebAccounts, AppError> {
    let url = match env::var(URL_ENV) {
        Ok(url) => url,
        Err(env::VarError::NotPresent) => return Ok(fallback),
        Err(env::VarError::NotUnicode(_)) => return Err(AppError::WebAccountStore),
    };
    if !https_origin {
        return Err(AppError::InsecureTrustedOrigin);
    }
    let entries = fetch_password_accounts(&url)?;
    fallback
        .with_password_accounts(entries)
        .map_err(|_| AppError::WebAccountStore)
}

#[derive(Clone)]
struct CachedAccounts {
    accounts: WebAccounts,
    loaded_at: Instant,
}

#[derive(Clone)]
struct HostedAccountSource {
    url: String,
    fallback: WebAccounts,
    ttl: Duration,
}

/// 호스팅 모드에서 `PostgreSQL` 계정 테이블을 TTL 주기로 동적 재조회하고,
/// 독립/테스트 모드에서는 정적 스냅샷을 제공하는 계정 저장소 래퍼입니다.
#[derive(Clone)]
pub struct LiveWebAccounts {
    cached: Arc<RwLock<CachedAccounts>>,
    hosted: Option<HostedAccountSource>,
}

impl fmt::Debug for LiveWebAccounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveWebAccounts")
            .field("dynamic_reload", &self.hosted.is_some())
            .finish_non_exhaustive()
    }
}

impl LiveWebAccounts {
    #[must_use]
    pub fn static_only(accounts: WebAccounts) -> Self {
        Self {
            cached: Arc::new(RwLock::new(CachedAccounts {
                accounts,
                loaded_at: Instant::now(),
            })),
            hosted: None,
        }
    }

    #[must_use]
    pub fn from_hosted(fallback: WebAccounts, initial: WebAccounts, https_origin: bool) -> Self {
        let hosted = if https_origin {
            env::var(URL_ENV).ok().filter(|v| !v.is_empty()).map(|url| {
                let ttl_secs = env::var(RELOAD_TTL_ENV)
                    .ok()
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(DEFAULT_RELOAD_TTL_SECS)
                    .clamp(MIN_RELOAD_TTL_SECS, MAX_RELOAD_TTL_SECS);
                HostedAccountSource {
                    url,
                    fallback,
                    ttl: Duration::from_secs(ttl_secs),
                }
            })
        } else {
            None
        };
        Self {
            cached: Arc::new(RwLock::new(CachedAccounts {
                accounts: initial,
                loaded_at: Instant::now(),
            })),
            hosted,
        }
    }

    #[must_use]
    pub fn is_stale(&self) -> bool {
        let Some(hosted) = &self.hosted else {
            return false;
        };
        self.cached
            .read()
            .is_ok_and(|guard| guard.loaded_at.elapsed() >= hosted.ttl)
    }

    #[must_use]
    pub fn snapshot(&self) -> WebAccounts {
        self.cached
            .read()
            .map(|guard| guard.accounts.clone())
            .unwrap_or_default()
    }

    /// TTL이 만료된 경우 `PostgreSQL`에서 계정 목록을 재조회해 원자적으로 교체합니다.
    /// 일시적 DB 장애 시 기존 유효 스냅샷을 유지하고 경고 로그를 남깁니다.
    #[must_use]
    pub fn reload_if_stale(&self) -> WebAccounts {
        let Some(hosted) = &self.hosted else {
            return self.snapshot();
        };
        if !self.is_stale() {
            return self.snapshot();
        }
        let refreshed = fetch_password_accounts(&hosted.url).and_then(|entries| {
            hosted
                .fallback
                .clone()
                .with_password_accounts(entries)
                .map_err(|_| AppError::WebAccountStore)
        });
        match refreshed {
            Ok(next_accounts) => {
                if let Ok(mut guard) = self.cached.write() {
                    guard.accounts = next_accounts.clone();
                    guard.loaded_at = Instant::now();
                }
                next_accounts
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "failed to reload hosted web accounts from PostgreSQL; retaining cached snapshot"
                );
                if let Ok(mut guard) = self.cached.write() {
                    guard.loaded_at = Instant::now();
                    return guard.accounts.clone();
                }
                self.snapshot()
            }
        }
    }
}

/// Creates or replaces a hosted password account, storing only the PHC hash.
///
/// # Errors
/// Returns a redacted error for invalid input, database configuration, or persistence failures.
pub fn set_web_account(id: &str, role: &str, root: &str, password: &str) -> Result<(), AppError> {
    let parsed_role = account_role(role)?;
    validate_account(id, parsed_role, root).map_err(|_| AppError::InvalidWebAccounts)?;
    let hash = passwords::hash_password(password).ok_or(AppError::WebPassword)?;
    let url = env::var(URL_ENV).map_err(|_| AppError::WebAccountStore)?;
    connect(&url)?
        .execute(
            "INSERT INTO knowledgeos_auth.knowledgeos_web_accounts (id, role, scope_root, password_hash)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (id) DO UPDATE SET role = EXCLUDED.role,
                 scope_root = EXCLUDED.scope_root, password_hash = EXCLUDED.password_hash",
            &[&id, &role, &root, &hash],
        )
        .map_err(|_| AppError::WebAccountStore)?;
    Ok(())
}
