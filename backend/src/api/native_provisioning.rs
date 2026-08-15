use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::{
    api::error::ApiError,
    application::key_lifecycle_service::KeyLifecycleServiceError,
    application::{
        key_lifecycle_status::InterruptedOperationObservation,
        key_lifecycle_status::{KeyLifecycleReviewReason, KeyPurposeReadiness},
        key_operation_reconciliation::{
            KeyOperationReconciliationError, KeyReconciliationAction, KeyReconciliationOutcome,
            KeyReconciliationRequest, KeyReconciliationReviewReason, SecureKeyProbeResult,
        },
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

const MAX_NATIVE_OPERATION_BODY_BYTES: usize = 256;
const DEFAULT_AUDIT_PAGE_SIZE: usize = 50;
const MAX_AUDIT_PAGE_SIZE: usize = 100;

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

#[derive(Serialize)]
struct KeyLifecycleStatusResponse {
    vault_id: crate::domain::knowledge_object::identity::VaultId,
    review_required: bool,
    metadata_scope: &'static str,
    untracked_secure_keys_detectable: bool,
    purposes: Vec<KeyPurposeStatusResponse>,
    interrupted_operations: Vec<InterruptedOperationResponse>,
    recent_terminal_operations: Vec<TerminalOperationResponse>,
    secure_cleanup_required: bool,
}

#[derive(Serialize)]
struct TerminalOperationResponse {
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    purpose: KeyPurpose,
    action: &'static str,
    stage: &'static str,
    outcome: &'static str,
    updated_at: Timestamp,
    reconciliation_options: Vec<ReconciliationOptionResponse>,
}

#[derive(Serialize)]
struct KeyPurposeStatusResponse {
    purpose: KeyPurpose,
    readiness: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    active_key: Option<ActiveKeyStatusResponse>,
    review_items: Vec<KeyReviewItemResponse>,
    retiring_keys: Vec<crate::domain::knowledge_object::identity::KeyId>,
}

#[derive(Serialize)]
struct ActiveKeyStatusResponse {
    key_id: crate::domain::knowledge_object::identity::KeyId,
    generation: u64,
}

#[derive(Serialize)]
struct KeyReviewItemResponse {
    key_id: crate::domain::knowledge_object::identity::KeyId,
    state: crate::domain::key_lifecycle::KeyState,
    reason: &'static str,
}

#[derive(Serialize)]
struct InterruptedOperationResponse {
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    purpose: KeyPurpose,
    action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_key_id: Option<crate::domain::knowledge_object::identity::KeyId>,
    last_durable_stage: &'static str,
    observation: &'static str,
    started_at: Timestamp,
    updated_at: Timestamp,
    reconciliation_options: Vec<ReconciliationOptionResponse>,
}

#[derive(Serialize)]
struct ReconciliationOptionResponse {
    action: &'static str,
    required_confirmation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyAuditQuery {
    cursor: Option<String>,
    limit: Option<String>,
}

#[derive(Serialize)]
struct KeyAuditPageResponse {
    events: Vec<KeyAuditEventResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct KeyAuditEventResponse {
    sequence: u64,
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    purpose: KeyPurpose,
    action: &'static str,
    stage: &'static str,
    outcome: &'static str,
    origin: &'static str,
    occurred_at: Timestamp,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReconciliationActionDto {
    CompleteCommitted,
    Resume,
    Abandon,
    DeleteOrphan,
}

impl From<ReconciliationActionDto> for KeyReconciliationAction {
    fn from(value: ReconciliationActionDto) -> Self {
        match value {
            ReconciliationActionDto::CompleteCommitted => Self::CompleteCommitted,
            ReconciliationActionDto::Resume => Self::Resume,
            ReconciliationActionDto::Abandon => Self::Abandon,
            ReconciliationActionDto::DeleteOrphan => Self::DeleteOrphan,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileKeyOperationRequest {
    action: ReconciliationActionDto,
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    confirmation: String,
}

#[derive(Serialize)]
struct ReconcileKeyOperationResponse {
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    observation: &'static str,
    secure_key: &'static str,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_reason: Option<&'static str>,
    previous_key_moved_to_retiring: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_outcome: Option<&'static str>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/native/provisioning/challenges", post(issue_challenge))
        .route("/native/provisioning/execute", post(execute_challenge))
        .route("/native/provisioning/reconcile", post(reconcile_operation))
        .route("/native/provisioning/audit", get(key_operation_audit))
        .route("/native/provisioning/status", get(lifecycle_status))
        .layer(DefaultBodyLimit::max(MAX_NATIVE_OPERATION_BODY_BYTES))
}

/// Active Vault의 immutable terminal key-operation audit event를 반환합니다.
///
/// # Errors
///
/// Session/query가 유효하지 않거나 durable audit snapshot을 읽을 수 없으면 구조화된 오류를 반환합니다.
pub async fn key_operation_audit(
    session: AuthenticatedLocalSession,
    State(state): State<AppState>,
    raw: Result<Query<KeyAuditQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    if session.vault_id() != resources.vault_id() {
        return Err(ApiError::invalid_local_session());
    }
    let Query(raw) = raw.map_err(|_| ApiError::invalid_key_audit_parameters())?;
    let cursor = raw
        .cursor
        .map(|value| {
            value
                .parse::<u64>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(ApiError::invalid_key_audit_parameters)
        })
        .transpose()?;
    let limit = raw
        .limit
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|_| ApiError::invalid_key_audit_parameters())
        })
        .transpose()?
        .unwrap_or(DEFAULT_AUDIT_PAGE_SIZE);
    if !(1..=MAX_AUDIT_PAGE_SIZE).contains(&limit) {
        return Err(ApiError::invalid_key_audit_parameters());
    }
    let page = resources
        .key_lifecycle_runtime()
        .terminal_audit_page(resources.vault_id(), cursor, limit)
        .await
        .map_err(|_| ApiError::key_audit_unavailable())?;
    let mut response = Json(KeyAuditPageResponse {
        events: page
            .events()
            .iter()
            .map(|event| KeyAuditEventResponse {
                sequence: event.sequence(),
                target_key_id: event.target_key_id(),
                purpose: event.purpose(),
                action: action_name(event.action()),
                stage: event.stage().as_str(),
                outcome: event.outcome().as_str(),
                origin: event.origin().as_str(),
                occurred_at: event.occurred_at(),
            })
            .collect(),
        next_cursor: page.next_cursor().map(|cursor| cursor.to_string()),
    })
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

/// Active Vault의 non-secret key metadata readiness를 반환합니다.
///
/// Secure store를 열거하지 않으므로 credential prompt나 key material 접근을 발생시키지 않습니다.
///
/// # Errors
///
/// session Vault가 다르거나 metadata snapshot이 손상·unavailable이면 partial status를 반환하지 않습니다.
pub async fn lifecycle_status(
    session: AuthenticatedLocalSession,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    if session.vault_id() != resources.vault_id() {
        return Err(ApiError::invalid_local_session());
    }
    let status = resources
        .key_lifecycle_runtime()
        .status(resources.vault_id())
        .await
        .map_err(|_| ApiError::key_lifecycle_status_unavailable())?;
    let purposes = status
        .purposes()
        .iter()
        .map(|purpose| KeyPurposeStatusResponse {
            purpose: purpose.purpose(),
            readiness: readiness_name(purpose.readiness()),
            active_key: purpose
                .active_pointer()
                .map(|pointer| ActiveKeyStatusResponse {
                    key_id: pointer.key_id(),
                    generation: pointer.generation(),
                }),
            review_items: purpose
                .review_items()
                .iter()
                .map(|item| KeyReviewItemResponse {
                    key_id: item.key_id(),
                    state: item.state(),
                    reason: review_reason_name(item.reason()),
                })
                .collect(),
            retiring_keys: purpose.retiring_keys().to_vec(),
        })
        .collect();
    let mut response = Json(KeyLifecycleStatusResponse {
        vault_id: status.vault_id(),
        review_required: status.review_required(),
        metadata_scope: "tracked_metadata_only",
        untracked_secure_keys_detectable: false,
        purposes,
        interrupted_operations: status
            .interrupted_operations()
            .iter()
            .map(|operation| InterruptedOperationResponse {
                target_key_id: operation.target_key_id(),
                purpose: operation.purpose(),
                action: action_name(operation.action()),
                previous_key_id: operation.previous_key_id(),
                last_durable_stage: operation.last_durable_stage().as_str(),
                observation: operation_observation_name(operation.observation()),
                started_at: operation.started_at(),
                updated_at: operation.updated_at(),
                reconciliation_options: reconciliation_options(
                    status.vault_id(),
                    operation.target_key_id(),
                    operation.observation(),
                ),
            })
            .collect(),
        recent_terminal_operations: status
            .recent_terminal_operations()
            .iter()
            .filter_map(|operation| {
                operation
                    .outcome()
                    .map(|outcome| TerminalOperationResponse {
                        target_key_id: operation.target_key_id(),
                        purpose: operation.purpose(),
                        action: action_name(operation.action()),
                        stage: operation.stage().as_str(),
                        outcome: outcome.as_str(),
                        updated_at: operation.updated_at(),
                        reconciliation_options: terminal_reconciliation_options(
                            status.vault_id(),
                            operation.target_key_id(),
                            outcome,
                        ),
                    })
            })
            .collect(),
        secure_cleanup_required: status.secure_cleanup_required(),
    })
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

/// Exact confirmation을 소비해 대상 key 하나만 probe하고 committed operation만 마감합니다.
///
/// # Errors
///
/// Session/confirmation이 유효하지 않거나 probe/repository 검증이 실패하면 mutation 없이
/// 구조화된 오류를 반환합니다.
pub async fn reconcile_operation(
    session: AuthenticatedLocalSession,
    State(state): State<AppState>,
    payload: Result<Json<ReconcileKeyOperationRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let resources = state
        .native_provisioning
        .as_ref()
        .ok_or_else(ApiError::native_session_unavailable)?;
    if session.vault_id() != resources.vault_id() {
        return Err(ApiError::invalid_local_session());
    }
    let Json(payload) = payload.map_err(|_| ApiError::invalid_provisioning_execution_request())?;
    let action = KeyReconciliationAction::from(payload.action);
    let request = reconciliation_request(action, resources.vault_id(), payload.target_key_id);
    let confirmation = Zeroizing::new(payload.confirmation);
    let approval = request
        .confirm(&confirmation)
        .map_err(|_| ApiError::provisioning_confirmation_mismatch())?;
    let changed_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
        .map_err(|_| ApiError::key_operation_review_required())?;
    if action == KeyReconciliationAction::DeleteOrphan {
        let report = resources
            .key_lifecycle_runtime()
            .cleanup_orphan(approval, changed_at)
            .await
            .map_err(|error| map_reconciliation_error(&error))?;
        return Ok(orphan_cleanup_response(report));
    }
    let report = resources
        .key_lifecycle_runtime()
        .reconcile(approval, changed_at)
        .await
        .map_err(|error| map_reconciliation_error(&error))?;
    let (
        status,
        outcome,
        review_reason,
        previous_key_moved_to_retiring,
        generation,
        terminal_outcome,
    ) = match report.outcome() {
        KeyReconciliationOutcome::CommittedOperationCompleted {
            previous_key_moved_to_retiring,
        } => (
            StatusCode::OK,
            "committed_operation_completed",
            None,
            previous_key_moved_to_retiring,
            None,
            Some("succeeded"),
        ),
        KeyReconciliationOutcome::UnpublishedOperationResumed {
            generation,
            previous_key_moved_to_retiring,
        } => (
            StatusCode::OK,
            "unpublished_operation_resumed",
            None,
            previous_key_moved_to_retiring,
            Some(generation),
            Some("succeeded"),
        ),
        KeyReconciliationOutcome::OperationAbandoned { outcome } => (
            StatusCode::OK,
            "operation_abandoned",
            None,
            false,
            None,
            Some(outcome.as_str()),
        ),
        KeyReconciliationOutcome::ReviewRequired(reason) => (
            StatusCode::ACCEPTED,
            "review_required",
            Some(reconciliation_review_reason_name(reason)),
            false,
            None,
            None,
        ),
    };
    let mut response = (
        status,
        Json(ReconcileKeyOperationResponse {
            target_key_id: report.target_key_id(),
            observation: operation_observation_name(report.observation()),
            secure_key: secure_key_probe_name(report.secure_key()),
            outcome,
            review_reason,
            previous_key_moved_to_retiring,
            generation,
            terminal_outcome,
        }),
    )
        .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    Ok(response)
}

fn orphan_cleanup_response(
    report: crate::application::key_operation_reconciliation::OrphanKeyCleanupReport,
) -> Response {
    let mut response = Json(ReconcileKeyOperationResponse {
        target_key_id: report.target_key_id(),
        observation: "abandoned_orphan",
        secure_key: "missing",
        outcome: "orphan_key_cleaned",
        review_reason: None,
        previous_key_moved_to_retiring: false,
        generation: None,
        terminal_outcome: Some("abandoned_cleaned"),
    })
    .into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    response
}

fn map_reconciliation_error(
    error: &crate::native_key_lifecycle_runtime::NativeKeyLifecycleRuntimeError<
        OsRandomKeyGeneratorError,
        GuardedOsKeyringStoreError,
        KeyMetadataStoreError,
    >,
) -> ApiError {
    if matches!(
        error,
        NativeKeyLifecycleRuntimeError::Reconciliation(BoundedBlockingError::Operation(
            KeyOperationReconciliationError::OperationNotFound(_)
                | KeyOperationReconciliationError::OrphanCleanupNotAllowed(_)
        ))
    ) {
        ApiError::key_lifecycle_conflict()
    } else {
        tracing::error!("native key reconciliation requires review");
        ApiError::key_operation_review_required()
    }
}

fn terminal_reconciliation_options(
    vault_id: crate::domain::knowledge_object::identity::VaultId,
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    outcome: crate::application::key_operation_journal::KeyOperationOutcome,
) -> Vec<ReconciliationOptionResponse> {
    if outcome != crate::application::key_operation_journal::KeyOperationOutcome::AbandonedPresent {
        return Vec::new();
    }
    let request = KeyReconciliationRequest::delete_orphan(vault_id, target_key_id);
    vec![ReconciliationOptionResponse {
        action: reconciliation_action_name(KeyReconciliationAction::DeleteOrphan),
        required_confirmation: request.required_confirmation(),
    }]
}

fn reconciliation_options(
    vault_id: crate::domain::knowledge_object::identity::VaultId,
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
    observation: InterruptedOperationObservation,
) -> Vec<ReconciliationOptionResponse> {
    let actions: &[KeyReconciliationAction] = match observation {
        InterruptedOperationObservation::CommittedNeedsJournalRepair => {
            &[KeyReconciliationAction::CompleteCommitted]
        }
        InterruptedOperationObservation::PublishIncomplete => &[KeyReconciliationAction::Resume],
        InterruptedOperationObservation::SecureStateUnknown => &[
            KeyReconciliationAction::Resume,
            KeyReconciliationAction::Abandon,
        ],
    };
    actions
        .iter()
        .map(|action| {
            let request = reconciliation_request(*action, vault_id, target_key_id);
            ReconciliationOptionResponse {
                action: reconciliation_action_name(*action),
                required_confirmation: request.required_confirmation(),
            }
        })
        .collect()
}

const fn reconciliation_request(
    action: KeyReconciliationAction,
    vault_id: crate::domain::knowledge_object::identity::VaultId,
    target_key_id: crate::domain::knowledge_object::identity::KeyId,
) -> KeyReconciliationRequest {
    match action {
        KeyReconciliationAction::CompleteCommitted => {
            KeyReconciliationRequest::complete_committed(vault_id, target_key_id)
        }
        KeyReconciliationAction::Resume => {
            KeyReconciliationRequest::resume(vault_id, target_key_id)
        }
        KeyReconciliationAction::Abandon => {
            KeyReconciliationRequest::abandon(vault_id, target_key_id)
        }
        KeyReconciliationAction::DeleteOrphan => {
            KeyReconciliationRequest::delete_orphan(vault_id, target_key_id)
        }
    }
}

const fn reconciliation_action_name(action: KeyReconciliationAction) -> &'static str {
    match action {
        KeyReconciliationAction::CompleteCommitted => "complete_committed",
        KeyReconciliationAction::Resume => "resume",
        KeyReconciliationAction::Abandon => "abandon",
        KeyReconciliationAction::DeleteOrphan => "delete_orphan",
    }
}

const fn secure_key_probe_name(result: SecureKeyProbeResult) -> &'static str {
    match result {
        SecureKeyProbeResult::Present => "present",
        SecureKeyProbeResult::Missing => "missing",
    }
}

const fn reconciliation_review_reason_name(reason: KeyReconciliationReviewReason) -> &'static str {
    match reason {
        KeyReconciliationReviewReason::SecureKeyMissing => "secure_key_missing",
        KeyReconciliationReviewReason::RequestedActionNotAllowed => "requested_action_not_allowed",
    }
}

const fn action_name(action: KeyProvisioningAction) -> &'static str {
    match action {
        KeyProvisioningAction::Provision => "provision",
        KeyProvisioningAction::Rotate => "rotate",
    }
}

const fn operation_observation_name(observation: InterruptedOperationObservation) -> &'static str {
    match observation {
        InterruptedOperationObservation::SecureStateUnknown => "secure_state_unknown",
        InterruptedOperationObservation::PublishIncomplete => "publish_incomplete",
        InterruptedOperationObservation::CommittedNeedsJournalRepair => {
            "committed_needs_journal_repair"
        }
    }
}

const fn readiness_name(readiness: KeyPurposeReadiness) -> &'static str {
    match readiness {
        KeyPurposeReadiness::Uninitialized => "uninitialized",
        KeyPurposeReadiness::Ready => "ready",
        KeyPurposeReadiness::ReviewRequired => "review_required",
    }
}

const fn review_reason_name(reason: KeyLifecycleReviewReason) -> &'static str {
    match reason {
        KeyLifecycleReviewReason::PublishIncomplete => "publish_incomplete",
        KeyLifecycleReviewReason::RetirementTransitionIncomplete => {
            "retirement_transition_incomplete"
        }
        KeyLifecycleReviewReason::KeyLost => "key_lost",
    }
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
    let action = action_name(completed.action());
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
    } else if let Some((key_id, stage)) = review_key(error) {
        tracing::error!(stage, "native key operation requires lifecycle review");
        ApiError::key_operation_review_required_for(&key_id.to_string(), stage)
    } else {
        tracing::error!("native key operation requires lifecycle review");
        ApiError::key_operation_review_required()
    }
}

fn review_key(
    error: &NativeKeyLifecycleRuntimeError<
        OsRandomKeyGeneratorError,
        GuardedOsKeyringStoreError,
        KeyMetadataStoreError,
    >,
) -> Option<(
    crate::domain::knowledge_object::identity::KeyId,
    &'static str,
)> {
    let NativeKeyLifecycleRuntimeError::Operation(BoundedBlockingError::Operation(error)) = error
    else {
        return None;
    };
    match error {
        KeyLifecycleServiceError::SecureCreate { key_id, .. } => Some((*key_id, "secure_create")),
        KeyLifecycleServiceError::SecureReadBack { key_id, .. } => {
            Some((*key_id, "secure_read_back"))
        }
        KeyLifecycleServiceError::SecureReadBackMismatch(key_id) => {
            Some((*key_id, "secure_read_back_mismatch"))
        }
        KeyLifecycleServiceError::MetadataInsert { key_id, .. } => {
            Some((*key_id, "metadata_insert"))
        }
        KeyLifecycleServiceError::Publish { key_id, .. } => Some((*key_id, "active_publish")),
        KeyLifecycleServiceError::ActiveMetadataMissing(key_id) => {
            Some((*key_id, "active_metadata_read"))
        }
        KeyLifecycleServiceError::JournalAdvance { key_id, stage, .. } => {
            Some((*key_id, journal_stage_name(*stage)))
        }
        KeyLifecycleServiceError::Generate(_)
        | KeyLifecycleServiceError::ApprovalActionMismatch { .. }
        | KeyLifecycleServiceError::ActiveKeyAlreadyExists { .. }
        | KeyLifecycleServiceError::ActiveKeyMissing
        | KeyLifecycleServiceError::RepositoryRead(_)
        | KeyLifecycleServiceError::JournalBegin { .. }
        | KeyLifecycleServiceError::RotationCommitted { .. } => None,
    }
}

const fn journal_stage_name(
    stage: crate::application::key_operation_journal::KeyOperationStage,
) -> &'static str {
    match stage {
        crate::application::key_operation_journal::KeyOperationStage::Planned => "journal_planned",
        crate::application::key_operation_journal::KeyOperationStage::SecureCreated => {
            "journal_secure_created"
        }
        crate::application::key_operation_journal::KeyOperationStage::Verified => {
            "journal_verified"
        }
        crate::application::key_operation_journal::KeyOperationStage::MetadataInserted => {
            "journal_metadata_inserted"
        }
        crate::application::key_operation_journal::KeyOperationStage::ActivePublished => {
            "journal_active_published"
        }
        crate::application::key_operation_journal::KeyOperationStage::Completed => {
            "journal_completed"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_challenge_id, reconciliation_options, review_key, terminal_reconciliation_options,
    };
    use crate::{
        application::{
            key_lifecycle_service::KeyLifecycleServiceError,
            key_lifecycle_status::InterruptedOperationObservation,
            key_operation_journal::KeyOperationOutcome,
        },
        bounded_blocking::BoundedBlockingError,
        domain::knowledge_object::identity::{KeyId, VaultId},
        infrastructure::{
            guarded_os_keyring_store::GuardedOsKeyringStoreError,
            key_metadata_store::KeyMetadataStoreError,
            os_random_key_generator::OsRandomKeyGeneratorError,
        },
        native_key_lifecycle_runtime::NativeKeyLifecycleRuntimeError,
    };

    #[test]
    fn validates_canonical_challenge_ids_and_preserves_review_key_stage() {
        assert!(is_challenge_id(&"ab".repeat(32)));
        assert!(!is_challenge_id(&"AB".repeat(32)));
        assert!(!is_challenge_id("short"));

        let key_id = KeyId::generate();
        let error: NativeKeyLifecycleRuntimeError<
            OsRandomKeyGeneratorError,
            GuardedOsKeyringStoreError,
            KeyMetadataStoreError,
        > = NativeKeyLifecycleRuntimeError::Operation(BoundedBlockingError::Operation(
            KeyLifecycleServiceError::MetadataInsert {
                key_id,
                source: KeyMetadataStoreError::LifecycleLockPoisoned,
            },
        ));
        assert_eq!(review_key(&error), Some((key_id, "metadata_insert")));
    }

    #[test]
    fn exposes_only_observation_appropriate_reconciliation_actions() {
        let vault_id = VaultId::generate();
        let key_id = KeyId::generate();
        let unknown = reconciliation_options(
            vault_id,
            key_id,
            InterruptedOperationObservation::SecureStateUnknown,
        );
        assert_eq!(
            unknown
                .iter()
                .map(|option| option.action)
                .collect::<Vec<_>>(),
            ["resume", "abandon"]
        );
        assert!(unknown[0].required_confirmation.starts_with("RESUME "));
        assert!(unknown[1].required_confirmation.starts_with("ABANDON "));

        let committed = reconciliation_options(
            vault_id,
            key_id,
            InterruptedOperationObservation::CommittedNeedsJournalRepair,
        );
        assert_eq!(committed.len(), 1);
        assert_eq!(committed[0].action, "complete_committed");
        assert!(committed[0].required_confirmation.starts_with("RECONCILE "));

        let cleanup = terminal_reconciliation_options(
            vault_id,
            key_id,
            KeyOperationOutcome::AbandonedPresent,
        );
        assert_eq!(cleanup.len(), 1);
        assert_eq!(cleanup[0].action, "delete_orphan");
        assert!(
            cleanup[0]
                .required_confirmation
                .starts_with("DELETE-ORPHAN ")
        );
        assert!(
            terminal_reconciliation_options(
                vault_id,
                key_id,
                KeyOperationOutcome::AbandonedCleaned,
            )
            .is_empty()
        );
    }
}
