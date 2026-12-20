use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::Deserialize;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::{
    api::error::ApiError,
    application::local_session_handoff::{
        AuthenticatedLocalSession, LocalSessionAuthenticationError, LocalSessionHandoffError,
    },
    domain::knowledge_object::manifest::Timestamp,
    infrastructure::os_random_challenge_generator::OsRandomChallengeGeneratorError,
    state::AppState,
};

pub const SESSION_COOKIE_NAME: &str = "knowledgeos_local_session";
const MAX_EXCHANGE_BODY_BYTES: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffExchangeRequest {
    handoff: String,
}

impl FromRequestParts<AppState> for AuthenticatedLocalSession {
    type Rejection = ApiError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let result = (|| {
            enforce_trusted_origin(state, &parts.headers)?;
            let resources = state
                .native_provisioning
                .as_ref()
                .ok_or_else(ApiError::native_session_unavailable)?;
            let secret = session_cookie_secret(&parts.headers)
                .ok_or_else(ApiError::invalid_local_session)?;
            let authenticated_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
                .map_err(|_| ApiError::native_session_unavailable())?;
            resources
                .session_gateway()
                .authenticate(secret, authenticated_at)
                .map_err(map_session_authentication_error)
        })();
        std::future::ready(result)
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/native/session/exchange", post(exchange_handoff))
        .layer(DefaultBodyLimit::max(MAX_EXCHANGE_BODY_BYTES))
}

/// Same-origin browser request가 one-time handoff를 `HttpOnly` session cookie로 교환합니다.
///
/// Session bearer는 response body에 포함하지 않습니다. Handoff와 임시 hex 문자열은 handler가
/// 소유하고 반환 전에 zeroize합니다.
///
/// # Errors
///
/// Origin, JSON, handoff가 유효하지 않거나 native session service가 unavailable이면 공개
/// [`ApiError`]로 fail-closed합니다.
pub async fn exchange_handoff(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<HandoffExchangeRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    enforce_trusted_origin(&state, &headers)?;
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    let Json(payload) = payload.map_err(|_| ApiError::invalid_native_session_request())?;
    let encoded_handoff = Zeroizing::new(payload.handoff);
    let handoff = decode_secret(&encoded_handoff).ok_or_else(ApiError::invalid_local_handoff)?;
    let exchanged_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
        .map_err(|_| ApiError::native_session_unavailable())?;
    let session = resources
        .session_gateway()
        .exchange(handoff, exchanged_at)
        .map_err(|error| map_exchange_error(&error))?;
    let session_max_age = resources.session_gateway().session_ttl().whole_seconds();

    let encoded_session = Zeroizing::new(hex::encode(session.secret()));
    let secure_attribute = if state.config.secure_session_cookie() {
        "; Secure"
    } else {
        ""
    };
    let cookie = Zeroizing::new(format!(
        "{SESSION_COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/api/native; Max-Age={}{}",
        encoded_session.as_str(),
        session_max_age,
        secure_attribute,
    ));
    let cookie_header =
        HeaderValue::from_str(&cookie).map_err(|_| ApiError::native_session_unavailable())?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie_header);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

pub(crate) fn enforce_trusted_origin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(ApiError::native_origin_not_allowed)?;
    if origin != state.config.trusted_origin {
        return Err(ApiError::native_origin_not_allowed());
    }
    Ok(())
}

fn session_cookie_secret(headers: &HeaderMap) -> Option<Zeroizing<[u8; 32]>> {
    let mut encoded = None;
    for header_value in headers.get_all(header::COOKIE) {
        let cookie_header = header_value.to_str().ok()?;
        for pair in cookie_header.split(';') {
            let (name, value) = pair.trim().split_once('=')?;
            if name == SESSION_COOKIE_NAME && encoded.replace(value).is_some() {
                return None;
            }
        }
    }
    decode_secret(encoded?)
}

fn decode_secret(encoded: &str) -> Option<Zeroizing<[u8; 32]>> {
    if encoded.len() != 64
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    let mut secret = Zeroizing::new([0_u8; 32]);
    hex::decode_to_slice(encoded, secret.as_mut()).ok()?;
    Some(secret)
}

fn map_exchange_error(
    error: &LocalSessionHandoffError<OsRandomChallengeGeneratorError>,
) -> ApiError {
    match error {
        LocalSessionHandoffError::HandoffUnavailable | LocalSessionHandoffError::HandoffExpired => {
            ApiError::invalid_local_handoff()
        }
        LocalSessionHandoffError::Generate(_)
        | LocalSessionHandoffError::ExpirationOverflow
        | LocalSessionHandoffError::StateUnavailable
        | LocalSessionHandoffError::HandoffCapacityReached
        | LocalSessionHandoffError::SessionCapacityReached
        | LocalSessionHandoffError::IdentifierCollision => {
            tracing::error!("native session exchange failed");
            ApiError::native_session_unavailable()
        }
    }
}

fn map_session_authentication_error(_error: LocalSessionAuthenticationError) -> ApiError {
    ApiError::invalid_local_session()
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderValue, header};

    use super::{SESSION_COOKIE_NAME, decode_secret, session_cookie_secret};

    #[test]
    fn accepts_only_exact_lowercase_32_byte_hex() {
        assert_eq!(
            &*decode_secret(&"ab".repeat(32)).expect("secret"),
            &[0xab; 32]
        );
        assert!(decode_secret(&"AB".repeat(32)).is_none());
        assert!(decode_secret(&"a".repeat(63)).is_none());
        assert!(decode_secret(&"g0".repeat(32)).is_none());
    }

    #[test]
    fn extracts_one_exact_session_cookie_and_rejects_duplicates() {
        let encoded = "ab".repeat(32);
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("theme=dark; {SESSION_COOKIE_NAME}={encoded}"))
                .expect("cookie"),
        );
        assert_eq!(
            &*session_cookie_secret(&headers).expect("session"),
            &[0xab; 32]
        );

        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "{SESSION_COOKIE_NAME}={encoded}; {SESSION_COOKIE_NAME}={encoded}"
            ))
            .expect("duplicate cookie"),
        );
        assert!(session_cookie_secret(&headers).is_none());
    }
}
