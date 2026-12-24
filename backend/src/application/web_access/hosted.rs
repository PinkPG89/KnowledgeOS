use std::{collections::HashMap, fmt, sync::Mutex, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::domain::path::CanonicalPath;

use super::{
    AccountStatus, PlatformRole, Role, TokenDigest, WebAccess, passwords,
    permissions::scope_contains, validate_account,
};

const INVITE_TOKEN_DOMAIN: &[u8] = b"knowledgeos:invite:v1:";
const HOSTED_SESSION_DOMAIN: &[u8] = b"knowledgeos:web-session:v1:";
const API_TOKEN_DOMAIN: &[u8] = b"knowledgeos:api-token:v1:";
pub(crate) const API_TOKEN_PREFIX: &str = "kos_pat_";

pub const DEFAULT_INVITE_TTL_HOURS: u64 = 48;
pub const MAX_INVITE_TTL_HOURS: u64 = 24 * 30;
pub const MAX_DISPLAY_NAME_LEN: usize = 128;
pub const MAX_TOKEN_LABEL_LEN: usize = 128;

#[must_use]
pub fn is_valid_hex64(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[must_use]
pub fn invite_token_digest(token: &str) -> Option<TokenDigest> {
    if !is_valid_hex64(token) {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(INVITE_TOKEN_DOMAIN);
    hasher.update(token.as_bytes());
    Some(hasher.finalize().into())
}

#[must_use]
pub fn hosted_session_digest(token: &str) -> Option<TokenDigest> {
    if !is_valid_hex64(token) {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(HOSTED_SESSION_DOMAIN);
    hasher.update(token.as_bytes());
    Some(hasher.finalize().into())
}

#[must_use]
pub fn api_token_digest(raw_token: &str) -> Option<TokenDigest> {
    let hex_part = raw_token.strip_prefix(API_TOKEN_PREFIX)?;
    if !is_valid_hex64(hex_part) {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(API_TOKEN_DOMAIN);
    hasher.update(raw_token.as_bytes());
    Some(hasher.finalize().into())
}

pub(crate) fn generate_hex_secret() -> Result<Zeroizing<String>, HostedAuthError> {
    let mut random = Zeroizing::new([0_u8; 32]);
    getrandom::getrandom(random.as_mut()).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(Zeroizing::new(hex::encode(random.as_ref())))
}

pub(crate) fn generate_api_token_secret() -> Result<Zeroizing<String>, HostedAuthError> {
    let hex = generate_hex_secret()?;
    Ok(Zeroizing::new(format!(
        "{API_TOKEN_PREFIX}{}",
        hex.as_str()
    )))
}

pub(crate) fn validate_display_name(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_DISPLAY_NAME_LEN || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err(HostedAuthError::InvalidInput("invalid display_name"));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_token_label(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_TOKEN_LABEL_LEN
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return Err(HostedAuthError::InvalidInput("invalid token label"));
    }
    Ok(trimmed.to_owned())
}

pub(crate) fn validate_scope_root(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let parsed = CanonicalPath::parse(trimmed)
        .map_err(|_| HostedAuthError::InvalidInput("invalid scope_root"))?;
    Ok(parsed.to_string())
}

pub(crate) fn validate_user_id(id: &str) -> Result<(), HostedAuthError> {
    validate_account(id, Role::Reader, "")
        .map(|_| ())
        .map_err(|_| HostedAuthError::InvalidInput("invalid user id"))
}

pub(crate) fn format_rfc3339(ts: OffsetDateTime) -> String {
    ts.format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

#[derive(Clone, Copy, Debug, Error)]
pub enum HostedAuthError {
    #[error("invalid input: {0}")]
    InvalidInput(&'static str),
    #[error("password policy violation")]
    InvalidPassword,
    #[error("account already exists")]
    AccountAlreadyExists,
    #[error("invite is invalid, expired, revoked, or already consumed")]
    InvalidInvite,
    #[error("user not found")]
    UserNotFound,
    #[error("invite not found")]
    InviteNotFound,
    #[error("api token not found")]
    TokenNotFound,
    #[error("cannot disable or demote the last active ops_admin")]
    LastAdminProtected,
    #[error("token permissions cannot exceed owner account permissions")]
    TokenExceedsUserScope,
    #[error("session is invalid or expired")]
    InvalidSession,
    #[error("hosted auth storage is unavailable")]
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostedAuthOutcome {
    Active(WebAccess),
    PendingApproval,
    Disabled,
    InvalidCredentials,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HostedUserRecord {
    pub id: String,
    pub display_name: String,
    pub platform_role: PlatformRole,
    pub status: AccountStatus,
    pub vault_id: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub storage_quota_bytes: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
    pub disabled_at: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InvitePreview {
    pub invite_id: String,
    pub suggested_user_id: Option<String>,
    pub display_name: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub auto_create_user_folder: bool,
    pub expires_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InviteRecord {
    pub invite_id: String,
    pub suggested_user_id: Option<String>,
    pub display_name: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub auto_create_user_folder: bool,
    pub storage_quota_bytes: Option<i64>,
    pub created_by: String,
    pub expires_at: String,
    pub consumed_by: Option<String>,
    pub consumed_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct CreatedInvite {
    pub record: InviteRecord,
    pub raw_token: Zeroizing<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ApiTokenRecord {
    pub token_id: String,
    pub user_id: String,
    pub label: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug)]
pub struct CreatedApiToken {
    pub record: ApiTokenRecord,
    pub raw_token: Zeroizing<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuditEventRecord {
    pub seq: i64,
    pub actor_user_id: Option<String>,
    pub target_user_id: Option<String>,
    pub action: String,
    pub details: Value,
    pub occurred_at: String,
}

#[derive(Clone, Debug)]
pub struct CreateInviteRequest {
    pub suggested_user_id: Option<String>,
    pub display_name: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub auto_create_user_folder: bool,
    pub storage_quota_bytes: Option<i64>,
    pub expires_in_hours: u64,
}

#[derive(Clone, Debug)]
pub struct RegisterWithInviteRequest {
    pub invite_token: Zeroizing<String>,
    pub user_id: String,
    pub display_name: Option<String>,
    pub password: Zeroizing<String>,
}

#[derive(Clone, Debug)]
pub struct RegisterPendingRequest {
    pub user_id: String,
    pub display_name: String,
    pub password: Zeroizing<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QuotaPatch {
    #[default]
    Unchanged,
    Unlimited,
    Bytes(i64),
}

#[derive(Clone, Debug, Default)]
pub struct UpdateUserRequest {
    pub display_name: Option<String>,
    pub status: Option<AccountStatus>,
    pub doc_role: Option<Role>,
    pub scope_root: Option<String>,
    pub platform_role: Option<PlatformRole>,
    pub storage_quota: QuotaPatch,
}

#[derive(Clone, Debug)]
pub struct UpdateUserOutcome {
    pub user: HostedUserRecord,
    pub became_disabled: bool,
    pub revoked_sessions: u64,
    pub revoked_api_tokens: u64,
}

#[derive(Clone, Debug)]
pub struct CreateApiTokenRequest {
    pub label: String,
    pub doc_role: Role,
    pub scope_root: String,
    pub expires_in_days: Option<u64>,
}

/// Tailscale 폐쇄망 호스팅 모드에서 계정·초대·영속 세션·Scoped MCP 토큰·감사 로그를 관리하는 저장소 인터페이스입니다.
pub trait HostedAuthStore: Send + Sync + fmt::Debug {
    /// 비밀번호를 검증하고 계정 상태(`active`/`pending_approval`/`disabled`)를 판별합니다.
    ///
    /// # Errors
    /// 저장소 접근에 실패하면 [`HostedAuthError::Unavailable`]를 반환합니다.
    fn authenticate_password(
        &self,
        user_id: &str,
        password: &str,
    ) -> Result<HostedAuthOutcome, HostedAuthError>;

    /// 영속 웹 세션을 발급하고 1회 노출 원문 토큰을 반환합니다.
    ///
    /// # Errors
    /// 난수 생성 또는 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn issue_session(
        &self,
        user_id: &str,
        previous_token: Option<&str>,
        ttl: Duration,
    ) -> Result<Zeroizing<String>, HostedAuthError>;

    /// 영속 웹 세션과 사용자의 실시간 활성 상태·권한을 단일 조회로 검증합니다.
    ///
    /// # Errors
    /// 세션이 만료·폐기되었거나 계정이 비활성 상태면 [`HostedAuthError::InvalidSession`]을 반환합니다.
    fn resolve_session(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, HostedAuthError>;

    /// 웹 세션을 즉시 폐기합니다.
    ///
    /// # Errors
    /// 세션 계정이 `expected_account`와 불일치하면 [`HostedAuthError::InvalidSession`]을 반환합니다.
    fn revoke_session(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), HostedAuthError>;

    /// 계정의 실시간 활성 권한을 조회합니다(동기화 기기 검증 등에 사용).
    ///
    /// # Errors
    /// 저장소 장애 시 [`HostedAuthError::Unavailable`]를 반환합니다.
    fn resolve_active_access(&self, user_id: &str) -> Result<Option<WebAccess>, HostedAuthError>;

    /// 호스팅 Scoped API/MCP 토큰을 검증하고 `intersection(user_access, token_access)`를 반환합니다.
    ///
    /// # Errors
    /// 저장소 장애 시 [`HostedAuthError::Unavailable`]를 반환합니다.
    fn authenticate_api_token(
        &self,
        expected_account: Option<&str>,
        raw_token: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError>;

    /// 초대 토큰의 비밀이 아닌 메타데이터(예정 역할·범위·만료 시각)만 미리 조회합니다.
    ///
    /// # Errors
    /// 초대 토큰이 없거나 만료/사용/폐기되었으면 [`HostedAuthError::InvalidInvite`]를 반환합니다.
    fn peek_invite(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError>;

    /// 유효한 1회용 초대 토큰을 소비하여 활성 계정을 원자적으로 생성합니다.
    ///
    /// # Errors
    /// 입력 검증 실패, 초대 무효, 중복 계정 ID 시 [`HostedAuthError`]를 반환합니다.
    fn register_with_invite(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError>;

    /// 초대 없는 가입 신청(`pending_approval`, 승인 전 Zero-Access)을 등록합니다.
    ///
    /// # Errors
    /// 입력 검증 실패 또는 중복 계정 ID 시 [`HostedAuthError`]를 반환합니다.
    fn register_pending_approval(
        &self,
        request: &RegisterPendingRequest,
    ) -> Result<HostedUserRecord, HostedAuthError>;

    /// 관리자용 1회용 초대 링크를 발급합니다.
    ///
    /// # Errors
    /// 입력 검증 실패 또는 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn create_invite(
        &self,
        actor_user_id: &str,
        request: &CreateInviteRequest,
    ) -> Result<CreatedInvite, HostedAuthError>;

    /// 발급된 초대 목록을 반환합니다.
    ///
    /// # Errors
    /// 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn list_invites(&self) -> Result<Vec<InviteRecord>, HostedAuthError>;

    /// 미사용 초대를 폐기합니다.
    ///
    /// # Errors
    /// 대상 초대가 없거나 이미 사용/폐기되었으면 [`HostedAuthError::InviteNotFound`]를 반환합니다.
    fn revoke_invite(&self, actor_user_id: &str, invite_id: &str) -> Result<(), HostedAuthError>;

    /// 전체 호스팅 사용자 목록을 반환합니다.
    ///
    /// # Errors
    /// 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn list_users(&self) -> Result<Vec<HostedUserRecord>, HostedAuthError>;

    /// 사용자 상태(승인/비활성화/재활성화), 역할, 폴더 범위를 갱신하고
    /// 비활성화 시 모든 웹 세션과 API 토큰을 동일 트랜잭션에서 즉시 폐기합니다.
    ///
    /// # Errors
    /// 마지막 관리자 보호, 사용자 미존재, 입력 오류 시 [`HostedAuthError`]를 반환합니다.
    fn update_user(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        patch: &UpdateUserRequest,
    ) -> Result<UpdateUserOutcome, HostedAuthError>;

    /// 특정 사용자의 Scoped MCP/API 토큰을 발급합니다(소유자 권한 범위 이내로 제한).
    ///
    /// # Errors
    /// 소유자 권한 초과, 비활성 계정, 입력 오류 시 [`HostedAuthError`]를 반환합니다.
    fn create_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        request: &CreateApiTokenRequest,
    ) -> Result<CreatedApiToken, HostedAuthError>;

    /// 특정 사용자의 Scoped MCP/API 토큰 목록을 반환합니다.
    ///
    /// # Errors
    /// 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn list_api_tokens(&self, target_user_id: &str)
    -> Result<Vec<ApiTokenRecord>, HostedAuthError>;

    /// 특정 사용자의 Scoped MCP/API 토큰을 폐기합니다.
    ///
    /// # Errors
    /// 대상 토큰이 없거나 이미 폐기되었으면 [`HostedAuthError::TokenNotFound`]를 반환합니다.
    fn revoke_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        token_id: &str,
    ) -> Result<(), HostedAuthError>;

    /// 불변 계정·권한 감사 이벤트를 최신순으로 조회합니다.
    ///
    /// # Errors
    /// 저장소 오류 시 [`HostedAuthError`]를 반환합니다.
    fn list_audit_events(
        &self,
        limit: usize,
        before_seq: Option<i64>,
    ) -> Result<Vec<AuditEventRecord>, HostedAuthError>;
}

// ---------------------------------------------------------------------------
// In-memory reference implementation for hermetic contract tests
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct MemUser {
    record: HostedUserRecord,
    password_hash: String,
}

#[derive(Clone)]
struct MemInvite {
    invite_id: String,
    token_sha256: TokenDigest,
    suggested_user_id: Option<String>,
    display_name: String,
    doc_role: Role,
    scope_root: String,
    auto_create_user_folder: bool,
    storage_quota_bytes: Option<i64>,
    created_by: String,
    expires_at: OffsetDateTime,
    consumed_by: Option<String>,
    consumed_at: Option<OffsetDateTime>,
    revoked_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
}

#[derive(Clone)]
struct MemSession {
    user_id: String,
    expires_at: OffsetDateTime,
    revoked_at: Option<OffsetDateTime>,
}

#[derive(Clone)]
struct MemApiToken {
    token_id: String,
    user_id: String,
    label: String,
    token_sha256: TokenDigest,
    doc_role: Role,
    scope_root: String,
    expires_at: Option<OffsetDateTime>,
    last_used_at: Option<OffsetDateTime>,
    revoked_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
}

#[derive(Default)]
struct MemState {
    users: HashMap<String, MemUser>,
    invites: Vec<MemInvite>,
    sessions: HashMap<TokenDigest, MemSession>,
    api_tokens: Vec<MemApiToken>,
    audit_events: Vec<AuditEventRecord>,
    next_seq: i64,
}

/// 외부 `PostgreSQL` 없이 통합 계약 테스트에서 동일한 호스팅 계약을 검증하기 위한 인메모리 구현체입니다.
pub struct InMemoryHostedAuthStore {
    state: Mutex<MemState>,
    dummy_password_hash: String,
}

impl fmt::Debug for InMemoryHostedAuthStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InMemoryHostedAuthStore")
            .finish_non_exhaustive()
    }
}

impl Default for InMemoryHostedAuthStore {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryHostedAuthStore {
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MemState::default()),
            dummy_password_hash: passwords::dummy_hash()
                .unwrap_or_else(|| "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned()),
        }
    }

    /// 부트스트랩 관리자 또는 초기 계정을 직접 시드합니다(`set-web-account [--admin]`에 해당).
    ///
    /// # Errors
    /// 입력이나 비밀번호 정책이 위반되면 [`HostedAuthError`]를 반환합니다.
    pub fn upsert_bootstrap_account(
        &self,
        id: &str,
        role: Role,
        scope_root: &str,
        password: &str,
        is_admin: bool,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        validate_user_id(id)?;
        let scope_root = validate_scope_root(scope_root)?;
        let password_hash =
            passwords::hash_password(password).ok_or(HostedAuthError::InvalidPassword)?;
        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let platform_role = if is_admin {
            PlatformRole::OpsAdmin
        } else {
            PlatformRole::User
        };
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let created_at = guard
            .users
            .get(id)
            .map_or_else(|| now_str.clone(), |u| u.record.created_at.clone());
        let record = HostedUserRecord {
            id: id.to_owned(),
            display_name: id.to_owned(),
            platform_role,
            status: AccountStatus::Active,
            vault_id: "default".to_owned(),
            doc_role: role,
            scope_root: scope_root.clone(),
            storage_quota_bytes: None,
            created_at,
            updated_at: now_str,
            disabled_at: None,
        };
        guard.users.insert(
            id.to_owned(),
            MemUser {
                record: record.clone(),
                password_hash,
            },
        );
        push_mem_audit(
            &mut guard,
            Some(id),
            Some(id),
            if is_admin {
                "bootstrap_admin"
            } else {
                "account_provisioned"
            },
            json!({
                "platform_role": platform_role.as_str(),
                "doc_role": role.as_str(),
                "scope_root": scope_root,
            }),
            now,
        );
        Ok(record)
    }
}

fn mem_user_to_access(user: &HostedUserRecord) -> Result<WebAccess, HostedAuthError> {
    let root = if user.scope_root.is_empty() {
        None
    } else {
        Some(CanonicalPath::parse(&user.scope_root).map_err(|_| HostedAuthError::Unavailable)?)
    };
    Ok(WebAccess::new(user.id.clone(), user.doc_role, root).with_platform_role(user.platform_role))
}

fn mem_invite_to_record(inv: &MemInvite, now: OffsetDateTime) -> InviteRecord {
    let status = if inv.consumed_at.is_some() {
        "consumed"
    } else if inv.revoked_at.is_some() {
        "revoked"
    } else if inv.expires_at <= now {
        "expired"
    } else {
        "active"
    };
    InviteRecord {
        invite_id: inv.invite_id.clone(),
        suggested_user_id: inv.suggested_user_id.clone(),
        display_name: inv.display_name.clone(),
        doc_role: inv.doc_role,
        scope_root: inv.scope_root.clone(),
        auto_create_user_folder: inv.auto_create_user_folder,
        storage_quota_bytes: inv.storage_quota_bytes,
        created_by: inv.created_by.clone(),
        expires_at: format_rfc3339(inv.expires_at),
        consumed_by: inv.consumed_by.clone(),
        consumed_at: inv.consumed_at.map(format_rfc3339),
        revoked_at: inv.revoked_at.map(format_rfc3339),
        created_at: format_rfc3339(inv.created_at),
        status: status.to_owned(),
    }
}

fn push_mem_audit(
    state: &mut MemState,
    actor: Option<&str>,
    target: Option<&str>,
    action: &str,
    details: Value,
    now: OffsetDateTime,
) {
    state.next_seq += 1;
    let seq = state.next_seq;
    state.audit_events.push(AuditEventRecord {
        seq,
        actor_user_id: actor.map(str::to_owned),
        target_user_id: target.map(str::to_owned),
        action: action.to_owned(),
        details,
        occurred_at: format_rfc3339(now),
    });
}

impl HostedAuthStore for InMemoryHostedAuthStore {
    fn authenticate_password(
        &self,
        user_id: &str,
        password: &str,
    ) -> Result<HostedAuthOutcome, HostedAuthError> {
        let user = {
            let guard = self
                .state
                .lock()
                .map_err(|_| HostedAuthError::Unavailable)?;
            guard.users.get(user_id).cloned()
        };
        let hash = user
            .as_ref()
            .map_or(self.dummy_password_hash.as_str(), |u| {
                u.password_hash.as_str()
            });
        let verified = passwords::verify_password(password, hash);
        let Some(user) = user else {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        };
        if !verified {
            return Ok(HostedAuthOutcome::InvalidCredentials);
        }
        match user.record.status {
            AccountStatus::Active => {
                Ok(HostedAuthOutcome::Active(mem_user_to_access(&user.record)?))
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
        let token = generate_hex_secret()?;
        let digest = hosted_session_digest(&token).ok_or(HostedAuthError::Unavailable)?;
        let prev_digest = previous_token.and_then(hosted_session_digest);
        let now = OffsetDateTime::now_utc();
        let ttl_secs = i64::try_from(ttl.as_secs()).unwrap_or(8 * 3600);
        let expires_at = now + time::Duration::seconds(ttl_secs);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        if let Some(prev) = prev_digest
            && let Some(sess) = guard.sessions.get_mut(&prev)
        {
            sess.revoked_at = Some(now);
        }
        guard.sessions.insert(
            digest,
            MemSession {
                user_id: user_id.to_owned(),
                expires_at,
                revoked_at: None,
            },
        );
        Ok(token)
    }

    fn resolve_session(
        &self,
        token: &str,
        expected_account: Option<&str>,
    ) -> Result<WebAccess, HostedAuthError> {
        let digest = hosted_session_digest(token).ok_or(HostedAuthError::InvalidSession)?;
        let now = OffsetDateTime::now_utc();
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let sess = guard
            .sessions
            .get(&digest)
            .ok_or(HostedAuthError::InvalidSession)?;
        if sess.revoked_at.is_some() || sess.expires_at <= now {
            return Err(HostedAuthError::InvalidSession);
        }
        if expected_account.is_some_and(|exp| exp != sess.user_id) {
            return Err(HostedAuthError::InvalidSession);
        }
        let user = guard
            .users
            .get(&sess.user_id)
            .ok_or(HostedAuthError::InvalidSession)?;
        if user.record.status != AccountStatus::Active {
            return Err(HostedAuthError::InvalidSession);
        }
        mem_user_to_access(&user.record)
    }

    fn revoke_session(
        &self,
        token: Option<&str>,
        expected_account: Option<&str>,
    ) -> Result<(), HostedAuthError> {
        let Some(digest) = token.and_then(hosted_session_digest) else {
            return Ok(());
        };
        let now = OffsetDateTime::now_utc();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        if let Some(sess) = guard.sessions.get_mut(&digest) {
            if expected_account.is_some_and(|exp| exp != sess.user_id) {
                return Err(HostedAuthError::InvalidSession);
            }
            sess.revoked_at = Some(now);
        }
        Ok(())
    }

    fn resolve_active_access(&self, user_id: &str) -> Result<Option<WebAccess>, HostedAuthError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let Some(user) = guard.users.get(user_id) else {
            return Ok(None);
        };
        if user.record.status != AccountStatus::Active {
            return Ok(None);
        }
        Ok(Some(mem_user_to_access(&user.record)?))
    }

    fn authenticate_api_token(
        &self,
        expected_account: Option<&str>,
        raw_token: &str,
    ) -> Result<Option<WebAccess>, HostedAuthError> {
        let Some(digest) = api_token_digest(raw_token) else {
            return Ok(None);
        };
        let now = OffsetDateTime::now_utc();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let Some(pos) = guard
            .api_tokens
            .iter()
            .position(|t| t.token_sha256 == digest)
        else {
            return Ok(None);
        };
        let token = &guard.api_tokens[pos];
        if token.revoked_at.is_some()
            || token.expires_at.is_some_and(|exp| exp <= now)
            || expected_account.is_some_and(|exp| exp != token.user_id)
        {
            return Ok(None);
        }
        let user_id = token.user_id.clone();
        let token_role = token.doc_role;
        let token_scope_root = token.scope_root.clone();
        let Some(user) = guard.users.get(&user_id) else {
            return Ok(None);
        };
        if user.record.status != AccountStatus::Active {
            return Ok(None);
        }
        let user_access = mem_user_to_access(&user.record)?;
        let token_root = if token_scope_root.is_empty() {
            None
        } else {
            Some(
                CanonicalPath::parse(&token_scope_root)
                    .map_err(|_| HostedAuthError::Unavailable)?,
            )
        };
        let effective = user_access.intersect(token_role, token_root.as_ref());
        if effective.is_some() {
            guard.api_tokens[pos].last_used_at = Some(now);
        }
        Ok(effective)
    }

    fn peek_invite(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError> {
        let digest = invite_token_digest(raw_token).ok_or(HostedAuthError::InvalidInvite)?;
        let now = OffsetDateTime::now_utc();
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let inv = guard
            .invites
            .iter()
            .find(|i| i.token_sha256 == digest)
            .ok_or(HostedAuthError::InvalidInvite)?;
        if inv.consumed_at.is_some() || inv.revoked_at.is_some() || inv.expires_at <= now {
            return Err(HostedAuthError::InvalidInvite);
        }
        Ok(InvitePreview {
            invite_id: inv.invite_id.clone(),
            suggested_user_id: inv.suggested_user_id.clone(),
            display_name: inv.display_name.clone(),
            doc_role: inv.doc_role,
            scope_root: inv.scope_root.clone(),
            auto_create_user_folder: inv.auto_create_user_folder,
            expires_at: format_rfc3339(inv.expires_at),
        })
    }

    fn register_with_invite(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError> {
        validate_user_id(&request.user_id)?;
        let digest =
            invite_token_digest(&request.invite_token).ok_or(HostedAuthError::InvalidInvite)?;
        let password_hash =
            passwords::hash_password(&request.password).ok_or(HostedAuthError::InvalidPassword)?;
        let requested_display = request
            .display_name
            .as_deref()
            .map(validate_display_name)
            .transpose()?;

        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        if guard.users.contains_key(&request.user_id) {
            return Err(HostedAuthError::AccountAlreadyExists);
        }
        let pos = guard
            .invites
            .iter()
            .position(|i| i.token_sha256 == digest)
            .ok_or(HostedAuthError::InvalidInvite)?;
        let inv = &guard.invites[pos];
        if inv.consumed_at.is_some() || inv.revoked_at.is_some() || inv.expires_at <= now {
            return Err(HostedAuthError::InvalidInvite);
        }
        let auto_folder = inv.auto_create_user_folder;
        let scope_root = if auto_folder {
            format!("users/{}", request.user_id)
        } else {
            inv.scope_root.clone()
        };
        let display_name = requested_display
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if inv.display_name.is_empty() {
                    request.user_id.clone()
                } else {
                    inv.display_name.clone()
                }
            });
        let doc_role = inv.doc_role;
        let quota = inv.storage_quota_bytes;
        let invite_id = inv.invite_id.clone();

        let record = HostedUserRecord {
            id: request.user_id.clone(),
            display_name,
            platform_role: PlatformRole::User,
            status: AccountStatus::Active,
            vault_id: "default".to_owned(),
            doc_role,
            scope_root: scope_root.clone(),
            storage_quota_bytes: quota,
            created_at: now_str.clone(),
            updated_at: now_str,
            disabled_at: None,
        };
        guard.users.insert(
            request.user_id.clone(),
            MemUser {
                record: record.clone(),
                password_hash,
            },
        );
        guard.invites[pos].consumed_by = Some(request.user_id.clone());
        guard.invites[pos].consumed_at = Some(now);
        push_mem_audit(
            &mut guard,
            Some(&request.user_id),
            Some(&request.user_id),
            "user_registered",
            json!({
                "mode": "invite",
                "invite_id": invite_id,
                "doc_role": doc_role.as_str(),
                "scope_root": scope_root,
                "auto_create_user_folder": auto_folder,
            }),
            now,
        );
        Ok((record, auto_folder))
    }

    fn register_pending_approval(
        &self,
        request: &RegisterPendingRequest,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        validate_user_id(&request.user_id)?;
        let display_name = validate_display_name(&request.display_name)?;
        let password_hash =
            passwords::hash_password(&request.password).ok_or(HostedAuthError::InvalidPassword)?;
        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        if guard.users.contains_key(&request.user_id) {
            return Err(HostedAuthError::AccountAlreadyExists);
        }
        let record = HostedUserRecord {
            id: request.user_id.clone(),
            display_name: if display_name.is_empty() {
                request.user_id.clone()
            } else {
                display_name
            },
            platform_role: PlatformRole::User,
            status: AccountStatus::PendingApproval,
            vault_id: "default".to_owned(),
            doc_role: Role::Reader,
            scope_root: String::new(),
            storage_quota_bytes: None,
            created_at: now_str.clone(),
            updated_at: now_str,
            disabled_at: None,
        };
        guard.users.insert(
            request.user_id.clone(),
            MemUser {
                record: record.clone(),
                password_hash,
            },
        );
        push_mem_audit(
            &mut guard,
            Some(&request.user_id),
            Some(&request.user_id),
            "user_registered",
            json!({ "mode": "pending_approval" }),
            now,
        );
        Ok(record)
    }

    fn create_invite(
        &self,
        actor_user_id: &str,
        request: &CreateInviteRequest,
    ) -> Result<CreatedInvite, HostedAuthError> {
        if let Some(suggested) = request.suggested_user_id.as_deref() {
            validate_user_id(suggested)?;
        }
        let display_name = validate_display_name(&request.display_name)?;
        let scope_root = if request.auto_create_user_folder {
            String::new()
        } else {
            validate_scope_root(&request.scope_root)?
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
        let raw_token = generate_hex_secret()?;
        let digest = invite_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let invite_id = Uuid::now_v7().to_string();
        let now = OffsetDateTime::now_utc();
        let expires_at =
            now + time::Duration::hours(i64::try_from(request.expires_in_hours).unwrap_or(48));

        let inv = MemInvite {
            invite_id: invite_id.clone(),
            token_sha256: digest,
            suggested_user_id: request.suggested_user_id.clone(),
            display_name,
            doc_role: request.doc_role,
            scope_root: scope_root.clone(),
            auto_create_user_folder: request.auto_create_user_folder,
            storage_quota_bytes: request.storage_quota_bytes,
            created_by: actor_user_id.to_owned(),
            expires_at,
            consumed_by: None,
            consumed_at: None,
            revoked_at: None,
            created_at: now,
        };
        let record = mem_invite_to_record(&inv, now);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        guard.invites.push(inv);
        push_mem_audit(
            &mut guard,
            Some(actor_user_id),
            request.suggested_user_id.as_deref(),
            "invite_created",
            json!({
                "invite_id": invite_id,
                "doc_role": request.doc_role.as_str(),
                "scope_root": scope_root,
                "auto_create_user_folder": request.auto_create_user_folder,
            }),
            now,
        );
        Ok(CreatedInvite { record, raw_token })
    }

    fn list_invites(&self) -> Result<Vec<InviteRecord>, HostedAuthError> {
        let now = OffsetDateTime::now_utc();
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let mut items: Vec<InviteRecord> = guard
            .invites
            .iter()
            .map(|i| mem_invite_to_record(i, now))
            .collect();
        items.reverse();
        Ok(items)
    }

    fn revoke_invite(&self, actor_user_id: &str, invite_id: &str) -> Result<(), HostedAuthError> {
        let now = OffsetDateTime::now_utc();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let inv = guard
            .invites
            .iter_mut()
            .find(|i| i.invite_id == invite_id && i.revoked_at.is_none() && i.consumed_at.is_none())
            .ok_or(HostedAuthError::InviteNotFound)?;
        inv.revoked_at = Some(now);
        push_mem_audit(
            &mut guard,
            Some(actor_user_id),
            None,
            "invite_revoked",
            json!({ "invite_id": invite_id }),
            now,
        );
        Ok(())
    }

    fn list_users(&self) -> Result<Vec<HostedUserRecord>, HostedAuthError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let mut users: Vec<HostedUserRecord> =
            guard.users.values().map(|u| u.record.clone()).collect();
        users.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(users)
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
            .map(validate_display_name)
            .transpose()?;
        let validated_scope = patch
            .scope_root
            .as_deref()
            .map(validate_scope_root)
            .transpose()?;
        if let QuotaPatch::Bytes(quota) = patch.storage_quota
            && quota <= 0
        {
            return Err(HostedAuthError::InvalidInput(
                "storage_quota_bytes must be positive",
            ));
        }

        let now = OffsetDateTime::now_utc();
        let now_str = format_rfc3339(now);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let existing = guard
            .users
            .get(target_user_id)
            .ok_or(HostedAuthError::UserNotFound)?
            .record
            .clone();

        let next_status = patch.status.unwrap_or(existing.status);
        let next_platform = patch.platform_role.unwrap_or(existing.platform_role);
        let next_doc_role = patch.doc_role.unwrap_or(existing.doc_role);
        let next_scope = validated_scope.unwrap_or_else(|| existing.scope_root.clone());
        let next_display = validated_display.unwrap_or_else(|| existing.display_name.clone());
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
            let other_active_admins = guard
                .users
                .values()
                .filter(|u| {
                    u.record.id != target_user_id
                        && u.record.status == AccountStatus::Active
                        && u.record.platform_role == PlatformRole::OpsAdmin
                })
                .count();
            if other_active_admins == 0 {
                return Err(HostedAuthError::LastAdminProtected);
            }
        }

        let became_disabled =
            existing.status != AccountStatus::Disabled && next_status == AccountStatus::Disabled;
        let became_approved = existing.status == AccountStatus::PendingApproval
            && next_status == AccountStatus::Active;
        let became_enabled =
            existing.status == AccountStatus::Disabled && next_status == AccountStatus::Active;
        let role_or_scope_changed = existing.doc_role != next_doc_role
            || existing.scope_root != next_scope
            || existing.platform_role != next_platform;

        let updated = HostedUserRecord {
            id: existing.id.clone(),
            display_name: next_display,
            platform_role: next_platform,
            status: next_status,
            vault_id: existing.vault_id,
            doc_role: next_doc_role,
            scope_root: next_scope.clone(),
            storage_quota_bytes: next_quota,
            created_at: existing.created_at,
            updated_at: now_str.clone(),
            disabled_at: if next_status == AccountStatus::Disabled {
                existing.disabled_at.or(Some(now_str))
            } else {
                None
            },
        };

        if let Some(entry) = guard.users.get_mut(target_user_id) {
            entry.record = updated.clone();
        }

        let mut revoked_sessions = 0_u64;
        let mut revoked_api_tokens = 0_u64;
        if became_disabled {
            for sess in guard.sessions.values_mut() {
                if sess.user_id == target_user_id && sess.revoked_at.is_none() {
                    sess.revoked_at = Some(now);
                    revoked_sessions += 1;
                }
            }
            for token in &mut guard.api_tokens {
                if token.user_id == target_user_id && token.revoked_at.is_none() {
                    token.revoked_at = Some(now);
                    revoked_api_tokens += 1;
                }
            }
            push_mem_audit(
                &mut guard,
                Some(actor_user_id),
                Some(target_user_id),
                "user_disabled",
                json!({
                    "revoked_sessions": revoked_sessions,
                    "revoked_api_tokens": revoked_api_tokens,
                }),
                now,
            );
        } else if became_approved {
            push_mem_audit(
                &mut guard,
                Some(actor_user_id),
                Some(target_user_id),
                "user_approved",
                json!({
                    "doc_role": next_doc_role.as_str(),
                    "scope_root": next_scope,
                }),
                now,
            );
        } else if became_enabled {
            push_mem_audit(
                &mut guard,
                Some(actor_user_id),
                Some(target_user_id),
                "user_enabled",
                json!({
                    "doc_role": next_doc_role.as_str(),
                    "scope_root": next_scope,
                }),
                now,
            );
        }

        if role_or_scope_changed && !became_approved {
            push_mem_audit(
                &mut guard,
                Some(actor_user_id),
                Some(target_user_id),
                "role_updated",
                json!({
                    "platform_role": next_platform.as_str(),
                    "doc_role": next_doc_role.as_str(),
                    "scope_root": next_scope,
                }),
                now,
            );
        }

        Ok(UpdateUserOutcome {
            user: updated,
            became_disabled,
            revoked_sessions,
            revoked_api_tokens,
        })
    }

    fn create_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        request: &CreateApiTokenRequest,
    ) -> Result<CreatedApiToken, HostedAuthError> {
        let label = validate_token_label(&request.label)?;
        let scope_root = validate_scope_root(&request.scope_root)?;
        let token_root = if scope_root.is_empty() {
            None
        } else {
            Some(
                CanonicalPath::parse(&scope_root)
                    .map_err(|_| HostedAuthError::InvalidInput("invalid scope_root"))?,
            )
        };
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let user = guard
            .users
            .get(target_user_id)
            .ok_or(HostedAuthError::UserNotFound)?;
        if user.record.status != AccountStatus::Active {
            return Err(HostedAuthError::InvalidInput(
                "target account is not active",
            ));
        }
        let user_access = mem_user_to_access(&user.record)?;
        if request.doc_role == Role::Editor && !user_access.can_edit() {
            return Err(HostedAuthError::TokenExceedsUserScope);
        }
        if !scope_contains(user_access.root.as_ref(), token_root.as_ref()) {
            return Err(HostedAuthError::TokenExceedsUserScope);
        }

        let raw_token = generate_api_token_secret()?;
        let digest = api_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let now = OffsetDateTime::now_utc();
        let expires_at = match request.expires_in_days {
            Some(0) => {
                return Err(HostedAuthError::InvalidInput(
                    "expires_in_days must be positive",
                ));
            }
            Some(days) => {
                Some(now + time::Duration::days(i64::try_from(days.min(3650)).unwrap_or(90)))
            }
            None => None,
        };
        let token_id = Uuid::now_v7().to_string();
        let item = MemApiToken {
            token_id: token_id.clone(),
            user_id: target_user_id.to_owned(),
            label: label.clone(),
            token_sha256: digest,
            doc_role: request.doc_role,
            scope_root: scope_root.clone(),
            expires_at,
            last_used_at: None,
            revoked_at: None,
            created_at: now,
        };
        let record = ApiTokenRecord {
            token_id: item.token_id.clone(),
            user_id: item.user_id.clone(),
            label: item.label.clone(),
            doc_role: item.doc_role,
            scope_root: item.scope_root.clone(),
            expires_at: item.expires_at.map(format_rfc3339),
            last_used_at: None,
            revoked_at: None,
            created_at: format_rfc3339(item.created_at),
        };
        guard.api_tokens.push(item);
        push_mem_audit(
            &mut guard,
            Some(actor_user_id),
            Some(target_user_id),
            "api_token_created",
            json!({
                "token_id": token_id,
                "label": label,
                "doc_role": request.doc_role.as_str(),
                "scope_root": scope_root,
            }),
            now,
        );
        Ok(CreatedApiToken { record, raw_token })
    }

    fn list_api_tokens(
        &self,
        target_user_id: &str,
    ) -> Result<Vec<ApiTokenRecord>, HostedAuthError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let mut items: Vec<ApiTokenRecord> = guard
            .api_tokens
            .iter()
            .filter(|t| t.user_id == target_user_id)
            .map(|t| ApiTokenRecord {
                token_id: t.token_id.clone(),
                user_id: t.user_id.clone(),
                label: t.label.clone(),
                doc_role: t.doc_role,
                scope_root: t.scope_root.clone(),
                expires_at: t.expires_at.map(format_rfc3339),
                last_used_at: t.last_used_at.map(format_rfc3339),
                revoked_at: t.revoked_at.map(format_rfc3339),
                created_at: format_rfc3339(t.created_at),
            })
            .collect();
        items.reverse();
        Ok(items)
    }

    fn revoke_api_token(
        &self,
        actor_user_id: &str,
        target_user_id: &str,
        token_id: &str,
    ) -> Result<(), HostedAuthError> {
        let now = OffsetDateTime::now_utc();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let token = guard
            .api_tokens
            .iter_mut()
            .find(|t| {
                t.token_id == token_id && t.user_id == target_user_id && t.revoked_at.is_none()
            })
            .ok_or(HostedAuthError::TokenNotFound)?;
        token.revoked_at = Some(now);
        push_mem_audit(
            &mut guard,
            Some(actor_user_id),
            Some(target_user_id),
            "api_token_revoked",
            json!({ "token_id": token_id }),
            now,
        );
        Ok(())
    }

    fn list_audit_events(
        &self,
        limit: usize,
        before_seq: Option<i64>,
    ) -> Result<Vec<AuditEventRecord>, HostedAuthError> {
        let limit = limit.clamp(1, 200);
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        let events = guard
            .audit_events
            .iter()
            .rev()
            .filter(|e| before_seq.is_none_or(|cursor| e.seq < cursor))
            .take(limit)
            .cloned()
            .collect();
        Ok(events)
    }
}
