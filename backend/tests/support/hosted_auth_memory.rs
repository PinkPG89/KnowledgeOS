//! 외부 `PostgreSQL` 없이 통합 계약 테스트에서 호스팅 인증 계약을 검증하는 인메모리 테스트 더블입니다.
//! 프로덕션 바이너리 비대화를 막기 위해 `tests/support/` 전용으로 분리되어 있으며,
//! 도메인 검증·권한 교집합·마지막 관리자 보호 규칙은 `knowledgeos_backend::application::web_access::hosted`의
//! 공통 헬퍼를 그대로 재사용합니다.

use std::{collections::HashMap, fmt, sync::Mutex, time::Duration};

use knowledgeos_backend::application::web_access::{
    AccountStatus, ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest, CreateInviteRequest,
    CreatedApiToken, CreatedInvite, HostedAuthError, HostedAuthOutcome, HostedAuthStore,
    HostedUserRecord, InvitePreview, InviteRecord, PlatformRole, RegisterPendingRequest,
    RegisterWithInviteRequest, Role, UpdateUserOutcome, UpdateUserRequest, WebAccess, hosted,
};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;
use zeroize::Zeroizing;

type TokenDigest = [u8; 32];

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
    unhealthy: bool,
}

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
            dummy_password_hash: hosted::dummy_hosted_password_hash().unwrap_or_else(|| {
                "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned()
            }),
        }
    }

    #[allow(dead_code)]
    pub fn set_healthy(&self, healthy: bool) {
        if let Ok(mut guard) = self.state.lock() {
            guard.unhealthy = !healthy;
        }
    }

    pub fn upsert_bootstrap_account(
        &self,
        id: &str,
        role: Role,
        scope_root: &str,
        password: &str,
        is_admin: bool,
    ) -> Result<HostedUserRecord, HostedAuthError> {
        hosted::validate_user_id(id)?;
        let scope_root = hosted::validate_scope_root(scope_root)?;
        let password_hash = hosted::hash_hosted_password(password)?;
        let now = OffsetDateTime::now_utc();
        let now_str = hosted::format_rfc3339(now);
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
    hosted::access_from_fields(
        user.id.clone(),
        user.doc_role,
        &user.scope_root,
        user.platform_role,
    )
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
        expires_at: hosted::format_rfc3339(inv.expires_at),
        consumed_by: inv.consumed_by.clone(),
        consumed_at: inv.consumed_at.map(hosted::format_rfc3339),
        revoked_at: inv.revoked_at.map(hosted::format_rfc3339),
        created_at: hosted::format_rfc3339(inv.created_at),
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
        occurred_at: hosted::format_rfc3339(now),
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
        let verified = hosted::verify_hosted_password(password, hash);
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
        let token = hosted::generate_hex_secret()?;
        let digest = hosted::hosted_session_digest(&token).ok_or(HostedAuthError::Unavailable)?;
        let prev_digest = previous_token.and_then(hosted::hosted_session_digest);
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
        let digest = hosted::hosted_session_digest(token).ok_or(HostedAuthError::InvalidSession)?;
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
        let Some(digest) = token.and_then(hosted::hosted_session_digest) else {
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
        let Some(digest) = hosted::api_token_digest(raw_token) else {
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
        let effective =
            hosted::intersect_token_access(&user_access, token_role, &token_scope_root)?;
        if effective.is_some() {
            guard.api_tokens[pos].last_used_at = Some(now);
        }
        Ok(effective)
    }

    fn peek_invite(&self, raw_token: &str) -> Result<InvitePreview, HostedAuthError> {
        let digest =
            hosted::invite_token_digest(raw_token).ok_or(HostedAuthError::InvalidInvite)?;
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
            expires_at: hosted::format_rfc3339(inv.expires_at),
        })
    }

    fn register_with_invite(
        &self,
        request: &RegisterWithInviteRequest,
    ) -> Result<(HostedUserRecord, bool), HostedAuthError> {
        hosted::validate_user_id(&request.user_id)?;
        let digest = hosted::invite_token_digest(&request.invite_token)
            .ok_or(HostedAuthError::InvalidInvite)?;
        let password_hash = hosted::hash_hosted_password(&request.password)?;
        let requested_display = request
            .display_name
            .as_deref()
            .map(hosted::validate_display_name)
            .transpose()?;

        let now = OffsetDateTime::now_utc();
        let now_str = hosted::format_rfc3339(now);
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
        let (display_name, scope_root) = hosted::resolve_invite_display_and_scope(
            &request.user_id,
            requested_display,
            &inv.display_name,
            &inv.scope_root,
            auto_folder,
        );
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
        hosted::validate_user_id(&request.user_id)?;
        let display_name = hosted::validate_display_name(&request.display_name)?;
        let password_hash = hosted::hash_hosted_password(&request.password)?;
        let now = OffsetDateTime::now_utc();
        let now_str = hosted::format_rfc3339(now);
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
        let validated = hosted::validate_create_invite(request)?;
        let raw_token = hosted::generate_hex_secret()?;
        let digest = hosted::invite_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let invite_id = Uuid::now_v7().to_string();
        let now = OffsetDateTime::now_utc();
        let expires_at = now + time::Duration::hours(validated.expires_in_hours);

        let inv = MemInvite {
            invite_id: invite_id.clone(),
            token_sha256: digest,
            suggested_user_id: request.suggested_user_id.clone(),
            display_name: validated.display_name,
            doc_role: request.doc_role,
            scope_root: validated.scope_root.clone(),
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
                "scope_root": validated.scope_root,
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
        let now = OffsetDateTime::now_utc();
        let now_str = hosted::format_rfc3339(now);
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
        let resolved = hosted::resolve_user_patch(&existing, patch)?;

        if resolved.needs_last_admin_check {
            let other_active_admins = guard
                .users
                .values()
                .filter(|u| {
                    u.record.id != target_user_id
                        && u.record.status == AccountStatus::Active
                        && u.record.platform_role == PlatformRole::OpsAdmin
                })
                .count();
            hosted::ensure_remaining_active_admin(other_active_admins)?;
        }

        let updated = HostedUserRecord {
            id: existing.id.clone(),
            display_name: resolved.next_display,
            platform_role: resolved.next_platform,
            status: resolved.next_status,
            vault_id: existing.vault_id,
            doc_role: resolved.next_doc_role,
            scope_root: resolved.next_scope.clone(),
            storage_quota_bytes: resolved.next_quota,
            created_at: existing.created_at,
            updated_at: now_str.clone(),
            disabled_at: if resolved.next_status == AccountStatus::Disabled {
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
        let became_disabled = resolved.status_transition == hosted::UserStatusTransition::Disabled;
        match resolved.status_transition {
            hosted::UserStatusTransition::Disabled => {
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
            }
            hosted::UserStatusTransition::Approved => {
                push_mem_audit(
                    &mut guard,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "user_approved",
                    json!({
                        "doc_role": resolved.next_doc_role.as_str(),
                        "scope_root": resolved.next_scope,
                    }),
                    now,
                );
            }
            hosted::UserStatusTransition::Enabled => {
                push_mem_audit(
                    &mut guard,
                    Some(actor_user_id),
                    Some(target_user_id),
                    "user_enabled",
                    json!({
                        "doc_role": resolved.next_doc_role.as_str(),
                        "scope_root": resolved.next_scope,
                    }),
                    now,
                );
            }
            hosted::UserStatusTransition::Unchanged => {}
        }

        if resolved.role_or_scope_changed
            && resolved.status_transition != hosted::UserStatusTransition::Approved
        {
            push_mem_audit(
                &mut guard,
                Some(actor_user_id),
                Some(target_user_id),
                "role_updated",
                json!({
                    "platform_role": resolved.next_platform.as_str(),
                    "doc_role": resolved.next_doc_role.as_str(),
                    "scope_root": resolved.next_scope,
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
        let label = hosted::validate_token_label(&request.label)?;
        let expiry_days = hosted::validate_token_expiry_days(request.expires_in_days)?;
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
        let scope_root = hosted::ensure_token_within_owner_scope(
            &user_access,
            request.doc_role,
            &request.scope_root,
        )?;

        let raw_token = hosted::generate_api_token_secret()?;
        let digest = hosted::api_token_digest(&raw_token).ok_or(HostedAuthError::Unavailable)?;
        let now = OffsetDateTime::now_utc();
        let expires_at = expiry_days.map(|days| now + time::Duration::days(days));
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
            expires_at: item.expires_at.map(hosted::format_rfc3339),
            last_used_at: None,
            revoked_at: None,
            created_at: hosted::format_rfc3339(item.created_at),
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
                expires_at: t.expires_at.map(hosted::format_rfc3339),
                last_used_at: t.last_used_at.map(hosted::format_rfc3339),
                revoked_at: t.revoked_at.map(hosted::format_rfc3339),
                created_at: hosted::format_rfc3339(t.created_at),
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

    fn health_check(&self) -> Result<(), HostedAuthError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| HostedAuthError::Unavailable)?;
        if guard.unhealthy {
            Err(HostedAuthError::Unavailable)
        } else {
            Ok(())
        }
    }
}
