use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    application::web_access::HostedAuthError,
    domain::path::PathError,
    infrastructure::{
        attachment::AttachmentReadError, markdown::MarkdownReadError,
        markdown_writer::MarkdownUpdateError, markdown_writer::MarkdownWriteError,
        object_storage::ObjectStorageError, search_index::SearchIndexError,
        sync_store::SyncStoreError, tree::TreeReadError, vault::VaultError,
        vault_ops::VaultOpError,
    },
};

/// 외부 클라이언트(프론트엔드 및 AI 어댑터)에 반환할 구조화된 HTTP 에러 응답 개체입니다.
///
/// ## 웹 API 에러 표준화 설계
/// - 단순히 HTTP 상태 코드만 돌려주는 대신, 기계가 즉각 분기 처리할 수 있는 고유 식별 코드(`code`)와
///   사람이 읽고 디버깅할 수 있는 에러 메시지(`message`), 그리고 구체적인 콘텍스트 정보(`details`)를
///   규격화된 JSON 데이터 포맷으로 전송합니다.
#[derive(Debug)]
pub struct ApiError {
    /// HTTP 응답 상태 코드 (예: 404, 403, 500 등)
    status: StatusCode,
    /// 에러 종류를 나타내는 기계 인식용 영문 식별 키 (예: `file_not_found`)
    code: &'static str,
    /// 에러 현상을 요약한 개발자 디버깅용 메시지
    message: &'static str,
    /// 상세 오류 위치나 수치 등을 담는 JSON 개체 (선택 사항)
    details: Option<Value>,
}

impl ApiError {
    /// 인프라 계층의 마크다운 읽기 과정(`MarkdownReadError`)에서 도출된 상세 실패 사유들을
    /// 클라이언트가 이해할 수 있는 알맞은 HTTP 상태 코드와 메시지로 맵핑 및 가공해 반환합니다.
    pub fn from_read(error: MarkdownReadError) -> Self {
        // Rust의 강력한 매칭 문법을 활용하여 하위 에러를 낱낱이 분해합니다.
        match error {
            // 저장소 권한 및 격리 문제인 경우 Vault용 매퍼로 이관
            MarkdownReadError::Vault(error) => Self::from_read_vault(error),
            // 파일이 유실되었을 때: 404 Not Found 리턴
            MarkdownReadError::NotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Markdown file was not found",
                Some(json!({ "path": path })),
            ),
            // 디렉터리 등 특수 파일 접근 시도 시: 422 Unprocessable Entity 리턴
            MarkdownReadError::NotRegularFile(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_regular_file",
                "Path does not reference a regular file",
                Some(json!({ "path": path })),
            ),
            // 설정된 용량 한도를 어겼을 때: 413 Payload Too Large 리턴
            MarkdownReadError::FileTooLarge {
                path,
                observed,
                maximum,
            } => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "Markdown file exceeds the configured size limit",
                Some(json!({
                    "path": path,
                    "observed_bytes": observed,
                    "maximum_bytes": maximum
                })),
            ),
            // UTF-8 포맷 위반 시: 422 Unprocessable Entity 리턴
            MarkdownReadError::InvalidUtf8(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_utf8",
                "Markdown file is not valid UTF-8",
                Some(json!({ "path": path })),
            ),
            // 읽는 중 연속된 내용 수정으로 스냅샷 취득이 깨졌을 때: 409 Conflict 리턴
            MarkdownReadError::ReadConflict => Self::new(
                StatusCode::CONFLICT,
                "read_conflict",
                "Markdown file changed repeatedly while being read",
                None,
            ),
            // 저수준 입출력 문제 발생 시: 서버 에러 로그를 기록하고, 민감 정보 노출을 피하기 위해 단순 500 에러 포맷 리턴
            MarkdownReadError::Io { path, source } => {
                tracing::error!(%path, %source, "Markdown read I/O failure");
                Self::internal()
            }
            // 메타데이터 획득 실패 시: 에러 로깅 후 500 에러 처리
            MarkdownReadError::Metadata(source) => {
                tracing::error!(%source, "Markdown metadata failure");
                Self::internal()
            }
        }
    }

    /// Markdown 생성 계층의 typed error를 공개 HTTP 오류 계약으로 변환합니다.
    pub fn from_write(error: MarkdownWriteError) -> Self {
        match error {
            MarkdownWriteError::Vault(error) => Self::from_write_vault(error),
            MarkdownWriteError::AlreadyExists(path) => Self::new(
                StatusCode::CONFLICT,
                "file_already_exists",
                "A file or directory already exists at the requested path",
                Some(json!({ "path": path })),
            ),
            MarkdownWriteError::FileTooLarge {
                path,
                observed,
                maximum,
            } => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "Markdown content exceeds the configured size limit",
                Some(json!({
                    "path": path,
                    "observed_bytes": observed,
                    "maximum_bytes": maximum
                })),
            ),
            MarkdownWriteError::Io { path, source } => {
                tracing::error!(%path, %source, "Markdown create I/O failure");
                Self::internal()
            }
            MarkdownWriteError::Metadata { path, source } => {
                tracing::error!(%path, %source, "Markdown create metadata failure");
                Self::internal()
            }
            MarkdownWriteError::LockPoisoned => {
                tracing::error!("Markdown create lock is poisoned");
                Self::internal()
            }
        }
    }

    pub fn from_update(error: MarkdownUpdateError) -> Self {
        match error {
            MarkdownUpdateError::Vault(error) => Self::from_read_vault(error),
            MarkdownUpdateError::NotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Markdown file was not found",
                Some(json!({ "path": path })),
            ),
            MarkdownUpdateError::NotRegularFile(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_regular_file",
                "Path does not reference a regular file",
                Some(json!({ "path": path })),
            ),
            MarkdownUpdateError::FileTooLarge {
                path,
                observed,
                maximum,
            } => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "Markdown content exceeds the configured size limit",
                Some(json!({
                    "path": path,
                    "observed_bytes": observed,
                    "maximum_bytes": maximum
                })),
            ),
            MarkdownUpdateError::InvalidUtf8(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_utf8",
                "Markdown file is not valid UTF-8",
                Some(json!({ "path": path })),
            ),
            MarkdownUpdateError::ReadConflict => Self::new(
                StatusCode::CONFLICT,
                "write_conflict",
                "Markdown file changed repeatedly while preparing the update",
                None,
            ),
            MarkdownUpdateError::HashConflict {
                path,
                expected: _,
                actual,
            } => Self::new(
                StatusCode::CONFLICT,
                "write_conflict",
                "Markdown file has changed since it was read",
                Some(json!({ "path": path, "current_hash": actual })),
            ),
            MarkdownUpdateError::Io { path, source } => {
                tracing::error!(%path, %source, "Markdown update I/O failure");
                Self::internal()
            }
            MarkdownUpdateError::Metadata { path, source } => {
                tracing::error!(%path, %source, "Markdown update metadata failure");
                Self::internal()
            }
            MarkdownUpdateError::LockPoisoned => {
                tracing::error!("Markdown update lock is poisoned");
                Self::internal()
            }
            MarkdownUpdateError::InvalidTarget => {
                tracing::error!("Markdown update target has no parent directory");
                Self::internal()
            }
        }
    }

    /// Lazy tree filesystem 오류를 공개 directory API 계약으로 변환합니다.
    pub fn from_tree(error: TreeReadError) -> Self {
        match error {
            TreeReadError::Vault(error) => Self::from_tree_vault(error),
            TreeReadError::NotFound(path) => Self::directory_not_found(&path),
            TreeReadError::NotDirectory(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_directory",
                "Path does not reference a directory",
                Some(json!({ "path": path })),
            ),
            TreeReadError::ReadDirectory { path, source }
            | TreeReadError::Metadata { path, source } => {
                tracing::error!(path = %path.display(), %source, "tree listing I/O failure");
                Self::internal()
            }
        }
    }

    #[must_use]
    pub fn invalid_base_hash() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_base_hash",
            "base_hash must use sha256 followed by 64 lowercase hexadecimal characters",
            None,
        )
    }

    pub fn invalid_request(error: &serde_json::Error) -> Self {
        tracing::debug!(%error, "invalid create-file JSON request");
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Request body must be valid JSON with path and content strings",
            None,
        )
    }

    pub fn request_too_large(error: &axum::Error, maximum: u64) -> Self {
        tracing::debug!(%error, "create-file request body could not be buffered");
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file_too_large",
            "Request body exceeds the accepted size limit",
            Some(json!({ "maximum_content_bytes": maximum })),
        )
    }

    /// 비동기 전용 스레드 풀(`spawn_blocking`) 내에서 스레드 조인 실패 등이 났을 때 처리하는 핸들러입니다.
    pub fn task_failure(error: &tokio::task::JoinError) -> Self {
        tracing::error!(%error, "blocking Markdown read task failed");
        Self::internal()
    }

    pub fn from_search(error: &SearchIndexError) -> Self {
        tracing::error!(%error, "search index query failed");
        Self::search_unavailable()
    }

    pub fn invalid_search_parameters(error: &axum::extract::rejection::QueryRejection) -> Self {
        tracing::debug!(%error, "invalid search query parameters");
        Self::invalid_search_query()
    }

    #[must_use]
    pub fn invalid_search_query() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_search_query",
            "Search query must contain between 1 and 512 UTF-8 bytes",
            None,
        )
    }

    #[must_use]
    pub fn invalid_search_limit() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_search_limit",
            "Search limit must be an integer between 1 and 100",
            None,
        )
    }

    #[must_use]
    pub fn search_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "search_unavailable",
            "Search index is unavailable",
            None,
        )
    }

    #[must_use]
    pub fn invalid_native_session_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_native_session_request",
            "Request body must contain one lowercase hexadecimal handoff",
            None,
        )
    }

    pub(crate) fn invalid_web_login() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_web_login",
            "Invalid web login request",
            None,
        )
    }

    pub(crate) fn web_login_required() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "web_login_required",
            "Sign in to KnowledgeOS",
            None,
        )
    }

    pub(crate) fn web_login_busy() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "web_login_busy",
            "Login verification is busy",
            None,
        )
    }

    pub(crate) fn web_login_rate_limited(retry_after_secs: u64) -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "web_login_rate_limited",
            "Too many failed login attempts; retry later",
            Some(json!({ "retry_after_secs": retry_after_secs })),
        )
    }

    pub(crate) fn hosted_auth_unavailable() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "hosted_accounts_disabled",
            "Hosted account management is not enabled on this server",
            None,
        )
    }

    pub(crate) fn invalid_registration_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_registration_request",
            "Registration payload is invalid",
            None,
        )
    }

    pub(crate) fn invalid_admin_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_admin_request",
            "Admin request payload or query parameter is invalid",
            None,
        )
    }

    pub(crate) fn from_hosted_auth(error: HostedAuthError) -> Self {
        match error {
            HostedAuthError::InvalidInput(reason) => Self::new(
                StatusCode::BAD_REQUEST,
                "invalid_hosted_account_input",
                reason,
                None,
            ),
            HostedAuthError::InvalidPassword => Self::new(
                StatusCode::BAD_REQUEST,
                "invalid_web_password",
                "Password must be at least 15 characters and at most 256 UTF-8 bytes on one line",
                None,
            ),
            HostedAuthError::AccountAlreadyExists => Self::new(
                StatusCode::CONFLICT,
                "account_already_exists",
                "An account with this ID already exists",
                None,
            ),
            HostedAuthError::InvalidInvite => Self::new(
                StatusCode::NOT_FOUND,
                "invalid_invite",
                "Invitation token is invalid, expired, revoked, or already consumed",
                None,
            ),
            HostedAuthError::UserNotFound => Self::new(
                StatusCode::NOT_FOUND,
                "user_not_found",
                "Target user account was not found",
                None,
            ),
            HostedAuthError::InviteNotFound => Self::new(
                StatusCode::NOT_FOUND,
                "invite_not_found",
                "Target invitation was not found or is no longer active",
                None,
            ),
            HostedAuthError::TokenNotFound => Self::new(
                StatusCode::NOT_FOUND,
                "api_token_not_found",
                "Target API token was not found or is already revoked",
                None,
            ),
            HostedAuthError::LastAdminProtected => Self::new(
                StatusCode::CONFLICT,
                "last_admin_protected",
                "Cannot disable or demote the last active ops_admin account",
                None,
            ),
            HostedAuthError::TokenExceedsUserScope => Self::new(
                StatusCode::FORBIDDEN,
                "token_exceeds_user_scope",
                "Scoped API token cannot exceed the owner account role or folder scope",
                None,
            ),
            HostedAuthError::InvalidSession => Self::web_login_required(),
            HostedAuthError::Unavailable => Self::internal(),
        }
    }

    pub(crate) fn web_access_denied() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "web_access_denied",
            "Access to this resource is denied",
            None,
        )
    }

    pub(crate) fn web_session_capacity() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "web_session_capacity",
            "Web session capacity is exhausted",
            None,
        )
    }

    #[must_use]
    pub fn native_origin_not_allowed() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "native_origin_not_allowed",
            "Request origin is not allowed for native session exchange",
            None,
        )
    }

    #[must_use]
    pub fn invalid_local_handoff() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_local_handoff",
            "Local session handoff is invalid or expired",
            None,
        )
    }

    #[must_use]
    pub fn native_session_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "native_session_unavailable",
            "Native session service is unavailable",
            None,
        )
    }

    #[must_use]
    pub fn invalid_local_session() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "invalid_local_session",
            "Local session is invalid or expired",
            None,
        )
    }

    #[must_use]
    pub fn invalid_provisioning_challenge_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_provisioning_challenge_request",
            "Provisioning action or key purpose is invalid",
            None,
        )
    }

    #[must_use]
    pub fn provisioning_challenge_capacity_reached() -> Self {
        Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "provisioning_challenge_capacity_reached",
            "Too many provisioning confirmations are pending",
            None,
        )
    }

    #[must_use]
    pub fn provisioning_challenge_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "provisioning_challenge_unavailable",
            "Provisioning confirmation service is unavailable",
            None,
        )
    }

    #[must_use]
    pub fn invalid_provisioning_execution_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_provisioning_execution_request",
            "Challenge ID and confirmation must use the required format",
            None,
        )
    }

    #[must_use]
    pub fn provisioning_confirmation_mismatch() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "provisioning_confirmation_mismatch",
            "Provisioning confirmation did not match",
            None,
        )
    }

    #[must_use]
    pub fn provisioning_challenge_not_active() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "provisioning_challenge_not_active",
            "Provisioning challenge is unavailable or expired",
            None,
        )
    }

    #[must_use]
    pub fn key_lifecycle_conflict() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "key_lifecycle_conflict",
            "Requested key operation conflicts with the active key state",
            None,
        )
    }

    #[must_use]
    pub fn key_operation_review_required() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "key_operation_review_required",
            "Key operation did not complete cleanly; inspect lifecycle state before retrying",
            None,
        )
    }

    #[must_use]
    pub fn key_operation_review_required_for(review_key_id: &str, stage: &'static str) -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "key_operation_review_required",
            "Key operation did not complete cleanly; inspect lifecycle state before retrying",
            Some(json!({
                "review_key_id": review_key_id,
                "stage": stage,
            })),
        )
    }

    #[must_use]
    pub fn key_lifecycle_status_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "key_lifecycle_status_unavailable",
            "Key lifecycle metadata status is unavailable",
            None,
        )
    }

    #[must_use]
    pub fn invalid_key_audit_parameters() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_key_audit_parameters",
            "Key operation audit cursor or limit is invalid",
            None,
        )
    }

    #[must_use]
    pub fn key_audit_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "key_audit_unavailable",
            "Key operation audit is unavailable",
            None,
        )
    }

    /// 첨부파일 판독 오류를 공개 HTTP 오류 계약으로 변환합니다.
    pub fn from_attachment_read(error: AttachmentReadError) -> Self {
        match error {
            AttachmentReadError::Vault(error) => Self::from_attachment_vault(error),
            AttachmentReadError::NotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Attachment file was not found",
                Some(json!({ "path": path })),
            ),
            AttachmentReadError::NotRegularFile(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_regular_file",
                "Path does not reference a regular file",
                Some(json!({ "path": path })),
            ),
            AttachmentReadError::FileTooLarge {
                path,
                observed,
                maximum,
            } => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "Attachment file exceeds the configured size limit",
                Some(json!({
                    "path": path,
                    "observed_bytes": observed,
                    "maximum_bytes": maximum
                })),
            ),
            AttachmentReadError::ReadConflict => Self::new(
                StatusCode::CONFLICT,
                "read_conflict",
                "Attachment file changed repeatedly while being read",
                None,
            ),
            AttachmentReadError::Io { path, source } => {
                tracing::error!(%path, %source, "attachment read I/O failure");
                Self::internal()
            }
            AttachmentReadError::Metadata(source) => {
                tracing::error!(%source, "attachment metadata failure");
                Self::internal()
            }
        }
    }

    pub fn from_vault_op(error: VaultOpError) -> Self {
        match error {
            VaultOpError::Vault(error) => Self::from_write_vault(error),
            VaultOpError::InvalidRequest(_) => Self::invalid_vault_op_request(),
            VaultOpError::NotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Target file or directory was not found",
                Some(json!({ "path": path })),
            ),
            VaultOpError::AlreadyExists(path) => Self::new(
                StatusCode::CONFLICT,
                "file_already_exists",
                "A file or directory already exists at the destination path",
                Some(json!({ "path": path })),
            ),
            VaultOpError::NotMarkdownFile(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_markdown_file",
                "Path must reference a lowercase .md file",
                Some(json!({ "path": path })),
            ),
            VaultOpError::Forbidden(_) => Self::web_access_denied(),
            VaultOpError::LockPoisoned => {
                tracing::error!("vault organizer lock is poisoned");
                Self::internal()
            }
            VaultOpError::Io { path, source } => {
                tracing::error!(%path, %source, "vault organizer I/O failure");
                Self::internal()
            }
        }
    }

    #[must_use]
    pub fn invalid_vault_op_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Request body is invalid for this vault operation",
            None,
        )
    }

    #[must_use]
    pub fn object_store_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "object_store_unavailable",
            "Object storage is not configured or unavailable",
            None,
        )
    }

    #[must_use]
    pub fn invalid_object_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_object_request",
            "Object request parameters or payload are invalid",
            None,
        )
    }

    pub fn from_object_storage(error: ObjectStorageError) -> Self {
        match error {
            ObjectStorageError::InvalidIdempotencyKey => Self::new(
                StatusCode::BAD_REQUEST,
                "invalid_idempotency_key",
                "Idempotency-Key must be 1 to 128 visible ASCII characters",
                None,
            ),
            ObjectStorageError::IdempotencyConflict => Self::new(
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "Idempotency-Key was already used with a different payload",
                None,
            ),
            ObjectStorageError::InvalidBaseManifestHash => Self::new(
                StatusCode::BAD_REQUEST,
                "invalid_base_manifest_hash",
                "base_manifest_hash must be a valid sha256 manifest digest",
                None,
            ),
            ObjectStorageError::Conflict {
                current_manifest_hash,
            } => Self::new(
                StatusCode::CONFLICT,
                "object_conflict",
                "Knowledge object changed before update",
                Some(json!({ "current_manifest_hash": current_manifest_hash })),
            ),
            ObjectStorageError::NotFound(id) => Self::new(
                StatusCode::NOT_FOUND,
                "object_not_found",
                "Knowledge object was not found",
                Some(json!({ "object_id": id.to_string() })),
            ),
            ObjectStorageError::BlobNotFound(id) => Self::new(
                StatusCode::NOT_FOUND,
                "blob_not_found",
                "Referenced object blob was not found",
                Some(json!({ "blob_id": id.to_string() })),
            ),
            ObjectStorageError::Forbidden => Self::web_access_denied(),
            ObjectStorageError::InvalidInk(err) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_ink_document",
                "Ink document payload failed strict contract validation",
                Some(json!({ "reason": err.to_string() })),
            ),
            ObjectStorageError::InvalidManifest(err) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_object_manifest",
                "Object metadata failed manifest validation",
                Some(json!({ "reason": err.to_string() })),
            ),
            other => {
                tracing::error!(error = %other, "object storage failure");
                Self::internal()
            }
        }
    }

    #[must_use]
    pub fn sync_store_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "sync_store_unavailable",
            "Sync store is not available",
            None,
        )
    }

    #[must_use]
    pub fn invalid_sync_request() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_sync_request",
            "Sync request parameters or payload are invalid",
            None,
        )
    }

    #[must_use]
    pub fn sync_device_unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "sync_device_unauthorized",
            "Valid active device credential is required",
            None,
        )
    }

    pub fn from_sync_store(error: SyncStoreError) -> Self {
        match error {
            SyncStoreError::UnauthorizedDevice => Self::sync_device_unauthorized(),
            SyncStoreError::Forbidden => Self::web_access_denied(),
            SyncStoreError::Domain(err) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_sync_request",
                "Sync path or identifier failed validation",
                Some(json!({ "reason": err.to_string() })),
            ),
            SyncStoreError::EntityNotFound(id) => Self::new(
                StatusCode::NOT_FOUND,
                "sync_entity_not_found",
                "Sync entity was not found",
                Some(json!({ "entity_id": id.to_string() })),
            ),
            SyncStoreError::BlobNotFound(id) => Self::new(
                StatusCode::NOT_FOUND,
                "sync_blob_not_found",
                "Referenced sync blob was not found",
                Some(json!({ "blob_id": id.to_string() })),
            ),
            SyncStoreError::IdempotencyConflict => Self::new(
                StatusCode::CONFLICT,
                "idempotency_conflict",
                "operation_id was already used with a different payload",
                None,
            ),
            SyncStoreError::Conflict(details) => Self::new(
                StatusCode::CONFLICT,
                "sync_conflict",
                "Sync operation conflicted with current server state",
                serde_json::to_value(details).ok(),
            ),
            SyncStoreError::ResnapshotRequired {
                expected_generation,
                current_generation,
            } => Self::new(
                StatusCode::CONFLICT,
                "resnapshot_required",
                "Server change log generation changed; resnapshot is required",
                Some(json!({
                    "expected_generation": expected_generation.to_string(),
                    "current_generation": current_generation.to_string(),
                })),
            ),
            SyncStoreError::PayloadTooLarge => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "Sync payload exceeds configured size limit",
                None,
            ),
            other => {
                tracing::error!(error = %other, "sync store failure");
                Self::internal()
            }
        }
    }

    /// 저장소 경계 관리(Vault) 에러를 수신하여 적절한 HTTP 코드로 분기합니다.
    fn from_read_vault(error: VaultError) -> Self {
        match error {
            // 경로 대상을 찾지 못함 -> 404
            VaultError::TargetNotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Markdown file was not found",
                Some(json!({ "path": path })),
            ),
            // 심볼릭 링크 등 불허된 대상 진입 시도 -> 403 Forbidden
            VaultError::SymlinkNotAllowed(path) => Self::new(
                StatusCode::FORBIDDEN,
                "path_not_allowed",
                "Path is not allowed by the active Vault policy",
                Some(json!({ "path": path })),
            ),
            // Vault 밖으로 탈출 시도 탐지 -> 경고 로깅을 남기고 403 Forbidden 리턴 (보안 침투 감시 목적)
            VaultError::OutsideVault(path) => {
                tracing::warn!(resolved_path = %path.display(), "Vault containment rejected a path");
                Self::new(
                    StatusCode::FORBIDDEN,
                    "path_not_allowed",
                    "Path is not allowed by the active Vault policy",
                    None,
                )
            }
            // 중간 계층에 디렉터리가 아닌 요소가 포함됨 -> 422
            VaultError::NonDirectoryAncestor(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_regular_file",
                "A path segment is not a directory",
                Some(json!({ "path": path })),
            ),
            // 나머지 알 수 없는 저수준 볼트/디스크 에러 -> 500 에러 처리
            other => {
                tracing::error!(error = %other, "Vault read failure");
                Self::internal()
            }
        }
    }

    fn from_attachment_vault(error: VaultError) -> Self {
        match error {
            VaultError::TargetNotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "file_not_found",
                "Attachment file was not found",
                Some(json!({ "path": path })),
            ),
            VaultError::SymlinkNotAllowed(path) => Self::new(
                StatusCode::FORBIDDEN,
                "path_not_allowed",
                "Path is not allowed by the active Vault policy",
                Some(json!({ "path": path })),
            ),
            VaultError::OutsideVault(path) => {
                tracing::warn!(resolved_path = %path.display(), "Vault containment rejected an attachment path");
                Self::new(
                    StatusCode::FORBIDDEN,
                    "path_not_allowed",
                    "Path is not allowed by the active Vault policy",
                    None,
                )
            }
            VaultError::NonDirectoryAncestor(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_regular_file",
                "A path segment is not a directory",
                Some(json!({ "path": path })),
            ),
            other => {
                tracing::error!(error = %other, "Vault attachment read failure");
                Self::internal()
            }
        }
    }

    fn from_write_vault(error: VaultError) -> Self {
        match error {
            VaultError::ParentNotFound(path) => Self::new(
                StatusCode::NOT_FOUND,
                "parent_not_found",
                "Parent directory was not found",
                Some(json!({ "path": path })),
            ),
            VaultError::NonDirectoryAncestor(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "parent_not_directory",
                "A parent path segment is not a directory",
                Some(json!({ "path": path })),
            ),
            VaultError::SymlinkNotAllowed(path) => Self::new(
                StatusCode::FORBIDDEN,
                "path_not_allowed",
                "Path is not allowed by the active Vault policy",
                Some(json!({ "path": path })),
            ),
            VaultError::OutsideVault(path) => {
                tracing::warn!(resolved_path = %path.display(), "Vault containment rejected a create path");
                Self::new(
                    StatusCode::FORBIDDEN,
                    "path_not_allowed",
                    "Path is not allowed by the active Vault policy",
                    None,
                )
            }
            other => {
                tracing::error!(error = %other, "Vault create failure");
                Self::internal()
            }
        }
    }

    fn from_tree_vault(error: VaultError) -> Self {
        match error {
            VaultError::TargetNotFound(path) => Self::directory_not_found(&path),
            VaultError::SymlinkNotAllowed(path) => Self::new(
                StatusCode::FORBIDDEN,
                "path_not_allowed",
                "Path is not allowed by the active Vault policy",
                Some(json!({ "path": path })),
            ),
            VaultError::OutsideVault(path) => {
                tracing::warn!(resolved_path = %path.display(), "Vault containment rejected a tree path");
                Self::new(
                    StatusCode::FORBIDDEN,
                    "path_not_allowed",
                    "Path is not allowed by the active Vault policy",
                    None,
                )
            }
            VaultError::NonDirectoryAncestor(path) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_directory",
                "A path segment is not a directory",
                Some(json!({ "path": path })),
            ),
            other => {
                tracing::error!(error = %other, "Vault tree failure");
                Self::internal()
            }
        }
    }

    fn directory_not_found(path: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "directory_not_found",
            "Directory was not found",
            Some(json!({ "path": path })),
        )
    }

    /// 신규 에러 객체를 규격대로 생성해 내는 생성 헬퍼 함수입니다.
    fn new(
        status: StatusCode,
        code: &'static str,
        message: &'static str,
        details: Option<Value>,
    ) -> Self {
        Self {
            status,
            code,
            message,
            details,
        }
    }

    /// 500 Internal Server Error(서버 내부 오류) 응답을 즉석 조립합니다.
    pub(crate) fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Internal server error",
            None,
        )
    }
}

/// 경로 관련 비즈니스 규칙 위반 에러(`PathError`)가 감지되었을 때,
/// 이 타입을 `ApiError`로 안전하고 편안하게 상향 자동 변환할 수 있도록 `From` 트레이트를 구현합니다.
impl From<PathError> for ApiError {
    fn from(error: PathError) -> Self {
        let path_error = error.to_string();
        // 특히 마크다운 확장자 미충족 이슈인 경우, 원인을 자세히 표출하며 422 상태코드로 유도합니다.
        if matches!(error, PathError::MarkdownExtensionRequired) {
            return Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "not_a_markdown_file",
                "Path must reference a lowercase .md file",
                Some(json!({ "reason": path_error })),
            );
        }
        if matches!(error, PathError::UnsupportedAttachmentExtension) {
            return Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unsupported_attachment_type",
                "Path must reference a supported image or PDF attachment",
                Some(json!({ "reason": path_error })),
            );
        }

        // 그 외의 일반 경로 오염 에러(Traversals 등) -> 400 Bad Request
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "Path is invalid",
            Some(json!({ "reason": path_error })),
        )
    }
}

/// Axum 웹 프레임워크가 핸들러 결과로 리턴된 `ApiError`를 보고
/// 자동으로 표준 HTTP 응답 구조로 인코딩할 수 있도록 `IntoResponse` 인터페이스를 제공합니다.
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        // 규격화된 봉투 구조체(`ErrorEnvelope`)에 에러 정보를 집어넣습니다.
        let body = ErrorEnvelope {
            error: ErrorBody {
                code: self.code,
                message: self.message,
                details: self.details,
            },
        };
        // 설정된 상태코드와 JSON 데이터 바디를 조립하여 최종 Axum Response로 격상시킵니다.
        (self.status, Json(body)).into_response()
    }
}

/// 외부 통신용 최상위 에러 응답 봉투(Envelope) 구조체입니다.
#[derive(Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

/// 실제 JSON 데이터 본문 형태의 구체적 에러 사양서 구조체입니다.
#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
    /// `details` 필드가 만약 비어 있으면(None), 클라이언트에 나가는 JSON 텍스트에서
    /// 아예 이 필드를 제외(`skip_serializing_if`)하여 바디를 깔끔하고 가볍게 조절합니다.
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Value>,
}
