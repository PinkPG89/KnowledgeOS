use std::{
    env, fmt,
    sync::{Arc, Mutex, RwLock},
    time::{Duration, Instant},
};

use postgres::{Client, Row, error::SqlState};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    application::web_access::{
        AccountStatus, ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest,
        CreateInviteRequest, CreatedApiToken, CreatedInvite, HostedAuthError, HostedAuthOutcome,
        HostedAuthStore, HostedUserRecord, InvitePreview, InviteRecord, MAX_INVITE_TTL_HOURS,
        PasswordAccount, PlatformRole, QuotaPatch, RegisterPendingRequest,
        RegisterWithInviteRequest, Role, UpdateUserOutcome, UpdateUserRequest, WebAccess,
        WebAccounts, hosted, passwords, validate_account,
    },
    domain::path::CanonicalPath,
    error::AppError,
};

use super::pg_tls::connect_accounts_postgres;

pub const ACCOUNTS_POSTGRES_URL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL";
const RELOAD_TTL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_RELOAD_TTL_SECS";
const DEFAULT_RELOAD_TTL_SECS: u64 = 30;
const MIN_RELOAD_TTL_SECS: u64 = 5;
const MAX_RELOAD_TTL_SECS: u64 = 3600;
const MAX_IDLE_PG_CONNECTIONS: usize = 8;

const USER_SELECT_COLS: &str = "\
    id, display_name, platform_role, status, vault_id, doc_role, scope_root, \
    storage_quota_bytes, \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(disabled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

const INVITE_SELECT_COLS: &str = "\
    invite_id, suggested_user_id, display_name, doc_role, scope_root, \
    auto_create_user_folder, storage_quota_bytes, created_by, \
    to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    consumed_by, \
    to_char(consumed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    CASE \
        WHEN consumed_at IS NOT NULL THEN 'consumed' \
        WHEN revoked_at IS NOT NULL THEN 'revoked' \
        WHEN expires_at <= NOW() THEN 'expired' \
        ELSE 'active' \
    END";

const API_TOKEN_SELECT_COLS: &str = "\
    token_id, user_id, label, doc_role, scope_root, \
    to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(last_used_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(revoked_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

fn connect(url: &str) -> Result<Client, AppError> {
    connect_accounts_postgres(url).map_err(|_| AppError::WebAccountStore)
}

fn parse_role(role: &str) -> Result<Role, HostedAuthError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(HostedAuthError::Unavailable),
    }
}

fn parse_platform_role(role: &str) -> Result<PlatformRole, HostedAuthError> {
    match role {
        "user" => Ok(PlatformRole::User),
        "ops_admin" => Ok(PlatformRole::OpsAdmin),
        _ => Err(HostedAuthError::Unavailable),
    }
}

fn parse_status(status: &str) -> Result<AccountStatus, HostedAuthError> {
    match status {
        "pending_approval" => Ok(AccountStatus::PendingApproval),
        "active" => Ok(AccountStatus::Active),
        "disabled" => Ok(AccountStatus::Disabled),
        _ => Err(HostedAuthError::Unavailable),
    }
}

fn account_role(role: &str) -> Result<Role, AppError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(AppError::WebAccountStore),
    }
}

fn row_to_user(row: &Row) -> Result<HostedUserRecord, HostedAuthError> {
    let raw_platform: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
    let raw_status: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    let raw_doc_role: String = row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(HostedUserRecord {
        id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        display_name: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        platform_role: parse_platform_role(&raw_platform)?,
        status: parse_status(&raw_status)?,
        vault_id: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        storage_quota_bytes: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
        updated_at: row.try_get(9).map_err(|_| HostedAuthError::Unavailable)?,
        disabled_at: row.try_get(10).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

fn row_to_invite(row: &Row) -> Result<InviteRecord, HostedAuthError> {
    let raw_doc_role: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(InviteRecord {
        invite_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        suggested_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        display_name: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        auto_create_user_folder: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
        storage_quota_bytes: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        created_by: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        expires_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
        consumed_by: row.try_get(9).map_err(|_| HostedAuthError::Unavailable)?,
        consumed_at: row.try_get(10).map_err(|_| HostedAuthError::Unavailable)?,
        revoked_at: row.try_get(11).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(12).map_err(|_| HostedAuthError::Unavailable)?,
        status: row.try_get(13).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

fn row_to_api_token(row: &Row) -> Result<ApiTokenRecord, HostedAuthError> {
    let raw_doc_role: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(ApiTokenRecord {
        token_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
        user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
        label: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
        doc_role: parse_role(&raw_doc_role)?,
        scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
        expires_at: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
        last_used_at: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
        revoked_at: row.try_get(7).map_err(|_| HostedAuthError::Unavailable)?,
        created_at: row.try_get(8).map_err(|_| HostedAuthError::Unavailable)?,
    })
}

fn access_from_fields(
    id: String,
    doc_role: Role,
    scope_root: &str,
    platform_role: PlatformRole,
) -> Result<WebAccess, HostedAuthError> {
    let root = if scope_root.is_empty() {
        None
    } else {
        Some(CanonicalPath::parse(scope_root).map_err(|_| HostedAuthError::Unavailable)?)
    };
    Ok(WebAccess::new(id, doc_role, root).with_platform_role(platform_role))
}

fn map_pg_err(err: &postgres::Error) -> HostedAuthError {
    if err.code() == Some(&SqlState::UNIQUE_VIOLATION) {
        HostedAuthError::AccountAlreadyExists
    } else {
        tracing::error!(%err, "PostgreSQL hosted auth query failed");
        HostedAuthError::Unavailable
    }
}

fn insert_audit_tx(
    tx: &mut postgres::Transaction<'_>,
    actor_user_id: Option<&str>,
    target_user_id: Option<&str>,
    action: &str,
    details: &Value,
) -> Result<(), HostedAuthError> {
    let serialized = serde_json::to_string(details).map_err(|_| HostedAuthError::Unavailable)?;
    tx.execute(
        "INSERT INTO knowledgeos_auth.audit_events (actor_user_id, target_user_id, action, details_json)
         VALUES ($1, $2, $3, $4::text::jsonb)",
        &[&actor_user_id, &target_user_id, &action, &serialized],
    )
    .map_err(|err| map_pg_err(&err))?;
    Ok(())
}

/// 단일 `knowledgeos` `PostgreSQL` DB의 `knowledgeos_auth` 스키마를 온디맨드 단건 조회·트랜잭션으로
/// 관리하는 호스팅 인증/계정/초대/영속 세션/Scoped MCP 토큰/감사 저장소입니다.
pub struct PgAuthStore {
    url: Zeroizing<String>,
    pool: Mutex<Vec<Client>>,
    dummy_password_hash: String,
}

impl fmt::Debug for PgAuthStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgAuthStore").finish_non_exhaustive()
    }
}

impl PgAuthStore {
    /// `PostgreSQL` 호스팅 인증 저장소를 열고 `knowledgeos_auth.users` 테이블 접근을 검증합니다.
    ///
    /// # Errors
    /// 연결, TLS 검증 또는 스키마 확인에 실패하면 [`AppError::WebAccountStore`]를 반환합니다.
    pub fn open(url: String) -> Result<Self, AppError> {
        let mut client = connect(&url)?;
        client
            .simple_query(
                "SELECT 1 FROM knowledgeos_auth.users LIMIT 0; \
                 SELECT 1 FROM knowledgeos_auth.invitations LIMIT 0; \
                 SELECT 1 FROM knowledgeos_auth.web_sessions LIMIT 0; \
                 SELECT 1 FROM knowledgeos_auth.api_tokens LIMIT 0; \
                 SELECT 1 FROM knowledgeos_auth.audit_events LIMIT 0;",
            )
            .map_err(|err| {
                tracing::error!(%err, "knowledgeos_auth v2 schema check failed");
                AppError::WebAccountStore
            })?;
        let dummy_password_hash = passwords::dummy_hash().ok_or(AppError::WebAccountStore)?;
        Ok(Self {
            url: Zeroizing::new(url),
            pool: Mutex::new(vec![client]),
            dummy_password_hash,
        })
    }

    /// 환경 변수 `KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL`이 설정된 경우 `PgAuthStore`를 초기화합니다.
    ///
    /// # Errors
    /// 환경 변수가 비정상 UTF-8이거나, HTTPS Origin 없이 설정되었거나, DB 초기화에 실패하면 오류를 반환합니다.
    pub fn from_env(https_origin: bool) -> Result<Option<Self>, AppError> {
        let url = match env::var(ACCOUNTS_POSTGRES_URL_ENV) {
            Ok(url) if !url.trim().is_empty() => url,
            Ok(_) | Err(env::VarError::NotPresent) => return Ok(None),
            Err(env::VarError::NotUnicode(_)) => return Err(AppError::WebAccountStore),
        };
        if !https_origin {
            return Err(AppError::InsecureTrustedOrigin);
        }
        Self::open(url).map(Some)
    }

    fn checkout(&self) -> Result<Client, HostedAuthError> {
        let cached = self
            .pool
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?
            .pop();
        if let Some(client) = cached
            && !client.is_closed()
        {
            return Ok(client);
        }
        connect_accounts_postgres(&self.url).map_err(|err| {
            tracing::error!(%err, "failed to open PostgreSQL connection for PgAuthStore");
            HostedAuthError::Unavailable
        })
    }

    fn checkin(&self, client: Client) {
        if client.is_closed() {
            return;
        }
        if let Ok(mut pool) = self.pool.lock()
            && pool.len() < MAX_IDLE_PG_CONNECTIONS
        {
            pool.push(client);
        }
    }

    fn with_client<T, F>(&self, op: F) -> Result<T, HostedAuthError>
    where
        F: Fn(&mut Client) -> Result<T, HostedAuthError>,
    {
        let mut client = self.checkout()?;
        let result = op(&mut client);
        match result {
            Ok(value) => {
                self.checkin(client);
                Ok(value)
            }
            Err(HostedAuthError::Unavailable) if client.is_closed() => {
                // 끊어진 유휴 커넥션이었으면 1회 새 연결로 재시도합니다.
                let mut fresh = connect_accounts_postgres(&self.url)
                    .map_err(|_| HostedAuthError::Unavailable)?;
                let retried = op(&mut fresh);
                if retried.is_ok() {
                    self.checkin(fresh);
                }
                retried
            }
            Err(err) => {
                self.checkin(client);
                Err(err)
            }
        }
    }
}

impl HostedAuthStore for PgAuthStore {
    fn authenticate_password(
        &self,
        user_id: &str,
        password: &str,
    ) -> Result<HostedAuthOutcome, HostedAuthError> {
        let row_data: Option<(String, String, String, String, String)> =
            self.with_client(|client| {
                let row = client
                    .query_opt(
                        "SELECT status, platform_role, doc_role, scope_root, password_hash
                         FROM knowledgeos_auth.users
                         WHERE id = $1",
                        &[&user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?;
                match row {
                    Some(r) => Ok(Some((
                        r.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(3).map_err(|_| HostedAuthError::Unavailable)?,
                        r.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
                    ))),
                    None => Ok(None),
                }
            })?;

        let hash = row_data
            .as_ref()
            .map_or(self.dummy_password_hash.as_str(), |d| d.4.as_str());
        let verified = passwords::verify_password(password, hash);
        let Some((raw_status, raw_platform, raw_doc_role, scope_root, _)) = row_data else {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        };
        if !verified {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        }
        match parse_status(&raw_status)? {
            AccountStatus::Active => {
                let access = access_from_fields(
                    user_id.to_owned(),
                    parse_role(&raw_doc_role)?,
                    &scope_root,
                    parse_platform_role(&raw_platform)?,
                )?;
                Ok(HostedAuthOutcome::Active(access))
            }
            AccountStatus::PendingApproval => Ok(HostedAuthOutcome::PendingApproval),
            AccountStatus::Disabled => Ok(HostedAuthOutcome::Disabled),
        }
    }

    fn issue_session(
        &self,
        user_id: &str,
        previous_token: Option<&str>,
        ttl: Duration,
    ) -> Result<Zeroizing<String>, HostedAuthError> {
        let token = hosted::generate_hex_secret()?;
        let digest = hosted::hosted_session_digest(&token).ok_or(HostedAuthError::Unavailable)?;
        let prev_digest = previous_token.and_then(hosted::hosted_session_digest);
        let session_id = Uuid::now_v7().to_string();
        let ttl_secs = i64::try_from(ttl.as_secs()).unwrap_or(8 * 3600);
        let digest_slice: &[u8] = &digest;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            if let Some(prev) = prev_digest {
                let prev_slice: &[u8] = &prev;
                tx.execute(
                    "UPDATE knowledgeos_auth.web_sessions
                     SET revoked_at = NOW()
                     WHERE token_sha256 = $1 AND revoked_at IS NULL",
                    &[&prev_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            }
            tx.execute(
                "INSERT INTO knowledgeos_auth.web_sessions
                    (session_id, user_id, token_sha256, expires_at)
                 VALUES ($1, $2, $3, NOW() + ($4::bigint * INTERVAL '1 second'))",
                &[&session_id, &user_id, &digest_slice, &ttl_secs],
            )
            .map_err(|err| map_pg_err(&err))?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })?;
        Ok(token)
    }

    fn resolve_session(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, HostedAuthError> {
        let digest = hosted::hosted_session_digest(token).ok_or(HostedAuthError::InvalidSession)?;
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT s.session_id, u.id, u.doc_role, u.scope_root, u.platform_role
                     FROM knowledgeos_auth.web_sessions s
                     JOIN knowledgeos_auth.users u ON u.id = s.user_id
                     WHERE s.token_sha256 = $1
                       AND s.revoked_at IS NULL
                       AND s.expires_at > NOW()
                       AND u.status = 'active'",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidSession)?;
            let session_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let user_id: String = row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            if expected_account.is_some_and(|exp| exp != user_id) {
                return Err(HostedAuthError::InvalidSession);
            }
            let raw_doc_role: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            let scope_root: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
            let _ = client.execute(
                "UPDATE knowledgeos_auth.web_sessions
                 SET last_seen_at = NOW()
                 WHERE session_id = $1 AND last_seen_at < NOW() - INTERVAL '1 minute'",
                &[&session_id],
            );
            access_from_fields(
                user_id,
                parse_role(&raw_doc_role)?,
                &scope_root,
                parse_platform_role(&raw_platform)?,
            )
        })
    }

    fn revoke_session(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), HostedAuthError> {
        let Some(digest) = token.and_then(hosted::hosted_session_digest) else {
            return Ok(());
        };
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT user_id FROM knowledgeos_auth.web_sessions WHERE token_sha256 = $1",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            if let Some(row) = row {
                let user_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
                if expected_account.is_some_and(|exp| exp != user_id) {
                    return Err(HostedAuthError::InvalidSession);
                }
                client
                    .execute(
                        "UPDATE knowledgeos_auth.web_sessions
                         SET revoked_at = NOW()
                         WHERE token_sha256 = $1 AND revoked_at IS NULL",
                        &[&digest_slice],
                    )
                    .map_err(|err| map_pg_err(&err))?;
            }
            Ok(())
        })
    }

    fn resolve_active_access(&self, user_id: &str) -> Result<Option<WebAccess>, HostedAuthError> {
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT doc_role, scope_root, platform_role
                     FROM knowledgeos_auth.users
                     WHERE id = $1 AND status = 'active'",
                    &[&user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let raw_doc_role: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let scope_root: String = row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            Ok(Some(access_from_fields(
                user_id.to_owned(),
                parse_role(&raw_doc_role)?,
                &scope_root,
                parse_platform_role(&raw_platform)?,
            )?))
        })
    }

    fn authenticate_api_token(
        &self,
        expected_account: Option<&str>,
        raw_token: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError> {
        let Some(digest) = hosted::api_token_digest(raw_token) else {
            return Ok(None);
        };
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT t.token_id, t.doc_role, t.scope_root,
                            u.id, u.doc_role, u.scope_root, u.platform_role
                     FROM knowledgeos_auth.api_tokens t
                     JOIN knowledgeos_auth.users u ON u.id = t.user_id
                     WHERE t.token_sha256 = $1
                       AND t.revoked_at IS NULL
                       AND (t.expires_at IS NULL OR t.expires_at > NOW())
                       AND u.status = 'active'",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let token_id: String = row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_token_role: String =
                row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?;
            let token_scope_root: String =
                row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?;
            let user_id: String = row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            if expected_account.is_some_and(|exp| exp != user_id) {
                return Ok(None);
            }
            let raw_user_role: String =
                row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
            let user_scope_root: String =
                row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String =
                row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?;

            let user_access = access_from_fields(
                user_id,
                parse_role(&raw_user_role)?,
                &user_scope_root,
                parse_platform_role(&raw_platform)?,
            )?;
            let token_root = if token_scope_root.is_empty() {
                None
            } else {
                Some(
                    CanonicalPath::parse(&token_scope_root)
                        .map_err(|_| HostedAuthError::Unavailable)?,
                )
            };
            let effective = user_access.intersect(parse_role(&raw_token_role)?, token_root.as_ref());
            if effective.is_some() {
                let _ = client.execute(
                    "UPDATE knowledgeos_auth.api_tokens SET last_used_at = NOW() WHERE token_id = $1",
                    &[&token_id],
                );
            }
            Ok(effective)
        })
    }

    fn peek_invite(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError> {
        let digest =
            hosted::invite_token_digest(raw_token).ok_or(HostedAuthError::InvalidInvite)?;
        let digest_slice: &[u8] = &digest;
        self.with_client(|client| {
            let row = client
                .query_opt(
                    "SELECT invite_id, suggested_user_id, display_name, doc_role, scope_root,
                            auto_create_user_folder,
                            to_char(expires_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.invitations
                     WHERE token_sha256 = $1
                       AND consumed_at IS NULL
                       AND revoked_at IS NULL
                       AND expires_at > NOW()",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidInvite)?;
            let raw_doc_role: String =
                row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?;
            Ok(InvitePreview {
                invite_id: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                suggested_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                display_name: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                doc_role: parse_role(&raw_doc_role)?,
                scope_root: row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?,
                auto_create_user_folder: row
                    .try_get(5)
                    .map_err(|_| HostedAuthError::Unavailable)?,
                expires_at: row.try_get(6).map_err(|_| HostedAuthError::Unavailable)?,
            })
        })
    }

    #[allow(clippy::too_many_lines)]
    fn register_with_invite(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError> {
        hosted::validate_user_id(&request.user_id)?;
        let digest = hosted::invite_token_digest(&request.invite_token)
            .ok_or(HostedAuthError::InvalidInvite)?;
        let password_hash =
            passwords::hash_password(&request.password).ok_or(HostedAuthError::InvalidPassword)?;
        let requested_display = request
            .display_name
            .as_deref()
            .map(hosted::validate_display_name)
            .transpose()?;
        let digest_slice: &[u8] = &digest;
        let kdf_version = passwords::CURRENT_KDF_VERSION;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let invite_row = tx
                .query_opt(
                    "SELECT invite_id, display_name, doc_role, scope_root,
                            auto_create_user_folder, storage_quota_bytes
                     FROM knowledgeos_auth.invitations
                     WHERE token_sha256 = $1
                       AND consumed_at IS NULL
                       AND revoked_at IS NULL
                       AND expires_at > NOW()
                     FOR UPDATE",
                    &[&digest_slice],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::InvalidInvite)?;

            let invite_id: String = invite_row
                .try_get(0)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let inv_display: String = invite_row
                .try_get(1)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let raw_doc_role: String = invite_row
                .try_get(2)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let inv_scope: String = invite_row
                .try_get(3)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let auto_folder: bool = invite_row
                .try_get(4)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let quota: Option<i64> = invite_row
                .try_get(5)
                .map_err(|_| HostedAuthError::Unavailable)?;

            let scope_root = if auto_folder {
                format!("users/{}", request.user_id)
            } else {
                inv_scope
            };
            let display_name = requested_display
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if inv_display.is_empty() {
                        request.user_id.clone()
                    } else {
                        inv_display
                    }
                });

            let insert_sql = format!(
                "INSERT INTO knowledgeos_auth.users
                    (id, display_name, platform_role, status, doc_role, scope_root,
                     password_hash, kdf_version, storage_quota_bytes)
                 VALUES ($1, $2, 'user', 'active', $3, $4, $5, $6, $7)
                 RETURNING {USER_SELECT_COLS}"
            );
            let user_row = tx
                .query_one(
                    &insert_sql,
                    &[
                        &request.user_id,
                        &display_name,
                        &raw_doc_role,
                        &scope_root,
                        &password_hash,
                        &kdf_version,
                        &quota,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;

            tx.execute(
                "UPDATE knowledgeos_auth.invitations
                 SET consumed_by = $1, consumed_at = NOW()
                 WHERE invite_id = $2",
                &[&request.user_id, &invite_id],
            )
            .map_err(|err| map_pg_err(&err))?;

            insert_audit_tx(
                &mut tx,
                Some(&request.user_id),
                Some(&request.user_id),
                "user_registered",
                &json!({
                    "mode": "invite",
                    "invite_id": invite_id,
                    "doc_role": raw_doc_role,
                    "scope_root": scope_root,
                    "auto_create_user_folder": auto_folder,
                }),
            )?;

            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok((row_to_user(&user_row)?, auto_folder))
        })
    }

    fn register_pending_approval(
        &self,
        request: &RegisterPendingRequest,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        hosted::validate_user_id(&request.user_id)?;
        let display_name = hosted::validate_display_name(&request.display_name)?;
        let final_display = if display_name.is_empty() {
            request.user_id.clone()
        } else {
            display_name
        };
        let password_hash =
            passwords::hash_password(&request.password).ok_or(HostedAuthError::InvalidPassword)?;
        let kdf_version = passwords::CURRENT_KDF_VERSION;

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let insert_sql = format!(
                "INSERT INTO knowledgeos_auth.users
                    (id, display_name, platform_role, status, doc_role, scope_root,
                     password_hash, kdf_version)
                 VALUES ($1, $2, 'user', 'pending_approval', 'reader', '', $3, $4)
                 RETURNING {USER_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &insert_sql,
                    &[
                        &request.user_id,
                        &final_display,
                        &password_hash,
                        &kdf_version,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            insert_audit_tx(
                &mut tx,
                Some(&request.user_id),
                Some(&request.user_id),
                "user_registered",
                &json!({ "mode": "pending_approval" }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_user(&row)
        })
    }

    fn create_invite(
        &self,
        actor_user_id: &str,
        request: &CreateInviteRequest,
    ) -> Result<CreatedInvite, HostedAuthError> {
        if let Some(suggested) = request.suggested_user_id.as_deref() {
            hosted::validate_user_id(suggested)?;
        }
        let display_name = hosted::validate_display_name(&request.display_name)?;
        let scope_root = if request.auto_create_user_folder {
            String::new()
        } else {
            hosted::validate_scope_root(&request.scope_root)?
        };
        if let Some(quota) = request.storage_quota_bytes
            && quota <= 0
        {
            return Err(HostedAuthError::InvalidInput(
                "storage_quota_bytes must be positive",
            ));
        }
        if request.expires_in_hours == 0 || request.expires_in_hours > MAX_INVITE_TTL_HOURS {
            return Err(HostedAuthError::InvalidInput("invalid expires_in_hours"));
        }
        let raw_token = hosted::generate_hex_secret()?;
        let digest = hosted::invite_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let digest_slice: &[u8] = &digest;
        let invite_id = Uuid::now_v7().to_string();
        let doc_role_str = request.doc_role.as_str();
        let expires_hours = i64::try_from(request.expires_in_hours).unwrap_or(48);

        let record = self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let sql = format!(
                "INSERT INTO knowledgeos_auth.invitations
                    (invite_id, token_sha256, suggested_user_id, display_name, doc_role,
                     scope_root, auto_create_user_folder, storage_quota_bytes, created_by, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, NOW() + ($10::bigint * INTERVAL '1 hour'))
                 RETURNING {INVITE_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &sql,
                    &[
                        &invite_id,
                        &digest_slice,
                        &request.suggested_user_id,
                        &display_name,
                        &doc_role_str,
                        &scope_root,
                        &request.auto_create_user_folder,
                        &request.storage_quota_bytes,
                        &actor_user_id,
                        &expires_hours,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                request.suggested_user_id.as_deref(),
                "invite_created",
                &json!({
                    "invite_id": invite_id,
                    "doc_role": doc_role_str,
                    "scope_root": scope_root,
                    "auto_create_user_folder": request.auto_create_user_folder,
                }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_invite(&row)
        })?;

        Ok(CreatedInvite { record, raw_token })
    }

    fn list_invites(&self) -> Result<Vec<InviteRecord>, HostedAuthError> {
        let sql = format!(
            "SELECT {INVITE_SELECT_COLS} FROM knowledgeos_auth.invitations ORDER BY created_at DESC LIMIT 200"
        );
        self.with_client(|client| {
            let rows = client.query(&sql, &[]).map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_invite).collect()
        })
    }

    fn revoke_invite(&self, actor_user_id: &str, invite_id: &str) -> Result<(), HostedAuthError> {
        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let changed = tx
                .execute(
                    "UPDATE knowledgeos_auth.invitations
                     SET revoked_at = NOW()
                     WHERE invite_id = $1 AND revoked_at IS NULL AND consumed_at IS NULL",
                    &[&invite_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            if changed == 0 {
                return Err(HostedAuthError::InviteNotFound);
            }
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                None,
                "invite_revoked",
                &json!({ "invite_id": invite_id }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })
    }

    fn list_users(&self) -> Result<Vec<HostedUserRecord>, HostedAuthError> {
        let sql = format!("SELECT {USER_SELECT_COLS} FROM knowledgeos_auth.users ORDER BY id ASC");
        self.with_client(|client| {
            let rows = client.query(&sql, &[]).map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_user).collect()
        })
    }

    #[allow(clippy::too_many_lines)]
    fn update_user(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        patch: &UpdateUserRequest,
    ) -> Result<UpdateUserOutcome, HostedAuthError> {
        let validated_display = patch
            .display_name
            .as_deref()
            .map(hosted::validate_display_name)
            .transpose()?;
        let validated_scope = patch
            .scope_root
            .as_deref()
            .map(hosted::validate_scope_root)
            .transpose()?;
        if let QuotaPatch::Bytes(quota) = patch.storage_quota
            && quota <= 0
        {
            return Err(HostedAuthError::InvalidInput(
                "storage_quota_bytes must be positive",
            ));
        }

        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let select_sql = format!(
                "SELECT {USER_SELECT_COLS} FROM knowledgeos_auth.users WHERE id = $1 FOR UPDATE"
            );
            let existing_row = tx
                .query_opt(&select_sql, &[&target_user_id])
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::UserNotFound)?;
            let existing = row_to_user(&existing_row)?;

            let next_status = patch.status.unwrap_or(existing.status);
            let next_platform = patch.platform_role.unwrap_or(existing.platform_role);
            let next_doc_role = patch.doc_role.unwrap_or(existing.doc_role);
            let next_scope = validated_scope
                .clone()
                .unwrap_or_else(|| existing.scope_root.clone());
            let next_display = validated_display
                .clone()
                .unwrap_or_else(|| existing.display_name.clone());
            let next_quota = match patch.storage_quota {
                QuotaPatch::Unchanged => existing.storage_quota_bytes,
                QuotaPatch::Unlimited => None,
                QuotaPatch::Bytes(bytes) => Some(bytes),
            };

            let was_active_admin = existing.status == AccountStatus::Active
                && existing.platform_role == PlatformRole::OpsAdmin;
            let stays_active_admin =
                next_status == AccountStatus::Active && next_platform == PlatformRole::OpsAdmin;
            if was_active_admin && !stays_active_admin {
                let remaining: i64 = tx
                    .query_one(
                        "SELECT COUNT(*) FROM knowledgeos_auth.users
                         WHERE id <> $1 AND status = 'active' AND platform_role = 'ops_admin'",
                        &[&target_user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?
                    .try_get(0)
                    .map_err(|_| HostedAuthError::Unavailable)?;
                if remaining == 0 {
                    return Err(HostedAuthError::LastAdminProtected);
                }
            }

            let became_disabled = existing.status != AccountStatus::Disabled
                && next_status == AccountStatus::Disabled;
            let became_approved = existing.status == AccountStatus::PendingApproval
                && next_status == AccountStatus::Active;
            let became_enabled =
                existing.status == AccountStatus::Disabled && next_status == AccountStatus::Active;
            let role_or_scope_changed = existing.doc_role != next_doc_role
                || existing.scope_root != next_scope
                || existing.platform_role != next_platform;

            let status_str = next_status.as_str();
            let platform_str = next_platform.as_str();
            let doc_role_str = next_doc_role.as_str();
            let update_sql = format!(
                "UPDATE knowledgeos_auth.users
                 SET display_name = $2,
                     platform_role = $3,
                     status = $4,
                     doc_role = $5,
                     scope_root = $6,
                     storage_quota_bytes = $7,
                     updated_at = NOW(),
                     disabled_at = CASE
                         WHEN $4 = 'disabled' THEN COALESCE(disabled_at, NOW())
                         ELSE NULL
                     END
                 WHERE id = $1
                 RETURNING {USER_SELECT_COLS}"
            );
            let updated_row = tx
                .query_one(
                    &update_sql,
                    &[
                        &target_user_id,
                        &next_display,
                        &platform_str,
                        &status_str,
                        &doc_role_str,
                        &next_scope,
                        &next_quota,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;
            let updated = row_to_user(&updated_row)?;

            let mut revoked_sessions = 0_u64;
            let mut revoked_api_tokens = 0_u64;
            if became_disabled {
                revoked_sessions = tx
                    .execute(
                        "UPDATE knowledgeos_auth.web_sessions
                         SET revoked_at = NOW()
                         WHERE user_id = $1 AND revoked_at IS NULL",
                        &[&target_user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?;
                revoked_api_tokens = tx
                    .execute(
                        "UPDATE knowledgeos_auth.api_tokens
                         SET revoked_at = NOW()
                         WHERE user_id = $1 AND revoked_at IS NULL",
                        &[&target_user_id],
                    )
                    .map_err(|err| map_pg_err(&err))?;
                insert_audit_tx(
                    &mut tx,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "user_disabled",
                    &json!({
                        "revoked_sessions": revoked_sessions,
                        "revoked_api_tokens": revoked_api_tokens,
                    }),
                )?;
            } else if became_approved {
                insert_audit_tx(
                    &mut tx,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "user_approved",
                    &json!({
                        "doc_role": doc_role_str,
                        "scope_root": next_scope,
                    }),
                )?;
            } else if became_enabled {
                insert_audit_tx(
                    &mut tx,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "user_enabled",
                    &json!({
                        "doc_role": doc_role_str,
                        "scope_root": next_scope,
                    }),
                )?;
            }

            if role_or_scope_changed && !became_approved {
                insert_audit_tx(
                    &mut tx,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "role_updated",
                    &json!({
                        "platform_role": platform_str,
                        "doc_role": doc_role_str,
                        "scope_root": next_scope,
                    }),
                )?;
            }

            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(UpdateUserOutcome {
                user: updated,
                became_disabled,
                revoked_sessions,
                revoked_api_tokens,
            })
        })
    }

    #[allow(clippy::too_many_lines)]
    fn create_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        request: &CreateApiTokenRequest,
    ) -> Result<CreatedApiToken, HostedAuthError> {
        let label = hosted::validate_token_label(&request.label)?;
        let scope_root = hosted::validate_scope_root(&request.scope_root)?;
        let token_root = if scope_root.is_empty() {
            None
        } else {
            Some(
                CanonicalPath::parse(&scope_root)
                    .map_err(|_| HostedAuthError::InvalidInput("invalid scope_root"))?,
            )
        };
        let expires_days = match request.expires_in_days {
            Some(0) => {
                return Err(HostedAuthError::InvalidInput(
                    "expires_in_days must be positive",
                ));
            }
            Some(days) => Some(i64::try_from(days.min(3650)).unwrap_or(90)),
            None => None,
        };
        let raw_token = hosted::generate_api_token_secret()?;
        let digest = hosted::api_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let digest_slice: &[u8] = &digest;
        let token_id = Uuid::now_v7().to_string();
        let doc_role_str = request.doc_role.as_str();

        let record = self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let user_row = tx
                .query_opt(
                    "SELECT status, doc_role, scope_root, platform_role
                     FROM knowledgeos_auth.users WHERE id = $1",
                    &[&target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?
                .ok_or(HostedAuthError::UserNotFound)?;
            let raw_status: String = user_row
                .try_get(0)
                .map_err(|_| HostedAuthError::Unavailable)?;
            if parse_status(&raw_status)? != AccountStatus::Active {
                return Err(HostedAuthError::InvalidInput("target account is not active"));
            }
            let raw_user_role: String = user_row
                .try_get(1)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let user_scope: String = user_row
                .try_get(2)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let raw_platform: String = user_row
                .try_get(3)
                .map_err(|_| HostedAuthError::Unavailable)?;
            let user_access = access_from_fields(
                target_user_id.to_owned(),
                parse_role(&raw_user_role)?,
                &user_scope,
                parse_platform_role(&raw_platform)?,
            )?;
            if request.doc_role == Role::Editor && !user_access.can_edit() {
                return Err(HostedAuthError::TokenExceedsUserScope);
            }
            let user_root_matches = match (&user_access.root, &token_root) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(parent), Some(child)) => child.as_str() == parent.as_str()
                    || child
                        .as_str()
                        .strip_prefix(parent.as_str())
                        .is_some_and(|tail| tail.starts_with('/')),
            };
            if !user_root_matches {
                return Err(HostedAuthError::TokenExceedsUserScope);
            }

            let sql = format!(
                "INSERT INTO knowledgeos_auth.api_tokens
                    (token_id, user_id, label, token_sha256, doc_role, scope_root, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6,
                    CASE WHEN $7::bigint IS NULL THEN NULL ELSE NOW() + ($7::bigint * INTERVAL '1 day') END)
                 RETURNING {API_TOKEN_SELECT_COLS}"
            );
            let row = tx
                .query_one(
                    &sql,
                    &[
                        &token_id,
                        &target_user_id,
                        &label,
                        &digest_slice,
                        &doc_role_str,
                        &scope_root,
                        &expires_days,
                    ],
                )
                .map_err(|err| map_pg_err(&err))?;

            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                Some(target_user_id),
                "api_token_created",
                &json!({
                    "token_id": token_id,
                    "label": label,
                    "doc_role": doc_role_str,
                    "scope_root": scope_root,
                }),
            )?;

            tx.commit().map_err(|err| map_pg_err(&err))?;
            row_to_api_token(&row)
        })?;

        Ok(CreatedApiToken { record, raw_token })
    }

    fn list_api_tokens(
        &self,
        target_user_id: &str,
    ) -> Result<Vec<ApiTokenRecord>, HostedAuthError> {
        let sql = format!(
            "SELECT {API_TOKEN_SELECT_COLS}
             FROM knowledgeos_auth.api_tokens
             WHERE user_id = $1
             ORDER BY created_at DESC"
        );
        self.with_client(|client| {
            let rows = client
                .query(&sql, &[&target_user_id])
                .map_err(|err| map_pg_err(&err))?;
            rows.iter().map(row_to_api_token).collect()
        })
    }

    fn revoke_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        token_id: &str,
    ) -> Result<(), HostedAuthError> {
        self.with_client(|client| {
            let mut tx = client.transaction().map_err(|err| map_pg_err(&err))?;
            let changed = tx
                .execute(
                    "UPDATE knowledgeos_auth.api_tokens
                     SET revoked_at = NOW()
                     WHERE token_id = $1 AND user_id = $2 AND revoked_at IS NULL",
                    &[&token_id, &target_user_id],
                )
                .map_err(|err| map_pg_err(&err))?;
            if changed == 0 {
                return Err(HostedAuthError::TokenNotFound);
            }
            insert_audit_tx(
                &mut tx,
                Some(actor_user_id),
                Some(target_user_id),
                "api_token_revoked",
                &json!({ "token_id": token_id }),
            )?;
            tx.commit().map_err(|err| map_pg_err(&err))?;
            Ok(())
        })
    }

    fn list_audit_events(
        &self,
        limit: usize,
        before_seq: Option<i64>,
    ) -> Result<Vec<AuditEventRecord>, HostedAuthError> {
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        self.with_client(|client| {
            let rows = match before_seq {
                Some(cursor) => client.query(
                    "SELECT seq, actor_user_id, target_user_id, action, details_json::text,
                            to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.audit_events
                     WHERE seq < $1
                     ORDER BY seq DESC
                     LIMIT $2",
                    &[&cursor, &limit_i64],
                ),
                None => client.query(
                    "SELECT seq, actor_user_id, target_user_id, action, details_json::text,
                            to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
                     FROM knowledgeos_auth.audit_events
                     ORDER BY seq DESC
                     LIMIT $1",
                    &[&limit_i64],
                ),
            }
            .map_err(|err| map_pg_err(&err))?;

            rows.into_iter()
                .map(|row| {
                    let raw_json: String =
                        row.try_get(4).map_err(|_| HostedAuthError::Unavailable)?;
                    let details = serde_json::from_str(&raw_json).unwrap_or_else(|_| json!({}));
                    Ok(AuditEventRecord {
                        seq: row.try_get(0).map_err(|_| HostedAuthError::Unavailable)?,
                        actor_user_id: row.try_get(1).map_err(|_| HostedAuthError::Unavailable)?,
                        target_user_id: row.try_get(2).map_err(|_| HostedAuthError::Unavailable)?,
                        action: row.try_get(3).map_err(|_| HostedAuthError::Unavailable)?,
                        details,
                        occurred_at: row.try_get(5).map_err(|_| HostedAuthError::Unavailable)?,
                    })
                })
                .collect()
        })
    }
}

/// Creates or replaces a hosted password account in `knowledgeos_auth.users`, storing only the PHC hash,
/// and records an immutable audit event.
///
/// # Errors
/// Returns a redacted error for invalid input, database configuration, or persistence failures.
pub fn set_web_account(
    id: &str,
    role: &str,
    root: &str,
    password: &str,
    is_admin: bool,
) -> Result<(), AppError> {
    let parsed_role = account_role(role)?;
    validate_account(id, parsed_role, root).map_err(|_| AppError::InvalidWebAccounts)?;
    let hash = passwords::hash_password(password).ok_or(AppError::WebPassword)?;
    let url = env::var(ACCOUNTS_POSTGRES_URL_ENV).map_err(|_| AppError::WebAccountStore)?;
    let platform_role = if is_admin { "ops_admin" } else { "user" };
    let kdf_version = passwords::CURRENT_KDF_VERSION;
    let action = if is_admin {
        "bootstrap_admin"
    } else {
        "account_provisioned"
    };
    let details = serde_json::to_string(&json!({
        "platform_role": platform_role,
        "doc_role": role,
        "scope_root": root,
    }))
    .map_err(|_| AppError::WebAccountStore)?;

    let mut client = connect(&url)?;
    let mut tx = client
        .transaction()
        .map_err(|_| AppError::WebAccountStore)?;
    tx.execute(
        "INSERT INTO knowledgeos_auth.users
            (id, display_name, platform_role, status, doc_role, scope_root, password_hash, kdf_version, disabled_at)
         VALUES ($1, $1, $2, 'active', $3, $4, $5, $6, NULL)
         ON CONFLICT (id) DO UPDATE SET
            platform_role = EXCLUDED.platform_role,
            status = 'active',
            doc_role = EXCLUDED.doc_role,
            scope_root = EXCLUDED.scope_root,
            password_hash = EXCLUDED.password_hash,
            kdf_version = EXCLUDED.kdf_version,
            disabled_at = NULL,
            updated_at = NOW()",
        &[&id, &platform_role, &role, &root, &hash, &kdf_version],
    )
    .map_err(|_| AppError::WebAccountStore)?;

    tx.execute(
        "INSERT INTO knowledgeos_auth.audit_events (actor_user_id, target_user_id, action, details_json)
         VALUES ($1, $1, $2, $3::text::jsonb)",
        &[&id, &action, &details],
    )
    .map_err(|_| AppError::WebAccountStore)?;

    tx.commit().map_err(|_| AppError::WebAccountStore)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Backward-compatible static/legacy wrapper retained for local/rehearsal modes
// ---------------------------------------------------------------------------

fn fetch_password_accounts(url: &str) -> Result<Vec<PasswordAccount>, AppError> {
    let mut client = connect(url)?;
    let rows = client
        .query(
            "SELECT id, doc_role, scope_root, password_hash
             FROM knowledgeos_auth.users
             WHERE status = 'active'",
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
    let url = match env::var(ACCOUNTS_POSTGRES_URL_ENV) {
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

/// 독립/리허설 모드에서 정적 JSON 계정 스냅샷을 제공하는 계정 저장소 래퍼입니다.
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
            env::var(ACCOUNTS_POSTGRES_URL_ENV)
                .ok()
                .filter(|v| !v.is_empty())
                .map(|url| {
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
