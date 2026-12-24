use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{
    application::web_access::{
        AccountStatus, ApiTokenRecord, CreateApiTokenRequest, HostedAuthOutcome, InvitePreview,
        PlatformRole, RegisterPendingRequest, RegisterWithInviteRequest, Role, SESSION_TTL,
        SessionError, WebAccess,
    },
    config::AppConfig,
    state::AppState,
};

use super::error::ApiError;

const ACCOUNT_HEADER: &str = "x-knowledgeos-account";

pub(super) struct AuthenticatedWebRequest(pub(super) WebAccess);

impl FromRequestParts<AppState> for AuthenticatedWebRequest {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = session_token(&state.config, &parts.headers)
            .ok_or_else(ApiError::web_login_required)?;
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            require_origin(&state.config, &parts.headers)?;
        }
        if let Some(store) = state.hosted_auth.clone() {
            let owned_token = Zeroizing::new(token.to_owned());
            let expected = expected_account(&parts.headers).map(str::to_owned);
            let live_access = tokio::task::spawn_blocking(move || {
                store.resolve_session(&owned_token, expected.as_deref())
            })
            .await
            .map_err(|err| ApiError::task_failure(&err))?
            .map_err(ApiError::from_hosted_auth)?;
            return Ok(Self(live_access));
        }

        let session_access = state
            .web_sessions
            .resolve(token, expected_account(&parts.headers))
            .map_err(map_session_error)?;
        let accounts = state.current_web_accounts().await;
        let live_access = accounts
            .resolve_access(&session_access.id)
            .ok_or_else(ApiError::web_login_required)?;
        Ok(Self(live_access))
    }
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/web/auth-config", get(auth_config))
        .route(
            "/web/session",
            get(current_session).post(login).delete(logout),
        )
        .route("/web/invites/{token}", get(peek_invite))
        .route("/web/register", post(register))
        .route("/web/tokens", get(list_my_tokens).post(create_my_token))
        .route("/web/tokens/{token_id}", delete(revoke_my_token))
        .layer(DefaultBodyLimit::max(4096))
}

#[derive(Serialize)]
struct AuthConfigResponse {
    hosted_accounts: bool,
    allow_self_registration: bool,
}

async fn auth_config(State(state): State<AppState>) -> Json<AuthConfigResponse> {
    Json(AuthConfigResponse {
        hosted_accounts: state.hosted_auth.is_some(),
        allow_self_registration: state.hosted_auth.is_some()
            && state.config.allow_self_registration,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    id: String,
    password: Option<String>,
    token: Option<String>,
}

#[derive(Serialize)]
struct SessionResponse {
    id: String,
    role: Role,
    root: String,
    platform_role: PlatformRole,
}

impl From<WebAccess> for SessionResponse {
    fn from(access: WebAccess) -> Self {
        Self {
            id: access.id,
            role: access.role,
            root: access
                .root
                .map_or_else(String::new, |path| path.to_string()),
            platform_role: access.platform_role,
        }
    }
}

async fn current_session(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
) -> Json<SessionResponse> {
    Json(access.into())
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Login>, JsonRejection>,
) -> Result<Response, ApiError> {
    require_origin(&state.config, &headers)?;
    let Json(request) = body.map_err(|_| ApiError::invalid_web_login())?;
    let (secret, password_only) = match (
        request.password.map(Zeroizing::new),
        request.token.map(Zeroizing::new),
    ) {
        (Some(password), None) => (password, true),
        (None, Some(token)) => (token, false),
        _ => return Err(ApiError::invalid_web_login()),
    };

    let client_key = client_rate_limit_key(&headers);
    if let Some(retry_after) = state
        .login_rate_limiter
        .check_blocked(&request.id, &client_key)
    {
        return Err(ApiError::web_login_rate_limited(
            retry_after.as_secs().max(1),
        ));
    }

    if let Some(store) = state.hosted_auth.clone() {
        return hosted_login(&state, store, &headers, request.id, secret, &client_key).await;
    }

    let accounts = state.current_web_accounts().await;
    let id = request.id.clone();
    let access = if accounts.has_password_verifier() {
        let permit = state
            .login_rate_limiter
            .try_acquire_verification_permit()
            .ok_or_else(ApiError::web_login_busy)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            accounts.authenticate_login(&id, &secret, password_only)
        })
        .await
        .map_err(|err| ApiError::task_failure(&err))?
    } else {
        accounts.authenticate_login(&id, &secret, password_only)
    };

    let Some(access) = access else {
        state
            .login_rate_limiter
            .record_failure(&request.id, &client_key);
        return Err(ApiError::web_login_required());
    };
    state
        .login_rate_limiter
        .record_success(&request.id, &client_key);

    let token = state
        .web_sessions
        .issue(access.clone(), session_token(&state.config, &headers))
        .map_err(map_session_error)?;
    let cookie = session_cookie(&state.config, &token, SESSION_TTL.as_secs())?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(SessionResponse::from(access)),
    )
        .into_response())
}

async fn hosted_login(
    state: &AppState,
    store: std::sync::Arc<dyn crate::application::web_access::HostedAuthStore>,
    headers: &HeaderMap,
    account_id: String,
    secret: Zeroizing<String>,
    client_key: &str,
) -> Result<Response, ApiError> {
    let permit = state
        .login_rate_limiter
        .try_acquire_verification_permit()
        .ok_or_else(ApiError::web_login_busy)?;
    let store_auth = store.clone();
    let id_for_auth = account_id.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        store_auth.authenticate_password(&id_for_auth, &secret)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_hosted_auth)?;

    let access = match outcome {
        HostedAuthOutcome::Active(access) => {
            state
                .login_rate_limiter
                .record_success(&account_id, client_key);
            access
        }
        HostedAuthOutcome::PendingApproval | HostedAuthOutcome::Disabled => {
            return Err(ApiError::web_access_denied());
        }
        HostedAuthOutcome::InvalidCredentials => {
            state
                .login_rate_limiter
                .record_failure(&account_id, client_key);
            return Err(ApiError::web_login_required());
        }
    };

    let prev = session_token(&state.config, headers).map(|t| Zeroizing::new(t.to_owned()));
    let user_id = access.id.clone();
    let token = tokio::task::spawn_blocking(move || {
        store.issue_session(&user_id, prev.as_deref().map(String::as_str), SESSION_TTL)
    })
    .await
    .map_err(|err| ApiError::task_failure(&err))?
    .map_err(ApiError::from_hosted_auth)?;

    let cookie = session_cookie(&state.config, &token, SESSION_TTL.as_secs())?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(SessionResponse::from(access)),
    )
        .into_response())
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    require_origin(&state.config, &headers)?;
    if let Some(store) = state.hosted_auth.clone() {
        let token = session_token(&state.config, &headers).map(|t| Zeroizing::new(t.to_owned()));
        let expected = expected_account(&headers).map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            store.revoke_session(token.as_deref().map(String::as_str), expected.as_deref())
        })
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    } else {
        state
            .web_sessions
            .revoke(
                session_token(&state.config, &headers),
                expected_account(&headers),
            )
            .map_err(map_session_error)?;
    }
    let cookie = session_cookie(&state.config, "", 0)?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn peek_invite(
    State(state): State<AppState>,
    Path(raw_token): Path<String>,
) -> Result<Json<InvitePreview>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let token = Zeroizing::new(raw_token);
    let preview = tokio::task::spawn_blocking(move || store.peek_invite(&token))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(preview))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterBody {
    id: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    invite_token: Option<String>,
}

#[derive(Serialize)]
struct RegisterResponse {
    id: String,
    display_name: String,
    status: AccountStatus,
    role: Role,
    root: String,
}

async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<RegisterBody>, JsonRejection>,
) -> Result<(StatusCode, Json<RegisterResponse>), ApiError> {
    require_origin(&state.config, &headers)?;
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_registration_request())?;
    let password = Zeroizing::new(payload.password);

    if let Some(invite_token) = payload
        .invite_token
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        let req = RegisterWithInviteRequest {
            invite_token: Zeroizing::new(invite_token),
            user_id: payload.id,
            display_name: payload.display_name,
            password,
        };
        let organizer = state.vault_organizer.clone();
        let user = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let (user, auto_folder) = store
                .register_with_invite(&req)
                .map_err(ApiError::from_hosted_auth)?;
            if auto_folder {
                organizer
                    .ensure_user_folder(&user.id)
                    .map_err(ApiError::from_vault_op)?;
            }
            Ok(user)
        })
        .await
        .map_err(|err| ApiError::task_failure(&err))??;

        return Ok((
            StatusCode::CREATED,
            Json(RegisterResponse {
                id: user.id,
                display_name: user.display_name,
                status: user.status,
                role: user.doc_role,
                root: user.scope_root,
            }),
        ));
    }

    if !state.config.allow_self_registration {
        return Err(ApiError::web_access_denied());
    }

    let req = RegisterPendingRequest {
        user_id: payload.id,
        display_name: payload.display_name.unwrap_or_default(),
        password,
    };
    let user = tokio::task::spawn_blocking(move || store.register_pending_approval(&req))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;

    Ok((
        StatusCode::ACCEPTED,
        Json(RegisterResponse {
            id: user.id,
            display_name: user.display_name,
            status: user.status,
            role: user.doc_role,
            root: user.scope_root,
        }),
    ))
}

#[derive(Serialize)]
struct ApiTokenListResponse {
    tokens: Vec<ApiTokenRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateMyTokenBody {
    label: String,
    #[serde(default)]
    doc_role: Option<Role>,
    #[serde(default)]
    scope_root: Option<String>,
    #[serde(default)]
    expires_in_days: Option<u64>,
}

#[derive(Serialize)]
struct CreatedApiTokenResponse {
    token: ApiTokenRecord,
    raw_token: String,
}

async fn list_my_tokens(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
) -> Result<Json<ApiTokenListResponse>, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let user_id = access.id;
    let tokens = tokio::task::spawn_blocking(move || store.list_api_tokens(&user_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(Json(ApiTokenListResponse { tokens }))
}

async fn create_my_token(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    body: Result<Json<CreateMyTokenBody>, JsonRejection>,
) -> Result<(StatusCode, Json<CreatedApiTokenResponse>), ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let Json(payload) = body.map_err(|_| ApiError::invalid_admin_request())?;
    let default_root = access
        .root
        .as_ref()
        .map_or_else(String::new, ToString::to_string);
    let req = CreateApiTokenRequest {
        label: payload.label,
        doc_role: payload.doc_role.unwrap_or(access.role),
        scope_root: payload.scope_root.unwrap_or(default_root),
        expires_in_days: payload.expires_in_days,
    };
    let user_id = access.id;
    let created =
        tokio::task::spawn_blocking(move || store.create_api_token(&user_id, &user_id, &req))
            .await
            .map_err(|err| ApiError::task_failure(&err))?
            .map_err(ApiError::from_hosted_auth)?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedApiTokenResponse {
            token: created.record,
            raw_token: created.raw_token.as_str().to_owned(),
        }),
    ))
}

async fn revoke_my_token(
    AuthenticatedWebRequest(access): AuthenticatedWebRequest,
    State(state): State<AppState>,
    Path(token_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let store = state
        .hosted_auth
        .clone()
        .ok_or_else(ApiError::hosted_auth_unavailable)?;
    let user_id = access.id;
    tokio::task::spawn_blocking(move || store.revoke_api_token(&user_id, &user_id, &token_id))
        .await
        .map_err(|err| ApiError::task_failure(&err))?
        .map_err(ApiError::from_hosted_auth)?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) fn require_origin(config: &AppConfig, headers: &HeaderMap) -> Result<(), ApiError> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    if origins
        .next()
        .is_some_and(|origin| origin == config.trusted_origin.as_str())
        && origins.next().is_none()
    {
        Ok(())
    } else {
        Err(ApiError::web_access_denied())
    }
}

pub(super) fn check_optional_origin(
    config: &AppConfig,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    match origins.next() {
        None => Ok(()),
        Some(origin) if origin == config.trusted_origin.as_str() && origins.next().is_none() => {
            Ok(())
        }
        Some(_) => Err(ApiError::web_access_denied()),
    }
}

fn client_rate_limit_key(headers: &HeaderMap) -> String {
    if let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return forwarded.to_owned();
    }
    if let Some(real_ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return real_ip.to_owned();
    }
    "direct".to_owned()
}

fn expected_account(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(ACCOUNT_HEADER)
        .map(|header| header.to_str().unwrap_or_default())
}

fn map_session_error(error: SessionError) -> ApiError {
    match error {
        SessionError::Invalid => ApiError::web_login_required(),
        SessionError::Capacity => ApiError::web_session_capacity(),
        SessionError::Unavailable => ApiError::internal(),
    }
}

fn cookie_name(config: &AppConfig) -> &'static str {
    if config.secure_session_cookie() {
        "__Host-knowledgeos-web"
    } else {
        "knowledgeos-web"
    }
}

fn session_token<'a>(config: &AppConfig, headers: &'a HeaderMap) -> Option<&'a str> {
    let mut tokens = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .filter_map(|(name, value)| (name == cookie_name(config)).then_some(value));
    let token = tokens.next()?;
    if tokens.next().is_some() {
        return None;
    }
    Some(token)
}

fn session_cookie(config: &AppConfig, token: &str, max_age: u64) -> Result<HeaderValue, ApiError> {
    let secure = if config.secure_session_cookie() {
        "; Secure"
    } else {
        ""
    };
    let cookie = Zeroizing::new(format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
        cookie_name(config),
    ));
    let mut cookie = HeaderValue::from_str(&cookie).map_err(|_| ApiError::internal())?;
    cookie.set_sensitive(true);
    Ok(cookie)
}
