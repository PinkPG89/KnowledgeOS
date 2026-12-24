use std::{env, net::SocketAddr, path::PathBuf};

use crate::{application::web_access::WebAccounts, error::AppError};

/// 애플리케이션 시작 시 최초에 한 번 로드하고 검증을 거친 전역 설정 정보 구조체입니다.
///
/// ## 설정값 형식 변환(Type Validation)의 중요성
/// 환경 변수 문자열을 매 HTTP 요청마다 읽지 않고, 앱 시작 단계에서 타입 검증을 거쳐
/// `SocketAddr`, `PathBuf` 등 실제 필요한 타입으로 메모리에 보관합니다.
/// 이를 통해 잘못 구성된 인프라 및 환경 변수 설정을 실제 클라이언트 요청이 들어왔을 때가 아니라,
/// 서버 프로세스가 뜨는 시점(Bootstrap Phase)에 즉시 감지하여 Fail-Fast하게 처리할 수 있습니다.
///
/// `#[derive(Clone, Debug)]`는 컴파일러가 이 구조체에 대한 `Clone`(복제 가능) 기능과
/// `Debug`(디버깅을 위한 포맷 출력) 트레이트 구현체를 자동으로 작성하도록 유도하는 매크로입니다.
#[derive(Clone, Debug)]
pub struct AppConfig {
    /// 서버가 요청을 받기 위해 바인딩할 네트워크 소켓 주소 (IP + Port)
    pub bind_address: SocketAddr,
    /// 마크다운 문서들이 보관되는 단일 활성 Vault의 설정 경로
    pub knowledge_root: PathBuf,
    /// 검색 인덱스와 Vault 식별자, 키 작업 이력을 저장하는 Vault 외부 경로
    pub state_root: PathBuf,
    /// Knowledge Object의 immutable blob과 manifest를 저장하는 경로
    pub object_root: PathBuf,
    /// `PostgreSQL` Object 저장소 연결 문자열 (선택)
    pub postgres_url: Option<String>,
    /// 로깅 시스템(`tracing`)에서 적용할 로그 범위와 필터 옵션
    pub log_filter: String,
    /// API가 한 번에 읽을 수 있는 Markdown file의 최대 byte 수
    pub max_markdown_bytes: u64,
    /// API가 한 번에 읽을 수 있는 첨부파일의 최대 byte 수
    pub max_attachment_bytes: u64,
    /// 웹 세션과 Native 세션에 사용하는 브라우저 origin입니다.
    pub trusted_origin: String,
    pub web_accounts: WebAccounts,
    /// 데스크톱 내장 로컬 코어 전용 `/api/sync/v1/local/*` 제어 API 활성화 여부입니다.
    /// 원격/호스팅 서버에서는 기본 비활성화(`false`)이며 루프백 바인딩에서만 허용됩니다.
    pub enable_local_sync_api: bool,
    /// 호스팅 모드에서 초대 토큰 없는 가입 신청(`pending_approval`) 허용 여부입니다(기본 `false`).
    pub allow_self_registration: bool,
}

impl AppConfig {
    // 환경 변수가 지정되지 않았을 때 기본값으로 사용될 상수를 선언합니다.

    /// 기본 바인드 주소 (로컬 호스트의 3000번 포트)
    const DEFAULT_BIND_ADDRESS: &'static str = "127.0.0.1:3000";
    /// 기본 지식 저장소 경로 (현재 작업 디렉터리 상위의 knowledge 폴더)
    const DEFAULT_KNOWLEDGE_ROOT: &'static str = "../knowledge";
    /// 기본 application state 경로
    const DEFAULT_STATE_ROOT: &'static str = "../.knowledgeos";
    /// 기본 로깅 필터 (`knowledgeos_backend` 모듈의 로그 수준을 `info`로 제한)
    const DEFAULT_LOG_FILTER: &'static str = "knowledgeos_backend=info";
    /// 모바일 JSON 응답과 process memory를 제한하는 기본 Markdown 크기입니다.
    pub const DEFAULT_MAX_MARKDOWN_BYTES: u64 = 5 * 1024 * 1024;
    /// 첨부 이미지·PDF 읽기의 기본 최대 크기(25 MiB)입니다.
    pub const DEFAULT_MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;

    /// `KNOWLEDGEOS_` 접두사를 가지는 시스템 환경 변수에서 설정값을 읽어들이고,
    /// 알맞은 타입으로 변환 및 검증한 뒤 `AppConfig` 인스턴스를 생성해 반환합니다.
    ///
    /// # Errors
    ///
    /// 만약 환경 변수 `KNOWLEDGEOS_BIND_ADDRESS`에 저장된 문자열이 올바른 IP 주소 및 포트 형식(예: 127.0.0.1:3000)이
    /// 아닌 경우, 파싱에 실패하여 [`AppError::InvalidSocketAddress`] 에러를 반환합니다.
    pub fn from_env() -> Result<Self, AppError> {
        // KNOWLEDGEOS_BIND_ADDRESS 환경 변수를 조회하고, 없으면 기본 주소값을 사용합니다.
        // `.parse()?`를 호출하여 String을 SocketAddr 타입으로 변환합니다.
        // 변환 실패 시 `?` 연산자에 의해 이 함수는 즉시 에러를 호출자에게 던집니다.
        let bind_address: SocketAddr = env::var("KNOWLEDGEOS_BIND_ADDRESS")
            .unwrap_or_else(|_| Self::DEFAULT_BIND_ADDRESS.to_owned())
            .parse()?;

        // KNOWLEDGEOS_KNOWLEDGE_ROOT를 OS 경로 타입으로 변환하며, 없으면 기본 경로를 사용합니다.
        let knowledge_root = PathBuf::from(
            env::var("KNOWLEDGEOS_KNOWLEDGE_ROOT")
                .unwrap_or_else(|_| Self::DEFAULT_KNOWLEDGE_ROOT.to_owned()),
        );
        let state_root = PathBuf::from(
            env::var("KNOWLEDGEOS_STATE_ROOT")
                .unwrap_or_else(|_| Self::DEFAULT_STATE_ROOT.to_owned()),
        );
        let object_root = env::var_os("KNOWLEDGEOS_OBJECT_ROOT")
            .filter(|v| !v.is_empty())
            .map_or_else(|| state_root.join("object-store"), PathBuf::from);
        let postgres_url = env::var("KNOWLEDGEOS_POSTGRES_URL")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let max_markdown_value = env::var("KNOWLEDGEOS_MAX_MARKDOWN_BYTES").ok();
        let max_markdown_bytes = parse_max_markdown_bytes(max_markdown_value.as_deref())?;
        let max_attachment_value = env::var("KNOWLEDGEOS_MAX_ATTACHMENT_BYTES").ok();
        let max_attachment_bytes = parse_max_attachment_bytes(max_attachment_value.as_deref())?;
        let trusted_origin = match env::var("KNOWLEDGEOS_TRUSTED_ORIGIN") {
            Ok(value) => validate_trusted_origin(&value)?.to_owned(),
            Err(env::VarError::NotPresent) if bind_address.ip().is_loopback() => {
                format!("http://{bind_address}")
            }
            Err(env::VarError::NotPresent) => return Err(AppError::TrustedOriginRequired),
            Err(env::VarError::NotUnicode(_)) => return Err(AppError::InvalidTrustedOrigin),
        };
        validate_trusted_origin_for_bind(bind_address, &trusted_origin)?;
        let enable_local_sync_api = matches!(
            env::var("KNOWLEDGEOS_ENABLE_LOCAL_SYNC_API")
                .ok()
                .as_deref()
                .map(str::trim),
            Some("1" | "true" | "TRUE")
        );
        let allow_self_registration = matches!(
            env::var("KNOWLEDGEOS_ALLOW_SELF_REGISTRATION")
                .ok()
                .as_deref()
                .map(str::trim),
            Some("1" | "true" | "TRUE")
        );
        if enable_local_sync_api && !bind_address.ip().is_loopback() {
            return Err(AppError::LocalSyncRequiresLoopback);
        }
        let web_accounts = if let Some(path) = env::var_os("KNOWLEDGEOS_WEB_ACCOUNTS_FILE") {
            let source = std::fs::read(path).map_err(|_| AppError::InvalidWebAccounts)?;
            if !trusted_origin.starts_with("https://") && !is_loopback_http_origin(&trusted_origin)
            {
                return Err(AppError::InsecureTrustedOrigin);
            }
            WebAccounts::from_json(&source).map_err(|_| AppError::InvalidWebAccounts)?
        } else {
            WebAccounts::default()
        };

        // 생성된 값을 가진 설정 구조체를 감싸서 반환(Ok)합니다.
        Ok(Self {
            bind_address,
            knowledge_root,
            state_root,
            object_root,
            postgres_url,
            // KNOWLEDGEOS_LOG 환경 변수를 조회하여 로깅 범위 필터를 구성하며, 없을 시 기본 필터를 사용합니다.
            log_filter: env::var("KNOWLEDGEOS_LOG")
                .unwrap_or_else(|_| Self::DEFAULT_LOG_FILTER.to_owned()),
            max_markdown_bytes,
            max_attachment_bytes,
            trusted_origin,
            web_accounts,
            enable_local_sync_api,
            allow_self_registration,
        })
    }

    /// 단위 테스트나 통합 테스트에서 사용할 수 있도록 정적인 모의(Mock) 설정값을 간편하게 만듭니다.
    ///
    /// `#[must_use]`는 이 함수의 반환값을 변수에 대입하거나 사용하지 않고 무시할 때
    /// 컴파일러가 경고(Warning)를 내보내도록 하는 애트리뷰트입니다.
    #[must_use]
    pub fn for_test(knowledge_root: impl Into<PathBuf>) -> Self {
        let knowledge_root = knowledge_root.into();
        let state_root = knowledge_root.join(".knowledgeos");
        let object_root = state_root.join("object-store");
        Self {
            // 테스트 시에는 항상 고정된 로컬 IP `127.0.0.1:3000` 주소를 주입합니다.
            bind_address: SocketAddr::from(([127, 0, 0, 1], 3000)),
            // 테스트용 지식 저장소 루트 폴더를 "knowledge"로 지정합니다.
            knowledge_root,
            state_root,
            object_root,
            postgres_url: None,
            // 디버그 출력 로그 필터를 설정합니다.
            log_filter: Self::DEFAULT_LOG_FILTER.to_owned(),
            max_markdown_bytes: Self::DEFAULT_MAX_MARKDOWN_BYTES,
            max_attachment_bytes: Self::DEFAULT_MAX_ATTACHMENT_BYTES,
            trusted_origin: "http://127.0.0.1:3000".to_owned(),
            web_accounts: WebAccounts::default(),
            enable_local_sync_api: true,
            allow_self_registration: false,
        }
    }

    #[must_use]
    pub fn secure_session_cookie(&self) -> bool {
        self.trusted_origin.starts_with("https://")
    }
}

fn parse_max_markdown_bytes(value: Option<&str>) -> Result<u64, AppError> {
    let maximum = match value {
        Some(value) => value.parse()?,
        None => AppConfig::DEFAULT_MAX_MARKDOWN_BYTES,
    };
    if maximum == 0 {
        return Err(AppError::ZeroMaxMarkdownBytes);
    }
    Ok(maximum)
}

fn parse_max_attachment_bytes(value: Option<&str>) -> Result<u64, AppError> {
    let maximum = match value {
        Some(value) => value.parse().map_err(AppError::InvalidMaxAttachmentBytes)?,
        None => AppConfig::DEFAULT_MAX_ATTACHMENT_BYTES,
    };
    if maximum == 0 {
        return Err(AppError::ZeroMaxAttachmentBytes);
    }
    Ok(maximum)
}

fn validate_trusted_origin(value: &str) -> Result<&str, AppError> {
    if value.is_empty() || value.len() > 2048 || value.trim() != value {
        return Err(AppError::InvalidTrustedOrigin);
    }
    let authority = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"))
        .ok_or(AppError::InvalidTrustedOrigin)?;
    if authority.is_empty()
        || authority
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || authority.contains(['/', '?', '#', '@'])
    {
        return Err(AppError::InvalidTrustedOrigin);
    }
    Ok(value)
}

fn validate_trusted_origin_for_bind(
    bind_address: SocketAddr,
    trusted_origin: &str,
) -> Result<(), AppError> {
    if !bind_address.ip().is_loopback()
        && !trusted_origin.starts_with("https://")
        && !is_loopback_http_origin(trusted_origin)
    {
        return Err(AppError::InsecureTrustedOrigin);
    }
    Ok(())
}

fn is_loopback_http_origin(origin: &str) -> bool {
    let Some(authority) = origin.strip_prefix("http://") else {
        return false;
    };
    let host = if authority.starts_with('[') {
        let Some(end) = authority.find(']') else {
            return false;
        };
        let remainder = &authority[end + 1..];
        if !valid_optional_port(remainder) {
            return false;
        }
        &authority[..=end]
    } else {
        match authority.split_once(':') {
            Some((host, port))
                if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                host
            }
            Some(_) => return false,
            None => authority,
        }
    };
    matches!(host, "127.0.0.1" | "[::1]" | "localhost")
}

fn valid_optional_port(value: &str) -> bool {
    value.is_empty()
        || value
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::{
        AppConfig, parse_max_markdown_bytes, validate_trusted_origin,
        validate_trusted_origin_for_bind,
    };
    use crate::error::AppError;

    #[test]
    fn uses_five_mib_as_the_default_markdown_limit() {
        assert_eq!(
            parse_max_markdown_bytes(None).expect("default should be valid"),
            5 * 1024 * 1024
        );
        assert_eq!(AppConfig::DEFAULT_MAX_MARKDOWN_BYTES, 5 * 1024 * 1024);
    }

    #[test]
    fn accepts_a_positive_custom_markdown_limit() {
        assert_eq!(
            parse_max_markdown_bytes(Some("8192")).expect("positive limit should be valid"),
            8192
        );
    }

    #[test]
    fn rejects_zero_and_non_numeric_markdown_limits() {
        assert!(matches!(
            parse_max_markdown_bytes(Some("0")),
            Err(AppError::ZeroMaxMarkdownBytes)
        ));
        assert!(matches!(
            parse_max_markdown_bytes(Some("invalid")),
            Err(AppError::InvalidMaxMarkdownBytes(_))
        ));
    }

    #[test]
    fn trusted_origin_requires_exact_http_or_https_origin_without_path() {
        assert_eq!(
            validate_trusted_origin("https://knowledge.example:8443").expect("origin"),
            "https://knowledge.example:8443"
        );
        assert_eq!(
            validate_trusted_origin("http://127.0.0.1:3000").expect("origin"),
            "http://127.0.0.1:3000"
        );
        for invalid in [
            "",
            "127.0.0.1:3000",
            "ftp://example.test",
            "https://example.test/",
            "https://user@example.test",
            " https://example.test",
        ] {
            assert!(validate_trusted_origin(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn non_loopback_bind_requires_https_origin() {
        let loopback: SocketAddr = "127.0.0.1:3000".parse().expect("loopback");
        let network: SocketAddr = "0.0.0.0:3000".parse().expect("network");
        assert!(validate_trusted_origin_for_bind(loopback, "http://127.0.0.1:3000").is_ok());
        assert!(validate_trusted_origin_for_bind(network, "https://knowledge.example").is_ok());
        assert!(validate_trusted_origin_for_bind(network, "http://127.0.0.1:3030").is_ok());
        assert!(validate_trusted_origin_for_bind(network, "http://[::1]:3030").is_ok());
        assert!(validate_trusted_origin_for_bind(network, "http://localhost.evil:3030").is_err());
        assert!(validate_trusted_origin_for_bind(network, "http://[::1].evil:3030").is_err());
        assert!(validate_trusted_origin_for_bind(network, "http://knowledge.example").is_err());
    }
}
