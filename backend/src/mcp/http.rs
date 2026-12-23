use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::{
    application::web_access::{WebAccess, WebAccounts},
    config::AppConfig,
    state::AppState,
};

use super::{
    handler::handle_message,
    protocol::{ERR_INVALID_REQUEST, ERR_PARSE_ERROR, JsonRpcResponse},
};

const ACCOUNT_HEADER: &str = "x-knowledgeos-account";

/// `POST /mcp` Streamable HTTP 엔드포인트 라우터를 생성합니다.
pub fn router() -> Router<AppState> {
    Router::new().route(
        "/mcp",
        post(handle_post).get(handle_get).delete(handle_delete),
    )
}

async fn handle_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [
            (header::ALLOW, HeaderValue::from_static("POST, DELETE")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        Json(json!({
            "error": "method_not_allowed",
            "message": "KnowledgeOS MCP Streamable HTTP endpoint accepts JSON-RPC over POST /mcp."
        })),
    )
        .into_response()
}

async fn handle_delete() -> Response {
    (
        StatusCode::NO_CONTENT,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
    )
        .into_response()
}

async fn handle_post(State(state): State<AppState>, headers: HeaderMap, body: Body) -> Response {
    if !validate_optional_origin(&state.config, &headers) {
        return forbidden_origin_response();
    }

    let accounts = state.current_web_accounts().await;
    let Some(access) = authenticate_bearer(&accounts, &headers) else {
        return unauthorized_response();
    };

    let body_limit = usize::try_from(state.config.max_markdown_bytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(6)
        .saturating_add(64 * 1024);

    let Ok(bytes) = to_bytes(body, body_limit).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(JsonRpcResponse::error(
                Value::Null,
                ERR_INVALID_REQUEST,
                "MCP request body exceeds maximum allowed size",
            )),
        )
            .into_response();
    };

    let Ok(payload) = serde_json::from_slice::<Value>(&bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(JsonRpcResponse::error(
                Value::Null,
                ERR_PARSE_ERROR,
                "malformed JSON payload",
            )),
        )
            .into_response();
    };

    if !payload.is_object() {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(JsonRpcResponse::error(
                Value::Null,
                ERR_INVALID_REQUEST,
                "MCP Streamable HTTP expects a single JSON-RPC 2.0 request object",
            )),
        )
            .into_response();
    }

    match handle_message(&state, &access, payload).await {
        Some(response) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(response),
        )
            .into_response(),
        None => (
            StatusCode::ACCEPTED,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        )
            .into_response(),
    }
}

/// 브라우저가 전송한 `Origin` 헤더가 있으면 `trusted_origin`과 정확히 일치해야 합니다.
/// 비-브라우저 MCP 클라이언트가 `Origin` 헤더를 생략한 경우는 허용합니다.
fn validate_optional_origin(config: &AppConfig, headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    match origins.next() {
        None => true,
        Some(origin) => origin == config.trusted_origin.as_str() && origins.next().is_none(),
    }
}

/// `Authorization: Bearer <account_id>:<login_token>` 또는
/// `Authorization: Bearer <login_token>` + `X-KnowledgeOS-Account: <account_id>`를 검증합니다.
fn authenticate_bearer(accounts: &WebAccounts, headers: &HeaderMap) -> Option<WebAccess> {
    let raw_auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let bearer = raw_auth
        .strip_prefix("Bearer ")
        .or_else(|| raw_auth.strip_prefix("bearer "))?
        .trim();
    if bearer.is_empty() {
        return None;
    }

    let (account_id, raw_token) = if let Some((id, token)) = bearer.split_once(':') {
        // X-KnowledgeOS-Account 헤더가 함께 전달된 경우 일치 여부를 검증합니다.
        if let Some(header_account) = headers.get(ACCOUNT_HEADER)
            && header_account.to_str().ok() != Some(id)
        {
            return None;
        }
        (id, token)
    } else {
        let id = headers.get(ACCOUNT_HEADER)?.to_str().ok()?;
        (id, bearer)
    };

    let secret = Zeroizing::new(raw_token.to_owned());
    accounts.authenticate_token(account_id, &secret)
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [
            (
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"knowledgeos-mcp\""),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        Json(json!({
            "error": "unauthorized",
            "message": "valid Bearer credential is required for /mcp"
        })),
    )
        .into_response()
}

fn forbidden_origin_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        Json(json!({
            "error": "forbidden_origin",
            "message": "Origin header does not match KNOWLEDGEOS_TRUSTED_ORIGIN"
        })),
    )
        .into_response()
}
