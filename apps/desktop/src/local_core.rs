use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use zeroize::Zeroizing;

use crate::{drafts::sha256_hex, platform};

const BACKEND_BIN_ENV: &str = "KNOWLEDGEOS_BACKEND_BIN";
const LOCAL_OWNER_ACCOUNT: &str = "local-owner";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(12);
const SHUTDOWN_WAIT: Duration = Duration::from_millis(1200);

const STARTER_NOTE_NAME: &str = "KnowledgeOS 시작하기.md";
const STARTER_NOTE_BODY: &str = "\
---
title: KnowledgeOS 시작하기
tags:
  - local-first
  - guide
---

# KnowledgeOS 시작하기

이 폴더는 중앙 서버나 인터넷 연결 없이 동작하는 로컬 독립형 KnowledgeOS Vault입니다.

- 왼쪽 폴더 트리에서 문서를 탐색하고 `+ 새 노트`로 새 Markdown 파일을 만들 수 있습니다.
- 모든 노트는 일반 `.md` 파일로 이 폴더에 저장되며, 검색 인덱스와 Object 카탈로그는 앱 데이터 폴더에 별도 관리됩니다.
- 편집 중 앱이 종료돼도 로컬 초안이 자동으로 복구됩니다.
";

#[derive(Debug)]
pub(crate) enum LocalCoreError {
    EmptyVaultPath,
    VaultNotDirectory(PathBuf),
    BackendBinaryNotFound,
    VaultAlreadyOpen(PathBuf),
    StartupFailed(String),
    Io(io::Error),
}

impl LocalCoreError {
    pub(crate) fn category(&self) -> &'static str {
        match self {
            Self::EmptyVaultPath => "empty vault path",
            Self::VaultNotDirectory(_) => "invalid vault directory",
            Self::BackendBinaryNotFound => "missing backend executable",
            Self::VaultAlreadyOpen(_) => "vault already open",
            Self::StartupFailed(_) => "startup failure",
            Self::Io(_) => "I/O failure",
        }
    }
}

impl std::fmt::Display for LocalCoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyVaultPath => write!(f, "로컬 Vault 경로를 입력해 주세요."),
            Self::VaultNotDirectory(path) => {
                write!(f, "선택한 경로가 폴더가 아닙니다: {}", path.display())
            }
            Self::BackendBinaryNotFound => write!(
                f,
                "내장 knowledgeos-backend 실행 파일을 찾지 못했습니다. (KNOWLEDGEOS_BACKEND_BIN 또는 앱 번들을 확인하세요)"
            ),
            Self::VaultAlreadyOpen(path) => {
                write!(
                    f,
                    "이미 다른 KnowledgeOS 창이 이 Vault를 사용 중입니다: {}",
                    path.display()
                )
            }
            Self::StartupFailed(reason) => write!(f, "로컬 코어 시작 실패: {reason}"),
            Self::Io(err) => write!(f, "로컬 저장소 준비 실패: {err}"),
        }
    }
}

impl From<io::Error> for LocalCoreError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// 독립형 데스크톱 실행에서 단일 로컬 `knowledgeos-backend` 자식 프로세스의 수명주기를 소유합니다.
pub(crate) struct LocalCore {
    child: Child,
    stdin: Option<ChildStdin>,
    _writer_lock: File,
    address: SocketAddr,
    canonical_vault: PathBuf,
    stable_origin: String,
    account: String,
    ephemeral_key: Zeroizing<String>,
}

impl LocalCore {
    /// 지정한 로컬 Vault 경로에 대해 내장 `knowledgeos-backend`를 기동하고 준비 완료를 확인합니다.
    pub(crate) fn start(vault_path: &Path) -> Result<Self, LocalCoreError> {
        let canonical_vault = prepare_vault_dir(vault_path)?;
        let vault_hash = sha256_hex(canonical_vault.to_string_lossy().as_bytes());
        let state_container = platform::standalone_state_root(&vault_hash).ok_or_else(|| {
            LocalCoreError::StartupFailed("사용자 앱 데이터 경로를 확인할 수 없습니다.".into())
        })?;
        Self::start_with_state_container(&canonical_vault, &vault_hash, &state_container)
    }

    #[cfg(test)]
    pub(crate) fn start_with_state_root(
        vault_path: &Path,
        state_container: &Path,
    ) -> Result<Self, LocalCoreError> {
        let canonical_vault = prepare_vault_dir(vault_path)?;
        let vault_hash = sha256_hex(canonical_vault.to_string_lossy().as_bytes());
        Self::start_with_state_container(&canonical_vault, &vault_hash, state_container)
    }

    fn start_with_state_container(
        canonical_vault: &Path,
        vault_hash: &str,
        state_container: &Path,
    ) -> Result<Self, LocalCoreError> {
        let backend_bin = resolve_backend_binary().ok_or(LocalCoreError::BackendBinaryNotFound)?;

        ensure_private_dir(state_container)?;
        let state_root = state_container.join("state");
        let runtime_dir = state_container.join("runtime");
        ensure_private_dir(&state_root)?;
        ensure_private_dir(&runtime_dir)?;

        let writer_lock = acquire_writer_lock(state_container, canonical_vault)?;
        let ephemeral_key = generate_ephemeral_hex_key()?;
        let accounts_file = write_ephemeral_accounts_file(&runtime_dir, &ephemeral_key)?;

        let mut command = Command::new(&backend_bin);
        command
            .env("KNOWLEDGEOS_BIND_ADDRESS", "127.0.0.1:0")
            .env("KNOWLEDGEOS_KNOWLEDGE_ROOT", canonical_vault)
            .env("KNOWLEDGEOS_STATE_ROOT", &state_root)
            .env("KNOWLEDGEOS_WEB_ACCOUNTS_FILE", &accounts_file)
            .env("KNOWLEDGEOS_ENABLE_LOCAL_SYNC_API", "1")
            .env("KNOWLEDGEOS_EXIT_ON_STDIN_EOF", "1")
            .env("KNOWLEDGEOS_LOG", "knowledgeos_backend=info")
            .env_remove("KNOWLEDGEOS_TRUSTED_ORIGIN")
            .env_remove("KNOWLEDGEOS_POSTGRES_URL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                crate::launch_log::record(format_args!(
                    "backend spawn failed: kind={:?} os={:?}",
                    err.kind(),
                    err.raw_os_error()
                ));
                let _ = fs::remove_file(&accounts_file);
                return Err(LocalCoreError::StartupFailed(format!(
                    "프로세스 실행 실패 ({}): {err}",
                    backend_bin.display()
                )));
            }
        };

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let address_result = wait_for_bound_address(&mut child, stdout, stderr);
        // 백엔드가 시작 단계에서 이미 계정 파일을 읽었거나 실패했으므로 즉시 정리합니다.
        let _ = fs::remove_file(&accounts_file);

        let address = match address_result {
            Ok(address) => address,
            Err(error) => {
                drop(stdin);
                terminate_child(&mut child);
                return Err(error);
            }
        };

        Ok(Self {
            child,
            stdin,
            _writer_lock: writer_lock,
            address,
            canonical_vault: canonical_vault.to_path_buf(),
            stable_origin: format!("local-vault://{vault_hash}"),
            account: LOCAL_OWNER_ACCOUNT.to_owned(),
            ephemeral_key,
        })
    }

    pub(crate) fn address_string(&self) -> String {
        self.address.to_string()
    }

    pub(crate) fn stable_origin(&self) -> &str {
        &self.stable_origin
    }

    pub(crate) fn account(&self) -> &str {
        &self.account
    }

    pub(crate) fn ephemeral_key(&self) -> &str {
        &self.ephemeral_key
    }

    pub(crate) fn vault_path(&self) -> &Path {
        &self.canonical_vault
    }
}

impl Drop for LocalCore {
    fn drop(&mut self) {
        // stdin 파이프를 닫아 backend가 `KNOWLEDGEOS_EXIT_ON_STDIN_EOF=1`로 우아하게 종료되도록 유도합니다.
        drop(self.stdin.take());
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
        terminate_child(&mut self.child);
    }
}

fn terminate_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn prepare_vault_dir(vault_path: &Path) -> Result<PathBuf, LocalCoreError> {
    if vault_path.as_os_str().is_empty() {
        return Err(LocalCoreError::EmptyVaultPath);
    }
    if vault_path.exists() {
        if !vault_path.is_dir() {
            return Err(LocalCoreError::VaultNotDirectory(vault_path.to_path_buf()));
        }
    } else {
        fs::create_dir_all(vault_path)?;
    }

    let canonical = fs::canonicalize(vault_path)?;
    let is_empty = fs::read_dir(&canonical)?.next().is_none();
    if is_empty {
        let starter = canonical.join(STARTER_NOTE_NAME);
        let _ = fs::write(&starter, STARTER_NOTE_BODY);
    }
    Ok(canonical)
}

fn acquire_writer_lock(state_container: &Path, vault: &Path) -> Result<File, LocalCoreError> {
    let lock_path = state_container.join("writer.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);
    let file = options.open(&lock_path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err(LocalCoreError::VaultAlreadyOpen(vault.to_path_buf()))
        }
        Err(fs::TryLockError::Error(err)) => Err(LocalCoreError::Io(err)),
    }
}

fn generate_ephemeral_hex_key() -> Result<Zeroizing<String>, LocalCoreError> {
    let mut bytes = Zeroizing::new([0_u8; 32]);
    getrandom::fill(bytes.as_mut()).map_err(|err| {
        LocalCoreError::StartupFailed(format!("임시 로컬 키 생성에 실패했습니다: {err}"))
    })?;
    let mut hex = String::with_capacity(64);
    for byte in bytes.iter() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(Zeroizing::new(hex))
}

fn write_ephemeral_accounts_file(runtime_dir: &Path, key: &str) -> Result<PathBuf, LocalCoreError> {
    let path = runtime_dir.join(format!("accounts-{}.json", std::process::id()));
    let accounts = serde_json::json!([
        {
            "id": LOCAL_OWNER_ACCOUNT,
            "role": "editor",
            "root": "",
            "login_token_sha256": sha256_hex(key.as_bytes()),
        }
    ]);
    let bytes = serde_json::to_vec(&accounts)
        .map_err(|err| LocalCoreError::StartupFailed(err.to_string()))?;

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(path)
}

fn wait_for_bound_address(
    child: &mut Child,
    stdout: Option<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
) -> Result<SocketAddr, LocalCoreError> {
    let (tx, rx) = mpsc::channel::<SocketAddr>();
    if let Some(stdout) = stdout {
        thread::Builder::new()
            .name("knowledgeos-backend-stdout".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                let mut sent = false;
                for line in reader.lines().map_while(Result::ok) {
                    if !sent && let Some(addr) = parse_started_address(&line) {
                        let _ = tx.send(addr);
                        sent = true;
                    }
                }
            })?;
    }

    let (err_tx, err_rx) = mpsc::channel::<String>();
    if let Some(stderr) = stderr {
        thread::Builder::new()
            .name("knowledgeos-backend-stderr".into())
            .spawn(move || {
                let mut buf = String::new();
                let mut reader = BufReader::new(stderr);
                let _ = std::io::Read::read_to_string(&mut reader, &mut buf);
                let _ = err_tx.send(buf);
            })?;
    }

    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if let Ok(address) = rx.recv_timeout(Duration::from_millis(50)) {
            return Ok(address);
        }
        if let Some(status) = child.try_wait()? {
            crate::launch_log::record(format_args!("backend exited before ready: {status}"));
            let detail = err_rx
                .recv_timeout(Duration::from_millis(200))
                .unwrap_or_default();
            let detail = detail.trim();
            let message = if detail.is_empty() {
                format!("백엔드가 조기 종료되었습니다 ({status}).")
            } else {
                format!("백엔드가 조기 종료되었습니다 ({status}): {detail}")
            };
            return Err(LocalCoreError::StartupFailed(message));
        }
        if Instant::now() >= deadline {
            crate::launch_log::record(format_args!("backend readiness timeout"));
            return Err(LocalCoreError::StartupFailed(
                "로컬 백엔드 시작 대기 시간이 초과되었습니다.".into(),
            ));
        }
    }
}

fn parse_started_address(line: &str) -> Option<SocketAddr> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let fields = value.get("fields")?;
    if fields.get("message")?.as_str()? != "KnowledgeOS backend started" {
        return None;
    }
    let raw = fields.get("address")?.as_str()?;
    let addr: SocketAddr = raw.parse().ok()?;
    (addr.ip().is_loopback() && addr.port() != 0).then_some(addr)
}

/// 내장 `knowledgeos-backend` 실행 파일을 우선순위대로 탐색합니다.
///
/// 1. `KNOWLEDGEOS_BACKEND_BIN` 환경 변수
/// 2. 현재 실행 파일과 같은 디렉터리(패키징된 `.app/Contents/MacOS/` 또는 Windows 포터블 폴더)
/// 3. 저장소 개발 빌드 경로(`backend/target/debug` 또는 `backend/target/release`)
pub(crate) fn resolve_backend_binary() -> Option<PathBuf> {
    let exe_name = format!("knowledgeos-backend{}", std::env::consts::EXE_SUFFIX);

    if let Some(path) = std::env::var_os(BACKEND_BIN_ENV)
        && !path.is_empty()
    {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    if let Ok(current_exe) = std::env::current_exe()
        && let Some(dir) = current_exe.parent()
    {
        let sibling = dir.join(&exe_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for profile in ["debug", "release"] {
        let candidate = workspace_root
            .join("backend/target")
            .join(profile)
            .join(&exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_started_loopback_address_from_backend_json_log() {
        let valid = r#"{"timestamp":"2026-12-20T00:00:00Z","level":"INFO","fields":{"message":"KnowledgeOS backend started","address":"127.0.0.1:54321"}}"#;
        assert_eq!(
            parse_started_address(valid),
            Some(SocketAddr::from(([127, 0, 0, 1], 54321)))
        );

        let non_loopback =
            r#"{"fields":{"message":"KnowledgeOS backend started","address":"0.0.0.0:3000"}}"#;
        assert_eq!(parse_started_address(non_loopback), None);

        let other_log =
            r#"{"fields":{"message":"active Vault initialized","address":"127.0.0.1:3000"}}"#;
        assert_eq!(parse_started_address(other_log), None);
    }

    #[test]
    fn generates_distinct_64_char_lowercase_hex_keys() {
        let first = generate_ephemeral_hex_key().expect("key 1");
        let second = generate_ephemeral_hex_key().expect("key 2");
        assert_eq!(first.len(), 64);
        assert_eq!(second.len(), 64);
        assert!(
            first
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_ne!(*first, *second);
    }
}
