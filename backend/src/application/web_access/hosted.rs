use std::{fmt, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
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

/// 256비트 CSPRNG 16진수 비밀 토큰을 생성합니다.
///
/// # Errors
/// OS 엔트로피 소스에 접근할 수 없으면 [`HostedAuthError::Unavailable`]를 반환합니다.
pub fn generate_hex_secret() -> Result<Zeroizing<String>, HostedAuthError> {
    let mut random = Zeroizing::new([0_u8; 32]);
    getrandom::getrandom(random.as_mut()).map_err(|_| HostedAuthError::Unavailable)?;
    Ok(Zeroizing::new(hex::encode(random.as_ref())))
}

/// `kos_pat_` 접두사가 붙은 Scoped API/MCP 토큰 원문을 생성합니다.
///
/// # Errors
/// OS 엔트로피 소스에 접근할 수 없으면 [`HostedAuthError::Unavailable`]를 반환합니다.
pub fn generate_api_token_secret() -> Result<Zeroizing<String>, HostedAuthError> {
    let hex = generate_hex_secret()?;
    Ok(Zeroizing::new(format!(
        "{API_TOKEN_PREFIX}{}",
        hex.as_str()
    )))
}

/// 비밀번호 정책을 검증하고 Argon2id PHC 해시를 생성합니다.
///
/// # Errors
/// 비밀번호 정책을 위반하면 [`HostedAuthError::InvalidPassword`]를 반환합니다.
pub fn hash_hosted_password(password: &str) -> Result<String, HostedAuthError> {
    passwords::hash_password(password).ok_or(HostedAuthError::InvalidPassword)
}

#[must_use]
pub fn verify_hosted_password(password: &str, phc_hash: &str) -> bool {
    passwords::verify_password(password, phc_hash)
}

#[must_use]
pub fn dummy_hosted_password_hash() -> Option<String> {
    passwords::dummy_hash()
}

/// 표시명을 정규화하고 길이·제어문자 정책을 검증합니다.
///
/// # Errors
/// 길이 초과 또는 제어문자가 포함되면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_display_name(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_DISPLAY_NAME_LEN || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err(HostedAuthError::InvalidInput("invalid display_name"));
    }
    Ok(trimmed.to_owned())
}

/// API 토큰 라벨을 정규화하고 공백·길이·제어문자 정책을 검증합니다.
///
/// # Errors
/// 비어 있거나 길이 초과 또는 제어문자가 포함되면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_token_label(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_TOKEN_LABEL_LEN
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return Err(HostedAuthError::InvalidInput("invalid token label"));
    }
    Ok(trimmed.to_owned())
}

/// Vault 접근 범위 경로(`scope_root`)를 정규화·검증합니다.
///
/// # Errors
/// 경로 형식이 유효하지 않으면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_scope_root(raw: &str) -> Result<String, HostedAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let parsed = CanonicalPath::parse(trimmed)
        .map_err(|_| HostedAuthError::InvalidInput("invalid scope_root"))?;
    Ok(parsed.to_string())
}

/// 호스팅 사용자 ID 형식을 검증합니다.
///
/// # Errors
/// 허용되지 않는 문자나 길이이면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_user_id(id: &str) -> Result<(), HostedAuthError> {
    validate_account(id, Role::Reader, "")
        .map(|_| ())
        .map_err(|_| HostedAuthError::InvalidInput("invalid user id"))
}

#[must_use]
pub fn format_rfc3339(ts: OffsetDateTime) -> String {
    ts.format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned())
}

/// 계정 메타데이터로부터 [`WebAccess`]를 조립합니다.
///
/// # Errors
/// 저장된 `scope_root`가 유효한 경로가 아니면 [`HostedAuthError::Unavailable`]를 반환합니다.
pub fn access_from_fields(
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

/// 소유자 계정 권한과 Scoped API 토큰의 유효 권한 교집합을 계산합니다.
///
/// # Errors
/// 저장된 토큰 `scope_root`가 손상되었으면 [`HostedAuthError::Unavailable`]를 반환합니다.
pub fn intersect_token_access(
    owner: &WebAccess,
    token_role: Role,
    token_scope_root: &str,
) -> Result<Option<WebAccess>, HostedAuthError> {
    let token_root = if token_scope_root.is_empty() {
        None
    } else {
        Some(CanonicalPath::parse(token_scope_root).map_err(|_| HostedAuthError::Unavailable)?)
    };
    Ok(owner.intersect(token_role, token_root.as_ref()))
}

/// 새 API 토큰의 역할·범위가 소유자 계정 권한을 초과하지 않는지 검증합니다.
///
/// # Errors
/// 범위 경로가 잘못되었거나 소유자 권한을 초과하면 [`HostedAuthError`]를 반환합니다.
pub fn ensure_token_within_owner_scope(
    owner: &WebAccess,
    token_role: Role,
    raw_scope_root: &str,
) -> Result<String, HostedAuthError> {
    let scope_root = validate_scope_root(raw_scope_root)?;
    let token_root = if scope_root.is_empty() {
        None
    } else {
        Some(
            CanonicalPath::parse(&scope_root)
                .map_err(|_| HostedAuthError::InvalidInput("invalid scope_root"))?,
        )
    };
    if token_role == Role::Editor && !owner.can_edit() {
        return Err(HostedAuthError::TokenExceedsUserScope);
    }
    if !scope_contains(owner.root.as_ref(), token_root.as_ref()) {
        return Err(HostedAuthError::TokenExceedsUserScope);
    }
    Ok(scope_root)
}

/// API 토큰 만료 일수(1..=3650일 또는 무기한)를 검증합니다.
///
/// # Errors
/// 0일이면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_token_expiry_days(
    expires_in_days: Option<u64>,
) -> Result<Option<i64>, HostedAuthError> {
    match expires_in_days {
        Some(0) => Err(HostedAuthError::InvalidInput(
            "expires_in_days must be positive",
        )),
        Some(days) => Ok(Some(i64::try_from(days.min(3650)).unwrap_or(90))),
        None => Ok(None),
    }
}

/// 초대 생성 요청의 공통 도메인 불변 조건을 검증하고 정규화된 값을 반환합니다.
pub struct ValidatedInviteInput {
    pub display_name: String,
    pub scope_root: String,
    pub expires_in_hours: i64,
}

/// # Errors
/// 입력 필드·할당량·만료 시간이 정책을 위반하면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn validate_create_invite(
    request: &CreateInviteRequest,
) -> Result<ValidatedInviteInput, HostedAuthError> {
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
    Ok(ValidatedInviteInput {
        display_name,
        scope_root,
        expires_in_hours: i64::try_from(request.expires_in_hours).unwrap_or(48),
    })
}

/// 초대 기반 가입 시 최종 표시명과 `scope_root`를 결정합니다.
#[must_use]
pub fn resolve_invite_display_and_scope(
    user_id: &str,
    requested_display: Option<String>,
    invite_display: &str,
    invite_scope: &str,
    auto_folder: bool,
) -> (String, String) {
    let scope_root = if auto_folder {
        format!("users/{user_id}")
    } else {
        invite_scope.to_owned()
    };
    let display_name = requested_display
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if invite_display.is_empty() {
                user_id.to_owned()
            } else {
                invite_display.to_owned()
            }
        });
    (display_name, scope_root)
}

/// 사용자 상태 전이 종류입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserStatusTransition {
    Unchanged,
    Disabled,
    Approved,
    Enabled,
}

/// 사용자 갱신 요청을 기존 레코드와 병합한 도메인 상태 전이 결과입니다.
pub struct ResolvedUserPatch {
    pub next_display: String,
    pub next_status: AccountStatus,
    pub next_platform: PlatformRole,
    pub next_doc_role: Role,
    pub next_scope: String,
    pub next_quota: Option<i64>,
    pub status_transition: UserStatusTransition,
    pub needs_last_admin_check: bool,
    pub role_or_scope_changed: bool,
}

/// 사용자 수정 패치를 검증하고 상태 전이 플래그를 일관되게 계산합니다.
///
/// # Errors
/// 표시명, `scope_root`, 또는 `storage_quota`가 유효하지 않으면 [`HostedAuthError::InvalidInput`]을 반환합니다.
pub fn resolve_user_patch(
    existing: &HostedUserRecord,
    patch: &UpdateUserRequest,
) -> Result<ResolvedUserPatch, HostedAuthError> {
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

    let status_transition = if existing.status != AccountStatus::Disabled
        && next_status == AccountStatus::Disabled
    {
        UserStatusTransition::Disabled
    } else if existing.status == AccountStatus::PendingApproval
        && next_status == AccountStatus::Active
    {
        UserStatusTransition::Approved
    } else if existing.status == AccountStatus::Disabled && next_status == AccountStatus::Active {
        UserStatusTransition::Enabled
    } else {
        UserStatusTransition::Unchanged
    };
    let role_or_scope_changed = existing.doc_role != next_doc_role
        || existing.scope_root != next_scope
        || existing.platform_role != next_platform;

    Ok(ResolvedUserPatch {
        next_display,
        next_status,
        next_platform,
        next_doc_role,
        next_scope,
        next_quota,
        status_transition,
        needs_last_admin_check: was_active_admin && !stays_active_admin,
        role_or_scope_changed,
    })
}

/// 마지막 활성 `ops_admin` 보호 규칙을 강제합니다.
///
/// # Errors
/// 다른 활성 관리자가 0명이면 [`HostedAuthError::LastAdminProtected`]를 반환합니다.
pub fn ensure_remaining_active_admin(remaining_other_admins: usize) -> Result<(), HostedAuthError> {
    if remaining_other_admins == 0 {
        return Err(HostedAuthError::LastAdminProtected);
    }
    Ok(())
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

    /// Readiness 프로브용 호스팅 인증 저장소 연결 상태를 점검합니다.
    ///
    /// # Errors
    /// 저장소에 접근할 수 없으면 [`HostedAuthError::Unavailable`]를 반환합니다.
    fn health_check(&self) -> Result<(), HostedAuthError>;
}
