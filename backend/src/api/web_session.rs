use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

use crate::{
    application::web_access::{Role, SESSION_TTL, SessionError, WebAccess},
    config::AppConfig,
    state::AppState,
};

use super::error::ApiError;

const ACCOUNT_HEADER: &str = "x-knowledgeos-account";
static LOGIN_PERMITS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

pub(super) struct AuthenticatedWebRequest(pub(super) WebAccess);

impl FromRequestParts<AppState> for AuthenticatedWebRequest {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let token = session_token(&state.config, &parts.headers)
            .ok_or_else(ApiError::web_login_required)?;
        let session_access = state
            .web_sessions
            .resolve(token, expected_account(&parts.headers))
            .map_err(map_session_error)?;
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            require_origin(&state.config, &parts.headers)?;
        }
        let accounts = state.current_web_accounts().await;
        let live_access = accounts
            .resolve_access(&session_access.id)
            .ok_or_else(ApiError::web_login_required)?;
        Ok(Self(live_access))
    }
}

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/web/session",
            get(current_session).post(login).delete(logout),
        )
        .layer(DefaultBodyLimit::max(2048))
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
}

impl From<WebAccess> for SessionResponse {
    fn from(access: WebAccess) -> Self {
        Self {
            id: access.id,
            role: access.role,
            root: access
                .root
                .map_or_else(String::new, |path| path.to_string()),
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
    let accounts = state.current_web_accounts().await;
    let id = request.id;
    let access = if accounts.has_password_verifier() {
        let permit = Arc::clone(&LOGIN_PERMITS)
            .try_acquire_owned()
            .map_err(|_| ApiError::web_login_busy())?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            accounts.authenticate_login(&id, &secret, password_only)
        })
        .await
        .map_err(|err| ApiError::task_failure(&err))?
    } else {
        accounts.authenticate_login(&id, &secret, password_only)
    }
    .ok_or_else(ApiError::web_login_required)?;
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

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    require_origin(&state.config, &headers)?;
    state
        .web_sessions
        .revoke(
            session_token(&state.config, &headers),
            expected_account(&headers),
        )
        .map_err(map_session_error)?;
    let cookie = session_cookie(&state.config, "", 0)?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

fn require_origin(config: &AppConfig, headers: &HeaderMap) -> Result<(), ApiError> {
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
