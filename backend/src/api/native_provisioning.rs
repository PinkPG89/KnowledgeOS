use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::{
    api::error::ApiError,
    application::key_lifecycle_service::KeyLifecycleServiceError,
    application::{
        key_provisioning_approval::KeyProvisioningAction,
        key_provisioning_challenge::KeyProvisioningChallengeError,
        local_session_handoff::AuthenticatedLocalSession,
    },
    bounded_blocking::BoundedBlockingError,
    domain::{key_lifecycle::KeyPurpose, knowledge_object::manifest::Timestamp},
    infrastructure::os_random_challenge_generator::OsRandomChallengeGeneratorError,
    infrastructure::{
        guarded_os_keyring_store::{GuardedOsKeyringStoreError, GuardedOsSecretStoreError},
        key_metadata_store::KeyMetadataStoreError,
        os_random_key_generator::OsRandomKeyGeneratorError,
    },
    native_key_lifecycle_runtime::NativeKeyLifecycleRuntimeError,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecuteProvisioningChallengeRequest {
    challenge_id: String,
    confirmation: String,
}

#[derive(Serialize)]
struct ExecuteProvisioningChallengeResponse {
    action: &'static str,
    purpose: KeyPurpose,
    key_id: crate::domain::knowledge_object::identity::KeyId,
    generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_key_id: Option<crate::domain::knowledge_object::identity::KeyId>,
    retirement_pending: bool,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/native/provisioning/challenges", post(issue_challenge))
        .route("/native/provisioning/execute", post(execute_challenge))
        .layer(DefaultBodyLimit::max(MAX_CHALLENGE_BODY_BYTES))
}

/// Challenge 확인과 실제 provision/rotate 작업을 한 authenticated request에서 연결합니다.
///
/// # Errors
///
/// session/challenge/confirmation/lifecycle 상태가 유효하지 않으면 approval을 재사용할 수 없게 소비하고
/// 구조화된 [`ApiError`]를 반환합니다.
pub async fn execute_challenge(
    session: AuthenticatedLocalSession,
    State(state): State<AppState>,
    payload: Result<Json<ExecuteProvisioningChallengeRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    let Json(payload) = payload.map_err(|_| ApiError::invalid_provisioning_execution_request())?;
    if !is_challenge_id(&payload.challenge_id) {
        return Err(ApiError::invalid_provisioning_execution_request());
    }
    let challenge_id = Zeroizing::new(payload.challenge_id);
    let confirmation = Zeroizing::new(payload.confirmation);
    let changed_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
        .map_err(|_| ApiError::key_operation_review_required())?;
    let approval = resources
        .runtime()
        .consume_challenge_for_session(session, &challenge_id, &confirmation, changed_at)
        .map_err(|error| map_challenge_consumption_error(&error))?;
    let completed = resources
        .key_lifecycle_runtime()
        .execute(approval, changed_at)
        .await
        .map_err(|error| map_lifecycle_error(&error))?;
    let status = if completed.retirement_pending() {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    let action = match completed.action() {
        KeyProvisioningAction::Provision => "provision",
        KeyProvisioningAction::Rotate => "rotate",
    };
    let mut response = (
        status,
        Json(ExecuteProvisioningChallengeResponse {
            action,
            purpose: completed.purpose(),
            key_id: completed.key_id(),
            generation: completed.generation(),
            previous_key_id: completed.previous_key_id(),
            retirement_pending: completed.retirement_pending(),
        }),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

fn is_challenge_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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

fn map_challenge_consumption_error(
    error: &NativeProvisioningRuntimeError<
        GuardedOsSecretStoreError,
        OsRandomChallengeGeneratorError,
    >,
) -> ApiError {
    match error {
        NativeProvisioningRuntimeError::SessionVaultMismatch => ApiError::invalid_local_session(),
        NativeProvisioningRuntimeError::Challenge(KeyProvisioningChallengeError::Confirmation(
            _,
        )) => ApiError::provisioning_confirmation_mismatch(),
        NativeProvisioningRuntimeError::Challenge(
            KeyProvisioningChallengeError::ChallengeUnavailable
            | KeyProvisioningChallengeError::ChallengeExpired,
        ) => ApiError::provisioning_challenge_not_active(),
        _ => {
            tracing::error!("native provisioning challenge consume failed");
            ApiError::provisioning_challenge_unavailable()
        }
    }
}

fn map_lifecycle_error(
    error: &NativeKeyLifecycleRuntimeError<
        OsRandomKeyGeneratorError,
        GuardedOsKeyringStoreError,
        KeyMetadataStoreError,
    >,
) -> ApiError {
    if matches!(
        error,
        NativeKeyLifecycleRuntimeError::Operation(BoundedBlockingError::Operation(
            KeyLifecycleServiceError::ActiveKeyAlreadyExists { .. }
                | KeyLifecycleServiceError::ActiveKeyMissing,
        ))
    ) {
        ApiError::key_lifecycle_conflict()
    } else {
        tracing::error!("native key operation requires lifecycle review");
        ApiError::key_operation_review_required()
    }
}
