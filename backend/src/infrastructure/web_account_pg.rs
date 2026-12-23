use std::{env, time::Duration};

use native_tls::{Certificate, TlsConnector};
use postgres::{Client, Config, config::SslMode};
use postgres_native_tls::MakeTlsConnector;

use crate::{
    application::web_access::{PasswordAccount, Role, WebAccounts, passwords, validate_account},
    error::AppError,
};

const URL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL";

fn connect(url: &str) -> Result<Client, AppError> {
    let mut config: Config = url.parse().map_err(|_| AppError::WebAccountStore)?;
    config.ssl_mode(SslMode::Require);
    config.connect_timeout(Duration::from_secs(5));
    let mut tls = TlsConnector::builder();
    if let Some(path) = env::var_os("KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE") {
        let pem = std::fs::read(path).map_err(|_| AppError::WebAccountStore)?;
        let certificate = Certificate::from_pem(&pem).map_err(|_| AppError::WebAccountStore)?;
        tls.add_root_certificate(certificate);
    }
    let tls = tls.build().map_err(|_| AppError::WebAccountStore)?;
    config
        .connect(MakeTlsConnector::new(tls))
        .map_err(|_| AppError::WebAccountStore)
}

fn account_role(role: &str) -> Result<Role, AppError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(AppError::WebAccountStore),
    }
}

/// Loads the hosted account snapshot with a TLS-verified connection. Reloading
/// it requires a server restart, which also expires in-memory sessions.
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
    let mut client = connect(&url)?;
    let rows = client
        .query(
            "SELECT id, role, scope_root, password_hash FROM knowledgeos_auth.knowledgeos_web_accounts",
            &[],
        )
        .map_err(|_| AppError::WebAccountStore)?;
    let entries = rows
        .into_iter()
        .map(|row| {
            let role: String = row.try_get(1).map_err(|_| AppError::WebAccountStore)?;
            Ok(PasswordAccount {
                id: row.try_get(0).map_err(|_| AppError::WebAccountStore)?,
                role: account_role(&role)?,
                root: row.try_get(2).map_err(|_| AppError::WebAccountStore)?,
                hash: row.try_get(3).map_err(|_| AppError::WebAccountStore)?,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    fallback
        .with_password_accounts(entries)
        .map_err(|_| AppError::WebAccountStore)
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
