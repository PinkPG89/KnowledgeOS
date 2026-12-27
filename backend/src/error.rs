use std::{io, net::AddrParseError, num::ParseIntError};

use thiserror::Error;

use crate::infrastructure::vault::VaultError;

/// 프로세스 시작 및 서버 실행 중에 발생하는 최상위 애플리케이션 오류입니다.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid socket address: {0}")]
    InvalidSocketAddress(#[from] AddrParseError),

    #[error("invalid Markdown size limit: {0}")]
    InvalidMaxMarkdownBytes(#[from] ParseIntError),

    #[error("Markdown size limit must be greater than zero")]
    ZeroMaxMarkdownBytes,

    #[error("invalid attachment size limit: {0}")]
    InvalidMaxAttachmentBytes(ParseIntError),

    #[error("attachment size limit must be greater than zero")]
    ZeroMaxAttachmentBytes,

    /// Non-loopback bind는 browser origin을 안전하게 추론할 수 없으므로 명시 설정이 필요합니다.
    #[error("KNOWLEDGEOS_TRUSTED_ORIGIN is required for non-loopback bind addresses")]
    TrustedOriginRequired,

    /// Trusted origin은 path 없는 exact HTTP(S) origin이어야 합니다.
    #[error("KNOWLEDGEOS_TRUSTED_ORIGIN must be an exact HTTP or HTTPS origin without a path")]
    InvalidTrustedOrigin,

    /// Network-exposed bind에서 session cookie를 평문 HTTP로 전달하지 않습니다.
    #[error(
        "non-loopback bind addresses require HTTPS or an explicit loopback HTTP trusted origin"
    )]
    InsecureTrustedOrigin,
    /// 로컬 동기화 제어 API(`/api/sync/v1/local/*`)는 루프백 바인딩에서만 활성화할 수 있습니다.
    #[error("KNOWLEDGEOS_ENABLE_LOCAL_SYNC_API requires a loopback bind address")]
    LocalSyncRequiresLoopback,
    #[error("KNOWLEDGEOS_WEB_ACCOUNTS_FILE could not be read or contains invalid accounts")]
    InvalidWebAccounts,
    #[error("hosted web account storage is unavailable or contains invalid accounts")]
    WebAccountStore,
    #[error("web password must be valid UTF-8, at least 15 characters and at most 256 bytes")]
    WebPassword,

    #[error("unsupported KnowledgeOS command")]
    UnsupportedCommand,

    /// Trusted local credential bootstrap의 platform 세부정보를 노출하지 않는 최상위 오류입니다.
    #[error("local provisioning credential bootstrap is unavailable")]
    LocalProvisioningBootstrapUnavailable,

    #[error("I/O operation failed: {0}")]
    Io(#[from] io::Error),

    #[error("invalid log filter: {0}")]
    InvalidLogFilter(#[from] tracing_subscriber::filter::ParseError),

    #[error("failed to initialize logging: {0}")]
    LoggingInitialization(String),

    #[error(transparent)]
    Vault(#[from] VaultError),
}
