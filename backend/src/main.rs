use std::{
    env,
    ffi::OsString,
    io::{self, Read},
    sync::Arc,
};

use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;
use zeroize::Zeroizing;

use knowledgeos_backend::{
    application::web_access::{Role, WebAccess},
    build_router_from_state,
    config::AppConfig,
    domain::path::CanonicalPath,
    error::AppError,
    infrastructure::{vault::VaultRoot, web_account_pg},
    mcp,
    native_provisioning::NativeProvisioningResources,
    state::AppState,
};

const BOOTSTRAP_LOCAL_AUTH_COMMAND: &str = "bootstrap-local-auth";
const MCP_STDIO_COMMAND: &str = "mcp-stdio";
const MCP_STDIO_FLAG: &str = "--mcp-stdio";
const SET_WEB_ACCOUNT_COMMAND: &str = "set-web-account";

#[derive(Clone, Debug, Eq, PartialEq)]
enum RunMode {
    Serve,
    BootstrapLocalAuth,
    SetWebAccount {
        id: String,
        role: String,
        root: String,
        is_admin: bool,
    },
    McpStdio {
        role: Role,
        root: Option<CanonicalPath>,
    },
}

/// `KnowledgeOS` 백엔드 서버의 메인 진입점(Entry Point)입니다.
///
/// `#[tokio::main]` 매크로는 Rust의 표준 비동기 런타임인 `tokio`를 활성화하여
/// 비동기 함수인 `async fn main()`을 실행할 수 있도록 변환해 줍니다.
/// 이 함수는 에러 발생 시 `Result` 타입의 에러(`AppError`)를 반환합니다.
#[tokio::main]
#[allow(clippy::too_many_lines)]
async fn main() -> Result<(), AppError> {
    let run_mode = parse_run_mode(env::args_os().skip(1))?;
    if let RunMode::SetWebAccount {
        id,
        role,
        root,
        is_admin,
    } = run_mode
    {
        return tokio::task::spawn_blocking(move || {
            let mut bytes = Zeroizing::new(Vec::new());
            io::stdin().take(259).read_to_end(&mut bytes)?;
            let raw = std::str::from_utf8(&bytes).map_err(|_| AppError::WebPassword)?;
            let password = raw
                .strip_suffix("\r\n")
                .or_else(|| raw.strip_suffix('\n'))
                .unwrap_or(raw);
            web_account_pg::set_web_account(&id, &role, &root, password, is_admin)
        })
        .await
        .map_err(|_| AppError::WebAccountStore)?;
    }
    // 1. 환경 변수로부터 서버 설정을 읽어옵니다. (기본값 설정 제공)
    // `?` 연산자는 에러 발생 시 즉시 에러를 반환(early return)하는 Rust의 문법입니다.
    let config = AppConfig::from_env()?;

    // 2. 디버깅 및 분석용 로깅(Tracing) 시스템을 초기화합니다.
    //    MCP stdio 모드에서는 stdout이 JSON-RPC 전용 채널이므로 로그를 반드시 stderr로 보냅니다.
    match &run_mode {
        RunMode::McpStdio { .. } => init_tracing_stderr(&config.log_filter)?,
        RunMode::Serve | RunMode::BootstrapLocalAuth => init_tracing(&config.log_filter)?,
        RunMode::SetWebAccount { .. } => unreachable!(),
    }

    if run_mode == RunMode::BootstrapLocalAuth {
        return bootstrap_local_auth(&config).await;
    }

    if let RunMode::McpStdio { role, root } = run_mode {
        let state = AppState::initialize(config)?;
        let access = WebAccess::new("local-stdio".to_owned(), role, root);
        mcp::stdio::run_stdio(&state, &access).await?;
        return Ok(());
    }

    // 3. 네트워크 소켓을 열기 전에 단일 활성 Vault의 존재와 접근 가능성을 먼저 검증합니다.
    let _ = VaultRoot::open(&config.knowledge_root)?;

    // 4. 지정된 IP 주소와 포트(예: 127.0.0.1:3000 또는 127.0.0.1:0)로 TCP 리스너를 결합합니다.
    let listener = TcpListener::bind(config.bind_address).await?;
    let local_address = listener.local_addr()?;

    // OS가 할당한 임시 루프백 포트(0)를 사용할 때 자동 생성된 trusted_origin을 실제 포트와 일치시킵니다.
    let mut config = config;
    resolve_ephemeral_loopback_origin(&mut config, local_address);
    let allow_hosted_accounts = config.secure_session_cookie();
    let hosted_auth = tokio::task::spawn_blocking(move || {
        web_account_pg::PgAuthStore::from_env(allow_hosted_accounts)
    })
    .await
    .map_err(|_| AppError::WebAccountStore)??;

    // 5. HTTP/IPC가 공유할 애플리케이션 상태를 조립합니다.
    let mut state = AppState::initialize(config)?;
    if let Some(pg_auth) = hosted_auth {
        state = state.with_hosted_auth(Arc::new(pg_auth));
    }

    #[cfg(unix)]
    let local_session_ipc = state
        .native_provisioning
        .as_ref()
        .and_then(|resources| match resources.bind_local_session_ipc() {
            Ok(server) => Some(server),
            Err(error) => {
                tracing::error!(%error, "native session IPC unavailable; disabling native provisioning");
                None
            }
        });
    #[cfg(unix)]
    if local_session_ipc.is_none() {
        state.native_provisioning = None;
    }
    #[cfg(not(unix))]
    if state.native_provisioning.take().is_some() {
        tracing::warn!(
            "native session transport is unavailable on this platform; disabling native provisioning"
        );
    }

    let application = build_router_from_state(state);

    // 6. 서버가 정상적으로 시작되었음을 로그(INFO 레벨)로 남깁니다.
    // 데스크톱 독립 실행 부모 프로세스는 이 JSON 이벤트의 `address`로 실제 바인딩 포트를 읽습니다.
    info!(address = %local_address, "KnowledgeOS backend started");

    let exit_on_stdin_eof =
        env::var("KNOWLEDGEOS_EXIT_ON_STDIN_EOF").is_ok_and(|value| value == "1");
    let (shutdown_sender, shutdown_receiver) = tokio::sync::watch::channel(false);
    let signal_sender = shutdown_sender.clone();
    let signal_task = tokio::spawn(async move {
        shutdown_signal(exit_on_stdin_eof).await;
        let _ = signal_sender.send(true);
    });

    #[cfg(unix)]
    let ipc_task = local_session_ipc.map(|server| {
        let receiver = shutdown_receiver.clone();
        tokio::spawn(async move {
            if let Err(error) = server.run_until_shutdown(receiver).await {
                tracing::error!(%error, "native session IPC stopped");
            }
        })
    });

    // 7. Axum 웹 프레임워크를 사용해 HTTP 서버를 구동(Serve)합니다.
    let http_result = axum::serve(listener, application)
        .with_graceful_shutdown(wait_for_shutdown(shutdown_receiver))
        .await;
    let _ = shutdown_sender.send(true);

    #[cfg(unix)]
    if let Some(task) = ipc_task
        && let Err(error) = task.await
    {
        tracing::error!(%error, "native session IPC task failed");
    }
    signal_task.abort();
    http_result?;

    // 에러 없이 정상 실행 및 종료되었음을 반환합니다.
    Ok(())
}

async fn wait_for_shutdown(mut receiver: tokio::sync::watch::Receiver<bool>) {
    while !*receiver.borrow() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

fn parse_run_mode(arguments: impl IntoIterator<Item = OsString>) -> Result<RunMode, AppError> {
    let mut arguments = arguments.into_iter();
    match arguments.next() {
        None => Ok(RunMode::Serve),
        Some(command) if command == BOOTSTRAP_LOCAL_AUTH_COMMAND => {
            if arguments.next().is_some() {
                return Err(AppError::UnsupportedCommand);
            }
            Ok(RunMode::BootstrapLocalAuth)
        }
        Some(command) if command == MCP_STDIO_COMMAND || command == MCP_STDIO_FLAG => {
            parse_mcp_stdio_args(arguments)
        }
        Some(command) if command == SET_WEB_ACCOUNT_COMMAND => {
            let mut is_admin = false;
            let mut positional = Vec::new();
            for arg in arguments {
                let text = arg
                    .into_string()
                    .map_err(|_| AppError::UnsupportedCommand)?;
                if text == "--admin" {
                    if is_admin {
                        return Err(AppError::UnsupportedCommand);
                    }
                    is_admin = true;
                } else {
                    positional.push(text);
                }
            }
            let [id, role, root]: [String; 3] = positional
                .try_into()
                .map_err(|_| AppError::UnsupportedCommand)?;
            Ok(RunMode::SetWebAccount {
                id,
                role,
                root,
                is_admin,
            })
        }
        _ => Err(AppError::UnsupportedCommand),
    }
}

fn parse_mcp_stdio_args(
    mut arguments: impl Iterator<Item = OsString>,
) -> Result<RunMode, AppError> {
    let mut role = match env::var("KNOWLEDGEOS_MCP_STDIO_ROLE") {
        Ok(raw) if !raw.trim().is_empty() => parse_role(raw.trim())?,
        _ => Role::Editor,
    };
    let mut root = match env::var("KNOWLEDGEOS_MCP_STDIO_ROOT") {
        Ok(raw) if !raw.trim().is_empty() => {
            Some(CanonicalPath::parse(raw.trim()).map_err(|_| AppError::UnsupportedCommand)?)
        }
        _ => None,
    };

    while let Some(arg) = arguments.next() {
        let flag = arg.to_str().ok_or(AppError::UnsupportedCommand)?;
        match flag {
            "--role" => {
                let value = arguments
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .ok_or(AppError::UnsupportedCommand)?;
                role = parse_role(value.trim())?;
            }
            "--root" => {
                let value = arguments
                    .next()
                    .and_then(|v| v.into_string().ok())
                    .ok_or(AppError::UnsupportedCommand)?;
                let trimmed = value.trim();
                root = if trimmed.is_empty() {
                    None
                } else {
                    Some(CanonicalPath::parse(trimmed).map_err(|_| AppError::UnsupportedCommand)?)
                };
            }
            _ => return Err(AppError::UnsupportedCommand),
        }
    }

    Ok(RunMode::McpStdio { role, root })
}

fn parse_role(raw: &str) -> Result<Role, AppError> {
    match raw {
        "reader" => Ok(Role::Reader),
        "editor" => Ok(Role::Editor),
        _ => Err(AppError::UnsupportedCommand),
    }
}

/// Active Vault의 local provisioning credential을 create-only로 준비합니다.
///
/// Token은 return value, stdout, tracing field 또는 process argument로 전달하지 않습니다.
async fn bootstrap_local_auth(config: &AppConfig) -> Result<(), AppError> {
    let vault = VaultRoot::open(&config.knowledge_root)?;
    let resources = NativeProvisioningResources::prepare(&config.state_root, &vault)
        .map_err(|_| AppError::LocalProvisioningBootstrapUnavailable)?;
    let receipt = resources
        .trusted_bootstrap()
        .ensure_initialized()
        .await
        .map_err(|_| AppError::LocalProvisioningBootstrapUnavailable)?;
    info!(
        vault_id = %receipt.vault_id(),
        "local provisioning credential initialized without secret output"
    );
    Ok(())
}

/// `tracing` 라이브러리를 통해 출력되는 로그 이벤트를 JSON 포맷으로 표준 출력(stdout)에 기록합니다.
///
/// * `log_filter`: 로그 출력 수준을 제어하는 필터 정보 (예: "info", "debug")
///
/// 이 JSON 형식의 로그는 향후 컨테이너 환경(Docker), 중앙 로그 수집기(Loki),
/// 혹은 분산 추적 시스템(OpenTelemetry) 등으로 전달 및 수집하기 용이합니다.
fn init_tracing(log_filter: &str) -> Result<(), AppError> {
    // 로그 수준을 판별하기 위한 필터 규칙을 파싱합니다.
    let filter = EnvFilter::try_new(log_filter)?;

    // 콘솔(stdout) 포맷을 설정합니다.
    // `.json()` 체이닝을 통해 사람이 읽기 쉬운 텍스트가 아닌 JSON 포맷의 구조화된 로그를 생성합니다.
    // `.try_init()`을 통해 로깅 시스템을 가동하며, 실패 시 에러를 AppError 형태로 변환해 반환합니다.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .json()
        .try_init()
        .map_err(|error| AppError::LoggingInitialization(error.to_string()))?;

    Ok(())
}

fn init_tracing_stderr(log_filter: &str) -> Result<(), AppError> {
    let filter = EnvFilter::try_new(log_filter)?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .json()
        .try_init()
        .map_err(|error| AppError::LoggingInitialization(error.to_string()))?;

    Ok(())
}

fn resolve_ephemeral_loopback_origin(config: &mut AppConfig, bound: std::net::SocketAddr) {
    let default_zero_origin = format!("http://{}", config.bind_address);
    if config.bind_address.port() == 0
        && bound.ip().is_loopback()
        && config.trusted_origin == default_zero_origin
    {
        config.bind_address = bound;
        config.trusted_origin = format!("http://{bound}");
    }
}

async fn wait_for_stdin_eof() {
    let _ = tokio::task::spawn_blocking(|| {
        use std::io::Read;
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0_u8; 64];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
}

/// 프로그램 종료 신호(SIGINT, SIGTERM 또는 독립 실행 부모 파이프 EOF)가 감지될 때까지 대기합니다.
async fn shutdown_signal(exit_on_stdin_eof: bool) {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to install Ctrl+C handler");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};

        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => tracing::error!(%error, "failed to install SIGTERM handler"),
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    let stdin_eof = async {
        if exit_on_stdin_eof {
            wait_for_stdin_eof().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
        () = stdin_eof => {}
    }

    info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, net::SocketAddr};

    use knowledgeos_backend::{
        application::web_access::Role, config::AppConfig, domain::path::CanonicalPath,
    };

    use super::{RunMode, parse_run_mode, resolve_ephemeral_loopback_origin};

    #[test]
    fn defaults_to_server_and_accepts_bootstrap_and_mcp_stdio_commands() {
        assert_eq!(parse_run_mode([]).expect("serve"), RunMode::Serve);
        assert_eq!(
            parse_run_mode([OsString::from("bootstrap-local-auth")]).expect("bootstrap"),
            RunMode::BootstrapLocalAuth
        );
        assert_eq!(
            parse_run_mode([OsString::from("mcp-stdio")]).expect("mcp-stdio default"),
            RunMode::McpStdio {
                role: Role::Editor,
                root: None,
            }
        );
        assert_eq!(
            parse_run_mode([
                OsString::from("--mcp-stdio"),
                OsString::from("--role"),
                OsString::from("reader"),
                OsString::from("--root"),
                OsString::from("team/notes"),
            ])
            .expect("mcp-stdio reader scoped"),
            RunMode::McpStdio {
                role: Role::Reader,
                root: Some(CanonicalPath::parse("team/notes").expect("root")),
            }
        );
        assert_eq!(
            parse_run_mode([
                OsString::from("set-web-account"),
                OsString::from("--admin"),
                OsString::from("ops"),
                OsString::from("editor"),
                OsString::from(""),
            ])
            .expect("set-web-account admin"),
            RunMode::SetWebAccount {
                id: "ops".into(),
                role: "editor".into(),
                root: String::new(),
                is_admin: true,
            }
        );
        assert_eq!(
            parse_run_mode([
                OsString::from("set-web-account"),
                OsString::from("alice"),
                OsString::from("reader"),
                OsString::from("users/alice"),
            ])
            .expect("set-web-account user"),
            RunMode::SetWebAccount {
                id: "alice".into(),
                role: "reader".into(),
                root: "users/alice".into(),
                is_admin: false,
            }
        );
        assert!(parse_run_mode([OsString::from("unknown")]).is_err());
        assert!(
            parse_run_mode([
                OsString::from("mcp-stdio"),
                OsString::from("--role"),
                OsString::from("admin"),
            ])
            .is_err()
        );
        assert!(
            parse_run_mode([
                OsString::from("bootstrap-local-auth"),
                OsString::from("unexpected-secret")
            ])
            .is_err()
        );
    }

    #[test]
    fn updates_default_loopback_origin_when_ephemeral_port_binds() {
        let mut config = AppConfig::for_test("/tmp/vault");
        config.bind_address = SocketAddr::from(([127, 0, 0, 1], 0));
        config.trusted_origin = "http://127.0.0.1:0".to_owned();
        let bound = SocketAddr::from(([127, 0, 0, 1], 45678));

        resolve_ephemeral_loopback_origin(&mut config, bound);

        assert_eq!(config.bind_address, bound);
        assert_eq!(config.trusted_origin, "http://127.0.0.1:45678");
    }

    #[test]
    fn preserves_explicit_trusted_origin_when_ephemeral_port_binds() {
        let mut config = AppConfig::for_test("/tmp/vault");
        config.bind_address = SocketAddr::from(([127, 0, 0, 1], 0));
        config.trusted_origin = "http://127.0.0.1:5173".to_owned();
        let bound = SocketAddr::from(([127, 0, 0, 1], 45678));

        resolve_ephemeral_loopback_origin(&mut config, bound);

        assert_eq!(config.trusted_origin, "http://127.0.0.1:5173");
    }
}
