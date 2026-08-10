use std::{
    error::Error as StdError,
    fmt, fs, io,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixListener as StdUnixListener,
    },
    path::{Path, PathBuf},
};

use thiserror::Error;
use time::OffsetDateTime;
use tokio::{io::AsyncWriteExt, net::UnixListener};
use zeroize::Zeroizing;

use crate::{
    application::{
        key_provisioning_challenge::ProvisioningChallengeGenerator,
        local_session_handoff::{LocalSessionHandoffError, TrustedLocalSessionHandoffIssuer},
    },
    domain::knowledge_object::manifest::Timestamp,
};

const IPC_DIRECTORY_NAME: &str = "native-ipc";
const SOCKET_FILE_NAME: &str = "session-handoff.sock";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_SOCKET_MODE: u32 = 0o600;
const HANDOFF_FRAME_VERSION: u8 = 1;
const HANDOFF_FRAME_BYTES: usize = 1 + 32 + 8;

/// 동일 OS 사용자만 연결할 수 있는 private Unix socket에서 one-time handoff를 발급합니다.
///
/// Linux desktop과 macOS의 security boundary는 동일 UID입니다. Android에서는 app sandbox가 앱마다
/// UID를 분리하므로 같은 검증이 app-private boundary가 됩니다. HTTP router는 issuer를 소유하지
/// 않습니다.
pub struct UnixLocalSessionHandoffServer<G> {
    listener: UnixListener,
    issuer: TrustedLocalSessionHandoffIssuer<G>,
    socket_path: PathBuf,
    socket_identity: SocketIdentity,
    owner_uid: u32,
}

impl<G> UnixLocalSessionHandoffServer<G> {
    /// Canonical state root 아래 private directory에 endpoint를 create-only로 bind합니다.
    ///
    /// 기존 socket/file/symlink는 자동 삭제하지 않습니다. 예상치 못한 process와 endpoint를
    /// 가로채지 않도록 stale endpoint도 운영자가 확인한 뒤 제거해야 합니다.
    ///
    /// # Errors
    ///
    /// directory 또는 socket이 private하지 않거나, 소유자가 다르거나, endpoint가 이미 있거나,
    /// nonblocking listener를 준비할 수 없으면 fail-closed합니다.
    pub fn bind(
        state_root: impl AsRef<Path>,
        issuer: TrustedLocalSessionHandoffIssuer<G>,
    ) -> Result<Self, UnixLocalSessionHandoffBindError> {
        let ipc_directory = prepare_private_ipc_directory(state_root.as_ref())?;
        let directory_metadata = fs::symlink_metadata(&ipc_directory)
            .map_err(UnixLocalSessionHandoffBindError::InspectIpcDirectory)?;
        let socket_path = ipc_directory.join(SOCKET_FILE_NAME);
        reject_existing_endpoint(&socket_path)?;

        let listener =
            StdUnixListener::bind(&socket_path).map_err(UnixLocalSessionHandoffBindError::Bind)?;
        let initial_metadata = fs::symlink_metadata(&socket_path)
            .map_err(UnixLocalSessionHandoffBindError::InspectSocket)?;
        let socket_identity = SocketIdentity::from_metadata(&initial_metadata);
        let mut cleanup = PendingSocketCleanup::new(socket_path.clone(), socket_identity);
        if !initial_metadata.file_type().is_socket() {
            return Err(UnixLocalSessionHandoffBindError::EndpointNotSocket);
        }
        fs::set_permissions(
            &socket_path,
            fs::Permissions::from_mode(PRIVATE_SOCKET_MODE),
        )
        .map_err(UnixLocalSessionHandoffBindError::SetSocketPermissions)?;
        let secured_metadata = fs::symlink_metadata(&socket_path)
            .map_err(UnixLocalSessionHandoffBindError::InspectSocket)?;
        if !socket_identity.matches(&secured_metadata) || !secured_metadata.file_type().is_socket()
        {
            return Err(UnixLocalSessionHandoffBindError::EndpointChanged);
        }
        if secured_metadata.mode() & 0o077 != 0 {
            return Err(UnixLocalSessionHandoffBindError::UnsafeSocketPermissions);
        }
        if secured_metadata.uid() != directory_metadata.uid() {
            return Err(UnixLocalSessionHandoffBindError::OwnerMismatch);
        }
        listener
            .set_nonblocking(true)
            .map_err(UnixLocalSessionHandoffBindError::ConfigureNonblocking)?;
        let listener = UnixListener::from_std(listener)
            .map_err(UnixLocalSessionHandoffBindError::ConfigureTokioListener)?;
        cleanup.disarm();
        Ok(Self {
            listener,
            issuer,
            socket_path,
            socket_identity,
            owner_uid: secured_metadata.uid(),
        })
    }

    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    #[must_use]
    pub const fn owner_uid(&self) -> u32 {
        self.owner_uid
    }
}

impl<G> UnixLocalSessionHandoffServer<G>
where
    G: ProvisioningChallengeGenerator + Send + Sync + 'static,
{
    /// 한 연결을 수락하고 peer UID를 검증한 뒤 versioned 41-byte binary frame을 반환합니다.
    ///
    /// Frame은 `version(1) || handoff(32) || expires_at_unix_seconds_be(8)`입니다. Request body는
    /// 받지 않으며 한 connection에서 정확히 하나의 handoff만 발급합니다.
    ///
    /// # Errors
    ///
    /// accept, peer credential, UID policy, handoff 발급 또는 response write가 실패하면 연결을
    /// fail-closed합니다.
    pub async fn serve_one(
        &self,
        issued_at: Timestamp,
    ) -> Result<(), UnixLocalSessionHandoffServeError<G::Error>> {
        let (stream, _) = self
            .listener
            .accept()
            .await
            .map_err(UnixLocalSessionHandoffServeError::Accept)?;
        self.respond(stream, issued_at).await
    }

    /// Shutdown watch가 활성화될 때까지 연결을 순차적으로 처리합니다.
    ///
    /// 개별 peer/auth/write 실패는 redacted warning 후 다음 연결을 받습니다. Listener accept 또는 system
    /// clock 실패만 daemon lifecycle 오류로 반환합니다.
    ///
    /// # Errors
    ///
    /// Listener accept가 실패하거나 현재 시각을 manifest timestamp로 표현할 수 없으면 종료합니다.
    pub async fn run_until_shutdown(
        self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), UnixLocalSessionHandoffRunError> {
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            let accepted = tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                    continue;
                }
                accepted = self.listener.accept() => accepted,
            }
            .map_err(UnixLocalSessionHandoffRunError::Accept)?;
            let issued_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc())
                .map_err(|_| UnixLocalSessionHandoffRunError::ClockUnavailable)?;
            if let Err(error) = self.respond(accepted.0, issued_at).await {
                tracing::warn!(%error, "local session IPC request rejected");
            }
        }
    }

    async fn respond(
        &self,
        mut stream: tokio::net::UnixStream,
        issued_at: Timestamp,
    ) -> Result<(), UnixLocalSessionHandoffServeError<G::Error>> {
        let peer = stream
            .peer_cred()
            .map_err(UnixLocalSessionHandoffServeError::PeerCredentials)?;
        if !peer_uid_is_authorized(self.owner_uid, peer.uid()) {
            return Err(UnixLocalSessionHandoffServeError::PeerDenied);
        }
        let handoff = self
            .issuer
            .issue(issued_at)
            .map_err(UnixLocalSessionHandoffServeError::Issue)?;
        let mut frame = Zeroizing::new([0_u8; HANDOFF_FRAME_BYTES]);
        frame[0] = HANDOFF_FRAME_VERSION;
        frame[1..33].copy_from_slice(handoff.secret());
        frame[33..].copy_from_slice(
            &handoff
                .expires_at()
                .as_datetime()
                .unix_timestamp()
                .to_be_bytes(),
        );
        stream
            .write_all(&frame[..])
            .await
            .map_err(UnixLocalSessionHandoffServeError::Write)?;
        stream
            .shutdown()
            .await
            .map_err(UnixLocalSessionHandoffServeError::Shutdown)
    }
}

impl<G> fmt::Debug for UnixLocalSessionHandoffServer<G> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UnixLocalSessionHandoffServer")
            .field("endpoint", &"[PRIVATE UNIX SOCKET]")
            .field("owner_uid", &self.owner_uid)
            .field("issuer", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl<G> Drop for UnixLocalSessionHandoffServer<G> {
    fn drop(&mut self) {
        remove_socket_if_unchanged(&self.socket_path, self.socket_identity);
    }
}

#[derive(Clone, Copy)]
struct SocketIdentity {
    device: u64,
    inode: u64,
}

impl SocketIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    fn matches(self, metadata: &fs::Metadata) -> bool {
        self.device == metadata.dev() && self.inode == metadata.ino()
    }
}

struct PendingSocketCleanup {
    path: PathBuf,
    identity: SocketIdentity,
    armed: bool,
}

impl PendingSocketCleanup {
    fn new(path: PathBuf, identity: SocketIdentity) -> Self {
        Self {
            path,
            identity,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingSocketCleanup {
    fn drop(&mut self) {
        if self.armed {
            remove_socket_if_unchanged(&self.path, self.identity);
        }
    }
}

fn remove_socket_if_unchanged(path: &Path, identity: SocketIdentity) {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_socket() && identity.matches(&metadata) {
            let _ = fs::remove_file(path);
        }
    }
}

fn prepare_private_ipc_directory(
    state_root: &Path,
) -> Result<PathBuf, UnixLocalSessionHandoffBindError> {
    let canonical_state_root = fs::canonicalize(state_root)
        .map_err(UnixLocalSessionHandoffBindError::CanonicalizeStateRoot)?;
    let ipc_directory = canonical_state_root.join(IPC_DIRECTORY_NAME);
    match fs::symlink_metadata(&ipc_directory) {
        Ok(metadata) => validate_private_ipc_directory(&metadata)?,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.mode(PRIVATE_DIRECTORY_MODE);
            builder
                .create(&ipc_directory)
                .map_err(UnixLocalSessionHandoffBindError::CreateIpcDirectory)?;
            fs::set_permissions(
                &ipc_directory,
                fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE),
            )
            .map_err(UnixLocalSessionHandoffBindError::SetIpcDirectoryPermissions)?;
            let metadata = fs::symlink_metadata(&ipc_directory)
                .map_err(UnixLocalSessionHandoffBindError::InspectIpcDirectory)?;
            validate_private_ipc_directory(&metadata)?;
        }
        Err(source) => {
            return Err(UnixLocalSessionHandoffBindError::InspectIpcDirectory(
                source,
            ));
        }
    }
    Ok(ipc_directory)
}

fn validate_private_ipc_directory(
    metadata: &fs::Metadata,
) -> Result<(), UnixLocalSessionHandoffBindError> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(UnixLocalSessionHandoffBindError::IpcPathNotDirectory);
    }
    if metadata.mode() & 0o077 != 0 {
        return Err(UnixLocalSessionHandoffBindError::UnsafeIpcDirectoryPermissions);
    }
    Ok(())
}

fn reject_existing_endpoint(path: &Path) -> Result<(), UnixLocalSessionHandoffBindError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(UnixLocalSessionHandoffBindError::EndpointAlreadyExists),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UnixLocalSessionHandoffBindError::InspectSocket(source)),
    }
}

fn peer_uid_is_authorized(owner_uid: u32, peer_uid: u32) -> bool {
    owner_uid == peer_uid
}

#[derive(Debug, Error)]
pub enum UnixLocalSessionHandoffBindError {
    #[error("local session IPC state root is unavailable")]
    CanonicalizeStateRoot(#[source] io::Error),
    #[error("local session IPC directory could not be inspected")]
    InspectIpcDirectory(#[source] io::Error),
    #[error("local session IPC directory could not be created")]
    CreateIpcDirectory(#[source] io::Error),
    #[error("local session IPC directory permissions could not be set")]
    SetIpcDirectoryPermissions(#[source] io::Error),
    #[error("local session IPC path is not a private directory")]
    IpcPathNotDirectory,
    #[error("local session IPC directory permissions are unsafe")]
    UnsafeIpcDirectoryPermissions,
    #[error("local session IPC endpoint already exists")]
    EndpointAlreadyExists,
    #[error("local session IPC endpoint could not be bound")]
    Bind(#[source] io::Error),
    #[error("local session IPC endpoint could not be inspected")]
    InspectSocket(#[source] io::Error),
    #[error("local session IPC endpoint is not a socket")]
    EndpointNotSocket,
    #[error("local session IPC endpoint changed during setup")]
    EndpointChanged,
    #[error("local session IPC socket permissions could not be set")]
    SetSocketPermissions(#[source] io::Error),
    #[error("local session IPC socket permissions are unsafe")]
    UnsafeSocketPermissions,
    #[error("local session IPC directory and socket owners differ")]
    OwnerMismatch,
    #[error("local session IPC socket could not enter nonblocking mode")]
    ConfigureNonblocking(#[source] io::Error),
    #[error("local session IPC listener could not join the async runtime")]
    ConfigureTokioListener(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum UnixLocalSessionHandoffServeError<G>
where
    G: StdError + 'static,
{
    #[error("local session IPC connection could not be accepted")]
    Accept(#[source] io::Error),
    #[error("local session IPC peer identity is unavailable")]
    PeerCredentials(#[source] io::Error),
    #[error("local session IPC peer is not authorized")]
    PeerDenied,
    #[error("local session handoff could not be issued")]
    Issue(#[source] LocalSessionHandoffError<G>),
    #[error("local session IPC response could not be written")]
    Write(#[source] io::Error),
    #[error("local session IPC connection could not be closed")]
    Shutdown(#[source] io::Error),
}

#[derive(Debug, Error)]
pub enum UnixLocalSessionHandoffRunError {
    #[error("local session IPC listener failed")]
    Accept(#[source] io::Error),
    #[error("local session IPC system clock is unavailable")]
    ClockUnavailable,
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        convert::Infallible,
        fs,
        os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
        sync::{Arc, Mutex},
    };

    use tempfile::TempDir;
    use time::Duration;
    use tokio::{io::AsyncReadExt, net::UnixStream};
    use zeroize::Zeroizing;

    use super::{
        HANDOFF_FRAME_BYTES, HANDOFF_FRAME_VERSION, UnixLocalSessionHandoffBindError,
        UnixLocalSessionHandoffServer, peer_uid_is_authorized,
    };
    use crate::{
        application::{
            key_provisioning_challenge::ProvisioningChallengeGenerator,
            local_session_handoff::local_session_handoff_pair,
        },
        domain::knowledge_object::{identity::VaultId, manifest::Timestamp},
    };

    #[derive(Clone)]
    struct SharedSequenceGenerator {
        values: Arc<Mutex<VecDeque<[u8; 32]>>>,
    }

    impl ProvisioningChallengeGenerator for SharedSequenceGenerator {
        type Error = Infallible;

        fn generate(&self) -> Result<[u8; 32], Self::Error> {
            Ok(self
                .values
                .lock()
                .expect("values")
                .pop_front()
                .expect("value"))
        }
    }

    fn timestamp(raw: &str) -> Timestamp {
        Timestamp::parse(raw).expect("timestamp")
    }

    #[test]
    fn peer_policy_requires_exact_socket_owner_uid() {
        assert!(peer_uid_is_authorized(1000, 1000));
        assert!(!peer_uid_is_authorized(1000, 0));
        assert!(!peer_uid_is_authorized(1000, 1001));
    }

    #[tokio::test]
    async fn same_uid_receives_one_binary_handoff_and_socket_is_private() {
        let root = TempDir::new().expect("root");
        let generator = SharedSequenceGenerator {
            values: Arc::new(Mutex::new(VecDeque::from([[0x41; 32], [0x52; 32]]))),
        };
        let (issuer, gateway) = local_session_handoff_pair(
            VaultId::generate(),
            generator,
            Duration::seconds(30),
            Duration::minutes(15),
            8,
            8,
        )
        .expect("pair");
        let server = UnixLocalSessionHandoffServer::bind(root.path(), issuer).expect("server");
        let socket_path = server.socket_path().to_path_buf();
        let socket_metadata = fs::symlink_metadata(&socket_path).expect("socket metadata");
        assert!(socket_metadata.file_type().is_socket());
        assert_eq!(socket_metadata.mode() & 0o777, 0o600);
        assert_eq!(socket_metadata.uid(), server.owner_uid());
        let directory_metadata = fs::metadata(socket_path.parent().expect("parent")).expect("dir");
        assert_eq!(directory_metadata.mode() & 0o777, 0o700);

        let issued_at = timestamp("2026-08-09T00:00:00Z");
        let serve = server.serve_one(issued_at);
        let client = async {
            let mut stream = UnixStream::connect(&socket_path).await.expect("connect");
            let mut frame = Zeroizing::new([0_u8; HANDOFF_FRAME_BYTES]);
            stream.read_exact(&mut frame[..]).await.expect("frame");
            frame
        };
        let (response_result, frame) = tokio::join!(serve, client);
        response_result.expect("served");
        assert_eq!(frame[0], HANDOFF_FRAME_VERSION);
        assert_eq!(&frame[1..33], &[0x41; 32]);
        let expiry = i64::from_be_bytes(frame[33..].try_into().expect("expiry"));
        assert_eq!(
            expiry,
            timestamp("2026-08-09T00:00:30Z")
                .as_datetime()
                .unix_timestamp()
        );

        let session = gateway
            .exchange(
                Zeroizing::new(frame[1..33].try_into().expect("handoff")),
                timestamp("2026-08-09T00:00:01Z"),
            )
            .expect("session");
        gateway
            .authenticate(
                Zeroizing::new(*session.secret()),
                timestamp("2026-08-09T00:00:02Z"),
            )
            .expect("authenticated");

        drop(server);
        assert!(!socket_path.exists());
    }

    #[tokio::test]
    async fn rejects_existing_endpoint_and_unsafe_directory() {
        let root = TempDir::new().expect("root");
        let generator = SharedSequenceGenerator {
            values: Arc::new(Mutex::new(VecDeque::from([[1; 32]]))),
        };
        let (issuer, _) = local_session_handoff_pair(
            VaultId::generate(),
            generator.clone(),
            Duration::seconds(30),
            Duration::minutes(15),
            1,
            1,
        )
        .expect("pair");
        let server = UnixLocalSessionHandoffServer::bind(root.path(), issuer).expect("server");
        let (second_issuer, _) = local_session_handoff_pair(
            VaultId::generate(),
            generator,
            Duration::seconds(30),
            Duration::minutes(15),
            1,
            1,
        )
        .expect("pair");
        assert!(matches!(
            UnixLocalSessionHandoffServer::bind(root.path(), second_issuer),
            Err(UnixLocalSessionHandoffBindError::EndpointAlreadyExists)
        ));
        drop(server);

        fs::set_permissions(
            root.path().join("native-ipc"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("permissions");
        let (issuer, _) = local_session_handoff_pair(
            VaultId::generate(),
            SharedSequenceGenerator {
                values: Arc::new(Mutex::new(VecDeque::from([[2; 32]]))),
            },
            Duration::seconds(30),
            Duration::minutes(15),
            1,
            1,
        )
        .expect("pair");
        assert!(matches!(
            UnixLocalSessionHandoffServer::bind(root.path(), issuer),
            Err(UnixLocalSessionHandoffBindError::UnsafeIpcDirectoryPermissions)
        ));
    }

    #[tokio::test]
    async fn accept_loop_stops_on_shutdown_and_removes_its_socket() {
        let root = TempDir::new().expect("root");
        let (issuer, _) = local_session_handoff_pair(
            VaultId::generate(),
            SharedSequenceGenerator {
                values: Arc::new(Mutex::new(VecDeque::from([[3; 32]]))),
            },
            Duration::seconds(30),
            Duration::minutes(15),
            1,
            1,
        )
        .expect("pair");
        let server = UnixLocalSessionHandoffServer::bind(root.path(), issuer).expect("server");
        let socket_path = server.socket_path().to_path_buf();
        let (shutdown_sender, shutdown_receiver) = tokio::sync::watch::channel(false);
        let daemon = tokio::spawn(server.run_until_shutdown(shutdown_receiver));

        let mut stream = UnixStream::connect(&socket_path).await.expect("connect");
        let mut frame = Zeroizing::new([0_u8; HANDOFF_FRAME_BYTES]);
        stream.read_exact(&mut frame[..]).await.expect("frame");
        assert_eq!(&frame[1..33], &[3; 32]);
        shutdown_sender.send(true).expect("shutdown");
        daemon.await.expect("task").expect("daemon");

        assert!(!socket_path.exists());
    }
}
