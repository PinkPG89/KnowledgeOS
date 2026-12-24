use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State, rejection::JsonRejection},
    http::{Method, StatusCode, request::Parts},
    routing::{delete, get, patch},
};
use serde::{Deserialize, Serialize};

use crate::{
    application::web_access::{
        AccountStatus, ApiTokenRecord, AuditEventRecord, CreateApiTokenRequest,
        CreateInviteRequest, DEFAULT_INVITE_TTL_HOURS, HostedUserRecord, InviteRecord,
        PlatformRole, QuotaPatch, Role, UpdateUserRequest, WebAccess,
    },
    state::AppState,
};

use super::{
    error::ApiError,
    web_session::{AuthenticatedWebRequest, check_optional_origin, require_origin},
};

struct OpsAdminRequest(WebAccess);

impl FromRequestParts<AppState> for OpsAdminRequest {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let AuthenticatedWebRequest(access) =
            AuthenticatedWebRequest::from_request_parts(parts, state).await?;
        if matches!(parts.method, Method::GET | Method::HEAD) {
            check_optional_origin(&state.config, &parts.headers)?;
        } else {
            require_origin(&state.config, &parts.headers)?;
        }
        if !access.is_ops_admin() {
            return Err(ApiError::web_access_denied());
        }
        if state.hosted_auth.is_none() {
            return Err(ApiError::hosted_auth_unavailable());
        }
        Ok(Self(access))
    }
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/users", get(list_users))
        .route("/admin/users/{id}", patch(update_user))
        .route(
            "/admin/users/{id}/tokens",
            get(list_user_tokens).post(create_user_token),
        )
        .route(
            "/admin/users/{id}/tokens/{token_id}",
            delete(revoke_user_token),
        )
        .route("/admin/invites", get(list_invites).post(create_invite))
        .route("/admin/invites/{invite_id}", delete(revoke_invite))
        .route("/admin/audit", get(list_audit_events))
        .layer(DefaultBodyLimit::max(8192))
}

#[derive(Serialize)]
struct UsersResponse {
    users: Vec<HostedUserRecord>,
}

async fn list_users(
    OpsAdminRequest(_admin): OpsAdminRequest,
    State(state): State<AppState>,
) -> Result<Json<UsersResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let users = tokio::task::spawn_blocking(move || store.list_users())
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(UsersResponse { users }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateUserBody {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    status: Option<AccountStatus>,
    #[serde(default)]
    doc_role: Option<Role>,
    #[serde(default)]
    scope_root: Option<String>,
    #[serde(default)]
    auto_create_user_folder: Option<bool>,
    #[serde(default)]
    platform_role: Option<PlatformRole>,
    #[serde(default)]
    storage_quota_bytes: Option<i64>,
    #[serde(default)]
    clear_storage_quota: bool,
}

#[derive(Serialize)]
struct UpdateUserResponse {
    user: HostedUserRecord,
    revoked_sessions: u64,
    revoked_api_tokens: u64,
    revoked_sync_devices: usize,
}

async fn update_user(
    OpsAdminRequest(admin): OpsAdminRequest,
    State(state): State<AppState>,
    Path(target_id): Path<String>,
    body: Result<Json<UpdateUserBody>, JsonRejection>,
) -> Result<Json<UpdateUserResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_admin_request())?;
    let auto_folder = payload.auto_create_user_folder.unwrap_or(false);
    let effective_scope = if auto_folder {
        Some(format!("users/{target_id}"))
    } else {
        payload.scope_root
    };
    let storage_quota = if payload.clear_storage_quota {
        QuotaPatch::Unlimited
    } else if let Some(bytes) = payload.storage_quota_bytes {
        QuotaPatch::Bytes(bytes)
    } else {
        QuotaPatch::Unchanged
    };
    let patch = UpdateUserRequest {
        display_name: payload.display_name,
        status: payload.status,
        doc_role: payload.doc_role,
        scope_root: effective_scope,
        platform_role: payload.platform_role,
        storage_quota,
    };

    let actor_id = admin.id;
    let organizer = state.vault_organizer.clone();
    let sync_store = state.sync_store.clone();
    let target_for_task = target_id.clone();

    let (outcome, revoked_sync_devices) =
        tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let outcome = store
                .update_user(&actor_id, &target_for_task, &patch)
                .map_err(ApiError::from_hosted_auth)?;
            if auto_folder {
                organizer
                    .ensure_user_folder(&target_for_task)
                    .map_err(ApiError::from_vault_op)?;
            }
            let revoked_devices = if outcome.became_disabled {
                if let Some(sync) = sync_store.as_deref() {
                    sync.revoke_all_devices_for_account(&target_for_task)
                        .map_err(ApiError::from_sync_store)?
                } else {
                    0
                }
            } else {
                0
            };
            Ok((outcome, revoked_devices))
        })
        .await
        .map_err(|err| ApiError::task_failure(&err))??;

    Ok(Json(UpdateUserResponse {
        user: outcome.user,
        revoked_sessions: outcome.revoked_sessions,
        revoked_api_tokens: outcome.revoked_api_tokens,
        revoked_sync_devices,
    }))
}

#[derive(Serialize)]
struct InvitesResponse {
    invites: Vec<InviteRecord>,
}

async fn list_invites(
    OpsAdminRequest(_admin): OpsAdminRequest,
    State(state): State<AppState>,
) -> Result<Json<InvitesResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let invites = tokio::task::spawn_blocking(move || store.list_invites())
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(InvitesResponse { invites }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateInviteBody {
    #[serde(default)]
    suggested_user_id: Option<String>,
    #[serde(default)]
    display_name: String,
    doc_role: Role,
    #[serde(default)]
    scope_root: String,
    #[serde(default)]
    auto_create_user_folder: bool,
    #[serde(default)]
    storage_quota_bytes: Option<i64>,
    #[serde(default)]
    expires_in_hours: Option<u64>,
}

#[derive(Serialize)]
struct CreateInviteResponse {
    invite: InviteRecord,
    invite_token: String,
    invite_path: String,
}

async fn create_invite(
    OpsAdminRequest(admin): OpsAdminRequest,
    State(state): State<AppState>,
    body: Result<Json<CreateInviteBody>, JsonRejection>,
) -> Result<(StatusCode, Json<CreateInviteResponse>), ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_admin_request())?;
    let suggested = payload
        .suggested_user_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let req = CreateInviteRequest {
        suggested_user_id: suggested,
        display_name: payload.display_name,
        doc_role: payload.doc_role,
        scope_root: payload.scope_root,
        auto_create_user_folder: payload.auto_create_user_folder,
        storage_quota_bytes: payload.storage_quota_bytes,
        expires_in_hours: payload.expires_in_hours.unwrap_or(DEFAULT_INVITE_TTL_HOURS),
    };
    let actor_id = admin.id;
    let created = tokio::task::spawn_blocking(move || store.create_invite(&actor_id, &req))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;

    let token_str = created.raw_token.as_str().to_owned();
    let invite_path = format!("/?invite={token_str}");
    Ok((
        StatusCode::CREATED,
        Json(CreateInviteResponse {
            invite: created.record,
            invite_token: token_str,
            invite_path,
        }),
    ))
}

async fn revoke_invite(
    OpsAdminRequest(admin): OpsAdminRequest,
    State(state): State<AppState>,
    Path(invite_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let actor_id = admin.id;
    tokio::task::spawn_blocking(move || store.revoke_invite(&actor_id, &invite_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct AuditQuery {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    before_seq: Option<i64>,
}

#[derive(Serialize)]
struct AuditEventsResponse {
    events: Vec<AuditEventRecord>,
}

async fn list_audit_events(
    OpsAdminRequest(_admin): OpsAdminRequest,
    State(state): State<AppState>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<AuditEventsResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let limit = query.limit.unwrap_or(50);
    let before_seq = query.before_seq;
    let events = tokio::task::spawn_blocking(move || store.list_audit_events(limit, before_seq))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(AuditEventsResponse { events }))
}

#[derive(Serialize)]
struct AdminTokensResponse {
    tokens: Vec<ApiTokenRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdminCreateTokenBody {
    label: String,
    doc_role: Role,
    #[serde(default)]
    scope_root: String,
    #[serde(default)]
    expires_in_days: Option<u64>,
}

#[derive(Serialize)]
struct AdminCreatedTokenResponse {
    token: ApiTokenRecord,
    raw_token: String,
}

async fn list_user_tokens(
    OpsAdminRequest(_admin): OpsAdminRequest,
    State(state): State<AppState>,
    Path(target_id): Path<String>,
) -> Result<Json<AdminTokensResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let tokens = tokio::task::spawn_blocking(move || store.list_api_tokens(&target_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(AdminTokensResponse { tokens }))
}

async fn create_user_token(
    OpsAdminRequest(admin): OpsAdminRequest,
    State(state): State<AppState>,
    Path(target_id): Path<String>,
    body: Result<Json<AdminCreateTokenBody>, JsonRejection>,
) -> Result<(StatusCode, Json<AdminCreatedTokenResponse>), ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_admin_request())?;
    let req = CreateApiTokenRequest {
        label: payload.label,
        doc_role: payload.doc_role,
        scope_root: payload.scope_root,
        expires_in_days: payload.expires_in_days,
    };
    let actor_id = admin.id;
    let created =
        tokio::task::spawn_blocking(move || store.create_api_token(&actor_id, &target_id, &req))
            .await
            .map_err(|err| ApiError::task_failure(&err))?
            .map_err(ApiError::from_hosted_auth)?;
    Ok((
        StatusCode::CREATED,
        Json(AdminCreatedTokenResponse {
            token: created.record,
            raw_token: created.raw_token.as_str().to_owned(),
        }),
    ))
}

async fn revoke_user_token(
    OpsAdminRequest(admin): OpsAdminRequest,
    State(state): State<AppState>,
    Path((target_id, token_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let actor_id = admin.id;
    tokio::task::spawn_blocking(move || store.revoke_api_token(&actor_id, &target_id, &token_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(StatusCode::NO_CONTENT)
}
