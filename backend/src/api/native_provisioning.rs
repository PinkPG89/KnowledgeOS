use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    api::error::ApiError,
    application::{
        key_provisioning_approval::KeyProvisioningAction,
        key_provisioning_challenge::KeyProvisioningChallengeError,
        local_session_handoff::AuthenticatedLocalSession,
    },
    domain::{key_lifecycle::KeyPurpose, knowledge_object::manifest::Timestamp},
    infrastructure::os_random_challenge_generator::OsRandomChallengeGeneratorError,
    native_provisioning_runtime::NativeProvisioningRuntimeError,
    state::AppState,
};

const MAX_CHALLENGE_BODY_BYTES: usize = 256;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProvisioningActionDto {
    Provision,
    Rotate,
}

impl From<ProvisioningActionDto> for KeyProvisioningAction {
    fn from(value: ProvisioningActionDto) -> Self {
        match value {
            ProvisioningActionDto::Provision => Self::Provision,
            ProvisioningActionDto::Rotate => Self::Rotate,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueProvisioningChallengeRequest {
    action: ProvisioningActionDto,
    purpose: KeyPurpose,
}

#[derive(Serialize)]
struct IssueProvisioningChallengeResponse<'a> {
    challenge_id: &'a str,
    required_confirmation: &'a str,
    expires_at: Timestamp,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/native/provisioning/challenges", post(issue_challenge))
        .layer(DefaultBodyLimit::max(MAX_CHALLENGE_BODY_BYTES))
}

/// 유효한 native session에 active Vault key 작업 confirmation challenge를 발급합니다.
///
/// # Errors
///
/// session, JSON 또는 challenge registry가 유효하지 않으면 구조화된 [`ApiError`]를 반환합니다.
pub async fn issue_challenge(
    session: AuthenticatedLocalSession,
    State(state): State<AppState>,
    payload: Result<Json<IssueProvisioningChallengeRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    let Json(payload) = payload.map_err(|_| ApiError::invalid_provisioning_challenge_request())?;
    let issued_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
        .map_err(|_| ApiError::provisioning_challenge_unavailable())?;
    let challenge = resources
        .runtime()
        .issue_challenge_for_session(session, payload.action.into(), payload.purpose, issued_at)
        .map_err(|error| map_challenge_error(&error))?;
    let mut response = Json(IssueProvisioningChallengeResponse {
        challenge_id: challenge.id(),
        required_confirmation: challenge.required_confirmation(),
        expires_at: challenge.expires_at(),
    })
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

fn map_challenge_error(
    error: &NativeProvisioningRuntimeError<
        crate::infrastructure::guarded_os_keyring_store::GuardedOsSecretStoreError,
        OsRandomChallengeGeneratorError,
    >,
) -> ApiError {
    match error {
        NativeProvisioningRuntimeError::Challenge(
            KeyProvisioningChallengeError::CapacityReached,
        ) => ApiError::provisioning_challenge_capacity_reached(),
        NativeProvisioningRuntimeError::SessionVaultMismatch => ApiError::invalid_local_session(),
        _ => {
            tracing::error!("native provisioning challenge issue failed");
            ApiError::provisioning_challenge_unavailable()
        }
    }
}
