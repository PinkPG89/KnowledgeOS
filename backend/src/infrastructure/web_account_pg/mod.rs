mod admin;
mod auth;
mod mapping;

use std::{
    env, fmt,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

use postgres::Client;
use serde_json::json;
use zeroize::Zeroizing;

use crate::{
    application::web_access::{
        ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest, CreateInviteRequest,
        CreatedApiToken, CreatedInvite, HostedAuthError, HostedAuthOutcome, HostedAuthStore,
        HostedUserRecord, InvitePreview, InviteRecord, RegisterPendingRequest,
        RegisterWithInviteRequest, Role, UpdateUserOutcome, UpdateUserRequest, WebAccess,
        passwords, validate_account,
    },
    error::AppError,
};

use super::pg_tls::connect_accounts_postgres;

pub const ACCOUNTS_POSTGRES_URL_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL";
const MAX_IDLE_PG_CONNECTIONS: usize = 8;
const DEFAULT_MAX_ACTIVE_PG_CONNECTIONS: usize = 16;
const MIN_ACTIVE_PG_CONNECTIONS: usize = 1;
const MAX_ACTIVE_PG_CONNECTIONS_CAP: usize = 64;
const MAX_ACTIVE_PG_CONNECTIONS_ENV: &str = "KNOWLEDGEOS_ACCOUNTS_PG_MAX_CONNECTIONS";
const PG_POOL_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

fn connect(url: &str) -> Result<Client, AppError> {
    connect_accounts_postgres(url).map_err(|err| {
        tracing::error!(%err, "failed to connect to hosted accounts PostgreSQL");
        AppError::WebAccountStore
    })
}

fn account_role(role: &str) -> Result<Role, AppError> {
    match role {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(AppError::WebAccountStore),
    }
}

#[derive(Debug)]
struct PoolState<C> {
    idle: Vec<C>,
    active: usize,
}

/// 총 활성 커넥션 수(`max_active`)와 획득 대기 시간(`acquire_timeout`)을 강제하는
/// 동기 Bounded 커넥션 풀입니다.
struct BoundedConnectionPool<C> {
    state: Mutex<PoolState<C>>,
    available: Condvar,
    max_active: usize,
    max_idle: usize,
    acquire_timeout: Duration,
}

struct PooledSlot<'a, C> {
    pool: &'a BoundedConnectionPool<C>,
    client: Option<C>,
}

impl<C> BoundedConnectionPool<C> {
    fn new(initial: Vec<C>, max_active: usize, max_idle: usize, acquire_timeout: Duration) -> Self {
        let max_active = max_active.max(1);
        let max_idle = max_idle.min(max_active);
        let idle: Vec<C> = initial.into_iter().take(max_idle).collect();
        Self {
            state: Mutex::new(PoolState { idle, active: 0 }),
            available: Condvar::new(),
            max_active,
            max_idle,
            acquire_timeout,
        }
    }

    fn acquire_slot<F, E>(
        &self,
        is_usable: impl Fn(&C) -> bool,
        connect_fn: F,
    ) -> Result<PooledSlot<'_, C>, E>
    where
        F: FnOnce() -> Result<C, E>,
        E: From<HostedAuthError>,
    {
        let deadline = Instant::now() + self.acquire_timeout;
        let cached = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| E::from(HostedAuthError::Unavailable))?;
            while guard.active >= self.max_active {
                let now = Instant::now();
                if now >= deadline {
                    return Err(E::from(HostedAuthError::Unavailable));
                }
                let (next_guard, wait_res) = self
                    .available
                    .wait_timeout(guard, deadline.saturating_duration_since(now))
                    .map_err(|_| E::from(HostedAuthError::Unavailable))?;
                guard = next_guard;
                if wait_res.timed_out() && guard.active >= self.max_active {
                    return Err(E::from(HostedAuthError::Unavailable));
                }
            }
            guard.active += 1;
            guard.idle.pop()
        };

        let mut slot = PooledSlot {
            pool: self,
            client: None,
        };
        if let Some(client) = cached
            && is_usable(&client)
        {
            slot.client = Some(client);
            return Ok(slot);
        }
        let fresh = connect_fn()?;
        slot.client = Some(fresh);
        Ok(slot)
    }

    fn release_slot(&self, client: Option<C>) {
        if let Ok(mut guard) = self.state.lock() {
            guard.active = guard.active.saturating_sub(1);
            if let Some(c) = client
                && guard.idle.len() < self.max_idle
            {
                guard.idle.push(c);
            }
            self.available.notify_one();
        }
    }
}

impl<C> PooledSlot<'_, C> {
    fn get_mut(&mut self) -> Option<&mut C> {
        self.client.as_mut()
    }

    fn replace(&mut self, next: C) {
        self.client = Some(next);
    }

    fn discard(&mut self) {
        self.client = None;
    }
}

impl<C> Drop for PooledSlot<'_, C> {
    fn drop(&mut self) {
        self.pool.release_slot(self.client.take());
    }
}

fn configured_max_active_pg_connections() -> usize {
    env::var(MAX_ACTIVE_PG_CONNECTIONS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_ACTIVE_PG_CONNECTIONS)
        .clamp(MIN_ACTIVE_PG_CONNECTIONS, MAX_ACTIVE_PG_CONNECTIONS_CAP)
}

/// 단일 `knowledgeos` `PostgreSQL` DB의 `knowledgeos_auth` 스키마를 온디맨드 단건 조회·트랜잭션으로
/// 관리하는 호스팅 인증/계정/초대/영속 세션/Scoped MCP 토큰/감사 저장소입니다.
pub struct PgAuthStore {
    url: Zeroizing<String>,
    pool: BoundedConnectionPool<Client>,
    pub(super) dummy_password_hash: String,
}

impl fmt::Debug for PgAuthStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgAuthStore")
            .field("max_active_connections", &self.pool.max_active)
            .finish_non_exhaustive()
    }
}

impl PgAuthStore {
    /// `PostgreSQL` 호스팅 인증 저장소를 열고 `knowledgeos_auth` 스키마 테이블 접근을 검증합니다.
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
        let max_active = configured_max_active_pg_connections();
        Ok(Self {
            url: Zeroizing::new(url),
            pool: BoundedConnectionPool::new(
                vec![client],
                max_active,
                MAX_IDLE_PG_CONNECTIONS,
                PG_POOL_ACQUIRE_TIMEOUT,
            ),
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

    pub(super) fn with_client<T, F>(&self, op: F) -> Result<T, HostedAuthError>
    where
        F: Fn(&mut Client) -> Result<T, HostedAuthError>,
    {
        let mut slot = self.pool.acquire_slot(
            |client| !client.is_closed(),
            || {
                connect_accounts_postgres(&self.url).map_err(|err| {
                    tracing::error!(%err, "failed to open PostgreSQL connection for PgAuthStore");
                    HostedAuthError::Unavailable
                })
            },
        )?;
        let Some(client) = slot.get_mut() else {
            return Err(HostedAuthError::Unavailable);
        };
        let result = op(client);
        match result {
            Ok(value) => {
                if slot.get_mut().is_some_and(|c| c.is_closed()) {
                    slot.discard();
                }
                Ok(value)
            }
            Err(HostedAuthError::Unavailable) if slot.get_mut().is_some_and(|c| c.is_closed()) => {
                // 끊어진 유휴 커넥션이었으면 동일 Bounded 슬롯 안에서 1회 새 연결로 재시도합니다.
                slot.discard();
                let mut fresh = connect_accounts_postgres(&self.url)
                    .map_err(|_| HostedAuthError::Unavailable)?;
                let retried = op(&mut fresh);
                if !fresh.is_closed() {
                    slot.replace(fresh);
                }
                retried
            }
            Err(err) => {
                if slot.get_mut().is_some_and(|c| c.is_closed()) {
                    slot.discard();
                }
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
        self.authenticate_password_impl(user_id, password)
    }

    fn issue_session(
        &self,
        user_id: &str,
        previous_token: Option<&str>,
        ttl: Duration,
    ) -> Result<Zeroizing<String>, HostedAuthError> {
        self.issue_session_impl(user_id, previous_token, ttl)
    }

    fn resolve_session(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, HostedAuthError> {
        self.resolve_session_impl(token, expected_account)
    }

    fn revoke_session(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), HostedAuthError> {
        self.revoke_session_impl(token, expected_account)
    }

    fn resolve_active_access(&self, user_id: &str) -> Result<Option<WebAccess>, HostedAuthError> {
        self.resolve_active_access_impl(user_id)
    }

    fn authenticate_api_token(
        &self,
        expected_account: Option<&str>,
        raw_token: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError> {
        self.authenticate_api_token_impl(expected_account, raw_token)
    }

    fn peek_invite(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError> {
        self.peek_invite_impl(raw_token)
    }

    fn register_with_invite(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError> {
        self.register_with_invite_impl(request)
    }

    fn register_pending_approval(
        &self,
        request: &RegisterPendingRequest,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        self.register_pending_approval_impl(request)
    }

    fn create_invite(
        &self,
        actor_user_id: &str,
        request: &CreateInviteRequest,
    ) -> Result<CreatedInvite, HostedAuthError> {
        self.create_invite_impl(actor_user_id, request)
    }

    fn list_invites(&self) -> Result<Vec<InviteRecord>, HostedAuthError> {
        self.list_invites_impl()
    }

    fn revoke_invite(&self, actor_user_id: &str, invite_id: &str) -> Result<(), HostedAuthError> {
        self.revoke_invite_impl(actor_user_id, invite_id)
    }

    fn list_users(&self) -> Result<Vec<HostedUserRecord>, HostedAuthError> {
        self.list_users_impl()
    }

    fn update_user(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        patch: &UpdateUserRequest,
    ) -> Result<UpdateUserOutcome, HostedAuthError> {
        self.update_user_impl(actor_user_id, target_user_id, patch)
    }

    fn create_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        request: &CreateApiTokenRequest,
    ) -> Result<CreatedApiToken, HostedAuthError> {
        self.create_api_token_impl(actor_user_id, target_user_id, request)
    }

    fn list_api_tokens(
        &self,
        target_user_id: &str,
    ) -> Result<Vec<ApiTokenRecord>, HostedAuthError> {
        self.list_api_tokens_impl(target_user_id)
    }

    fn revoke_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        token_id: &str,
    ) -> Result<(), HostedAuthError> {
        self.revoke_api_token_impl(actor_user_id, target_user_id, token_id)
    }

    fn list_audit_events(
        &self,
        limit: usize,
        before_seq: Option<i64>,
    ) -> Result<Vec<AuditEventRecord>, HostedAuthError> {
        self.list_audit_events_impl(limit, before_seq)
    }

    fn health_check(&self) -> Result<(), HostedAuthError> {
        self.with_client(|client| {
            client
                .simple_query("SELECT 1")
                .map(|_| ())
                .map_err(|_| HostedAuthError::Unavailable)
        })
    }
}

/// `knowledgeos_auth.users`에 호스팅 비밀번호 계정을 생성·갱신하고(PHC 해시만 저장) 감사 이벤트를 기록합니다.
///
/// # Errors
/// 입력 검증, DB 설정, 또는 트랜잭션 실패 시 내부 세부 정보를 가린 [`AppError`]를 반환합니다.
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

#[cfg(test)]
mod pool_tests {
    use std::{sync::Arc, thread, time::Duration};

    use super::BoundedConnectionPool;
    use crate::application::web_access::HostedAuthError;

    #[test]
    fn bounded_pool_enforces_max_active_limit_and_releases_on_drop() {
        let pool = Arc::new(BoundedConnectionPool::new(
            vec![1_u32],
            2,
            2,
            Duration::from_millis(80),
        ));

        let slot1 = pool
            .acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(10))
            .expect("slot 1");
        let slot2 = pool
            .acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(20))
            .expect("slot 2");

        let third = pool.acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(30));
        assert!(matches!(third, Err(HostedAuthError::Unavailable)));

        let pool_bg = Arc::clone(&pool);
        let waiter = thread::spawn(move || {
            pool_bg
                .acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(40))
                .map(|mut s| s.get_mut().copied())
        });
        thread::sleep(Duration::from_millis(20));
        drop(slot1);
        let acquired = waiter.join().expect("join").expect("slot acquired");
        assert!(acquired.is_some());
        drop(slot2);

        let failed = pool.acquire_slot(
            |_| false,
            || Err::<u32, HostedAuthError>(HostedAuthError::Unavailable),
        );
        assert!(matches!(failed, Err(HostedAuthError::Unavailable)));
        let _reacquired1 = pool
            .acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(50))
            .expect("slot after error 1");
        let _reacquired2 = pool
            .acquire_slot(|_| true, || Ok::<u32, HostedAuthError>(60))
            .expect("slot after error 2");
    }
}
