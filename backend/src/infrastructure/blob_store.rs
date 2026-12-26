use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::warn;
use uuid::Uuid;

use crate::domain::knowledge_object::identity::BlobId;

const HASH_ALGORITHM_DIRECTORY: &str = "sha256";
const STAGING_DIRECTORY: &str = ".staging";
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// Content-addressed write가 새 blob을 게시했는지 기존 blob을 재사용했는지 나타냅니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlobWriteDisposition {
    Published,
    Deduplicated,
}

/// 검증을 마친 immutable blob 저장 결과입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StoredBlob {
    pub blob_id: BlobId,
    pub size_bytes: u64,
    pub disposition: BlobWriteDisposition,
}

/// 원본 binary를 SHA-256 content-addressed layout에 저장하는 filesystem adapter입니다.
///
/// `root`는 `knowledge/blobs`에 해당하며, 최종 blob은
/// `sha256/<digest 앞 2자리>/<전체 digest>`에 배치됩니다. 쓰기 도중의 byte는 같은
/// filesystem인 `.staging`에만 존재하고, 완전히 기록하고 `fsync`한 뒤 create-only
/// hard link로 게시하여 기존 blob을 절대 덮어쓰지 않습니다.
#[derive(Clone, Debug)]
pub struct BlobStore {
    root: PathBuf,
    content_root: PathBuf,
    staging_root: PathBuf,
    max_blob_bytes: u64,
    publish_lock: Arc<Mutex<()>>,
}

impl BlobStore {
    /// `BlobStore` layout을 생성하거나 기존 layout의 type과 symlink 여부를 검증합니다.
    ///
    /// # Errors
    ///
    /// root가 절대 경로가 아니거나 최대 크기가 0인 경우, 저장 디렉터리가 symlink 또는
    /// 일반 디렉터리가 아닌 경우, filesystem I/O가 실패하면 오류를 반환합니다.
    pub fn open(root: impl AsRef<Path>, max_blob_bytes: u64) -> Result<Self, BlobStoreError> {
        let root = root.as_ref();
        if !root.is_absolute() {
            return Err(BlobStoreError::RelativeRoot(root.to_path_buf()));
        }
        if max_blob_bytes == 0 {
            return Err(BlobStoreError::ZeroMaximumSize);
        }

        ensure_directory(root)?;
        let content_root = root.join(HASH_ALGORITHM_DIRECTORY);
        let staging_root = root.join(STAGING_DIRECTORY);
        ensure_directory(&content_root)?;
        ensure_directory(&staging_root)?;

        Ok(Self {
            root: root.to_path_buf(),
            content_root,
            staging_root,
            max_blob_bytes,
            publish_lock: Arc::new(Mutex::new(())),
        })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// reader를 일정한 메모리 사용량으로 staging에 복사하고 immutable blob으로 게시합니다.
    ///
    /// 같은 content가 이미 있다면 기존 파일의 크기와 SHA-256을 재검증한 뒤 deduplicate합니다.
    /// 기존 대상이 손상됐거나 symlink이면 덮어쓰지 않고 오류를 반환합니다.
    ///
    /// # Errors
    ///
    /// 입력이 크기 제한을 넘거나 읽기/쓰기/동기화가 실패한 경우, store layout이 바뀐
    /// 경우, 기존 blob의 무결성이 일치하지 않는 경우 오류를 반환합니다.
    pub fn store(&self, reader: impl Read) -> Result<StoredBlob, BlobStoreError> {
        verify_directory(&self.root)?;
        verify_directory(&self.content_root)?;
        verify_directory(&self.staging_root)?;

        let (staging_path, mut staging_file) = self.create_staging_file()?;
        let result =
            self.write_staging(reader, &mut staging_file)
                .and_then(|(blob_id, size_bytes)| {
                    staging_file
                        .sync_all()
                        .map_err(|source| BlobStoreError::Io {
                            operation: "sync staging file",
                            path: staging_path.clone(),
                            source,
                        })?;
                    drop(staging_file);
                    self.publish(&staging_path, blob_id, size_bytes)
                });

        if result.is_err() {
            remove_staging_best_effort(&staging_path);
        }
        result
    }

    /// 저장된 blob path를 반환하기 전에 file type, 크기, SHA-256을 모두 검증합니다.
    ///
    /// # Errors
    ///
    /// blob이 없거나 일반 파일이 아니거나 content hash가 식별자와 다르면 오류를 반환합니다.
    pub fn resolve_verified(&self, blob_id: BlobId) -> Result<PathBuf, BlobStoreError> {
        let path = self.blob_path(blob_id);
        verify_blob(&path, blob_id, None)?;
        Ok(path)
    }

    /// 저장된 blob의 file type, SHA-256과 descriptor의 기대 크기를 함께 검증합니다.
    ///
    /// # Errors
    ///
    /// blob이 없거나 일반 파일이 아니거나 hash/size가 기대값과 다르면 오류를 반환합니다.
    pub fn resolve_descriptor(
        &self,
        blob_id: BlobId,
        size_bytes: u64,
    ) -> Result<PathBuf, BlobStoreError> {
        let path = self.blob_path(blob_id);
        verify_blob(&path, blob_id, Some(size_bytes))?;
        Ok(path)
    }

    fn create_staging_file(&self) -> Result<(PathBuf, File), BlobStoreError> {
        for _ in 0..4 {
            let path = self
                .staging_root
                .join(format!("{}.blob.tmp", Uuid::now_v7()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((path, file)),
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(BlobStoreError::Io {
                        operation: "create staging file",
                        path,
                        source,
                    });
                }
            }
        }
        Err(BlobStoreError::StagingNameExhausted)
    }

    fn write_staging(
        &self,
        mut reader: impl Read,
        staging_file: &mut File,
    ) -> Result<(BlobId, u64), BlobStoreError> {
        let mut hasher = Sha256::new();
        let mut size_bytes = 0_u64;
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];

        loop {
            let read = reader
                .read(&mut buffer)
                .map_err(|source| BlobStoreError::InputRead { source })?;
            if read == 0 {
                break;
            }

            let chunk_size = u64::try_from(read).unwrap_or(u64::MAX);
            let observed = size_bytes.saturating_add(chunk_size);
            if observed > self.max_blob_bytes {
                return Err(BlobStoreError::BlobTooLarge {
                    observed,
                    maximum: self.max_blob_bytes,
                });
            }

            staging_file
                .write_all(&buffer[..read])
                .map_err(|source| BlobStoreError::Io {
                    operation: "write staging file",
                    path: self.staging_root.clone(),
                    source,
                })?;
            hasher.update(&buffer[..read]);
            size_bytes = observed;
        }

        staging_file.flush().map_err(|source| BlobStoreError::Io {
            operation: "flush staging file",
            path: self.staging_root.clone(),
            source,
        })?;
        Ok((
            BlobId::from_sha256_digest(hasher.finalize().into()),
            size_bytes,
        ))
    }

    fn publish(
        &self,
        staging_path: &Path,
        blob_id: BlobId,
        size_bytes: u64,
    ) -> Result<StoredBlob, BlobStoreError> {
        let _guard = self
            .publish_lock
            .lock()
            .map_err(|_| BlobStoreError::LockPoisoned)?;

        let target = self.blob_path(blob_id);
        let shard = target
            .parent()
            .expect("content-addressed target always has a shard parent");
        ensure_directory(shard)?;

        match fs::symlink_metadata(&target) {
            Ok(_) => {
                verify_blob(&target, blob_id, Some(size_bytes))?;
                remove_staging_best_effort(staging_path);
                return Ok(StoredBlob {
                    blob_id,
                    size_bytes,
                    disposition: BlobWriteDisposition::Deduplicated,
                });
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(BlobStoreError::Io {
                    operation: "inspect blob target",
                    path: target,
                    source,
                });
            }
        }

        match fs::hard_link(staging_path, &target) {
            Ok(()) => {
                sync_directory(shard)?;
                remove_staging_best_effort(staging_path);
                Ok(StoredBlob {
                    blob_id,
                    size_bytes,
                    disposition: BlobWriteDisposition::Published,
                })
            }
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {
                verify_blob(&target, blob_id, Some(size_bytes))?;
                remove_staging_best_effort(staging_path);
                Ok(StoredBlob {
                    blob_id,
                    size_bytes,
                    disposition: BlobWriteDisposition::Deduplicated,
                })
            }
            Err(source) => Err(BlobStoreError::Io {
                operation: "publish blob",
                path: target,
                source,
            }),
        }
    }

    fn blob_path(&self, blob_id: BlobId) -> PathBuf {
        let digest = blob_id.storage_key();
        self.content_root.join(&digest[..2]).join(digest)
    }
}

fn ensure_directory(path: &Path) -> Result<(), BlobStoreError> {
    match fs::symlink_metadata(path) {
        Ok(_) => verify_directory(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(BlobStoreError::Io {
                        operation: "create directory",
                        path: path.to_path_buf(),
                        source,
                    });
                }
            }
            verify_directory(path)
        }
        Err(source) => Err(BlobStoreError::Io {
            operation: "inspect directory",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn verify_directory(path: &Path) -> Result<(), BlobStoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| BlobStoreError::Io {
        operation: "inspect directory",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(BlobStoreError::SymlinkRejected(path.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(BlobStoreError::NotDirectory(path.to_path_buf()));
    }
    Ok(())
}

fn verify_blob(
    path: &Path,
    expected_id: BlobId,
    expected_size: Option<u64>,
) -> Result<u64, BlobStoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| BlobStoreError::Io {
        operation: "inspect blob",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(BlobStoreError::SymlinkRejected(path.to_path_buf()));
    }
    if !metadata.is_file() {
        return Err(BlobStoreError::NotRegularFile(path.to_path_buf()));
    }
    if let Some(expected_size) = expected_size
        && metadata.len() != expected_size
    {
        return Err(BlobStoreError::IntegrityMismatch {
            path: path.to_path_buf(),
            expected: expected_id,
            actual: None,
        });
    }

    let file = File::open(path).map_err(|source| BlobStoreError::Io {
        operation: "open blob for verification",
        path: path.to_path_buf(),
        source,
    })?;
    let actual = digest_reader(file).map_err(|source| BlobStoreError::Io {
        operation: "hash blob for verification",
        path: path.to_path_buf(),
        source,
    })?;
    if actual != expected_id {
        return Err(BlobStoreError::IntegrityMismatch {
            path: path.to_path_buf(),
            expected: expected_id,
            actual: Some(actual),
        });
    }
    Ok(metadata.len())
}

fn digest_reader(mut reader: impl Read) -> io::Result<BlobId> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(BlobId::from_sha256_digest(hasher.finalize().into()))
}

fn remove_staging_best_effort(path: &Path) {
    if let Err(source) = fs::remove_file(path)
        && source.kind() != io::ErrorKind::NotFound
    {
        warn!(
            path = %path.display(),
            error = %source,
            "failed to remove BlobStore staging file"
        );
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), BlobStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| BlobStoreError::Io {
            operation: "sync blob shard directory",
            path: path.to_path_buf(),
            source,
        })
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync_directory(_path: &Path) -> Result<(), BlobStoreError> {
    Ok(())
}

#[derive(Debug, Error)]
pub enum BlobStoreError {
    #[error("blob store root must be an absolute path: {0}")]
    RelativeRoot(PathBuf),
    #[error("maximum blob size must be greater than zero")]
    ZeroMaximumSize,
    #[error("blob store path must not be a symbolic link: {0}")]
    SymlinkRejected(PathBuf),
    #[error("blob store path is not a directory: {0}")]
    NotDirectory(PathBuf),
    #[error("blob target is not a regular file: {0}")]
    NotRegularFile(PathBuf),
    #[error("blob exceeds size limit: observed at least {observed} bytes, maximum {maximum} bytes")]
    BlobTooLarge { observed: u64, maximum: u64 },
    #[error("failed to read blob input")]
    InputRead {
        #[source]
        source: io::Error,
    },
    #[error(
        "existing blob failed integrity verification at {path}: expected {expected}, actual {actual:?}"
    )]
    IntegrityMismatch {
        path: PathBuf,
        expected: BlobId,
        actual: Option<BlobId>,
    },
    #[error("blob publish lock is poisoned")]
    LockPoisoned,
    #[error("could not allocate a unique staging filename")]
    StagingNameExhausted,
    #[error("{operation} failed at {path}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::{self, Cursor, Read},
        sync::{Arc, Barrier},
        thread,
    };

    use tempfile::TempDir;

    use super::{BlobStore, BlobStoreError, BlobWriteDisposition};
    #[cfg(unix)]
    use crate::domain::knowledge_object::identity::BlobId;

    const MAX_BYTES: u64 = 1024 * 1024;

    fn store(temp: &TempDir) -> BlobStore {
        BlobStore::open(temp.path().join("blobs"), MAX_BYTES).expect("open BlobStore")
    }

    fn staging_entries(store: &BlobStore) -> usize {
        fs::read_dir(store.root().join(".staging"))
            .expect("read staging")
            .count()
    }

    #[test]
    fn open_creates_content_and_staging_layout() {
        let temp = TempDir::new().expect("tempdir");
        let store = store(&temp);

        assert!(store.root().join("sha256").is_dir());
        assert!(store.root().join(".staging").is_dir());
    }

    #[test]
    fn open_rejects_relative_root_zero_limit_and_non_directory() {
        let temp = TempDir::new().expect("tempdir");
        assert!(matches!(
            BlobStore::open("relative/blobs", MAX_BYTES),
            Err(BlobStoreError::RelativeRoot(_))
        ));
        assert!(matches!(
            BlobStore::open(temp.path().join("zero"), 0),
            Err(BlobStoreError::ZeroMaximumSize)
        ));

        let file = temp.path().join("file");
        fs::write(&file, b"not a directory").expect("write file");
        assert!(matches!(
            BlobStore::open(&file, MAX_BYTES),
            Err(BlobStoreError::NotDirectory(path)) if path == file
        ));
    }

    #[test]
    fn store_streams_to_content_addressed_path_and_verifies_it() {
        let temp = TempDir::new().expect("tempdir");
        let store = store(&temp);
        let content = b"KnowledgeOS original audio";

        let result = store.store(Cursor::new(content)).expect("store blob");
        let digest = result.blob_id.storage_key();
        let path = store
            .resolve_verified(result.blob_id)
            .expect("resolve verified");

        assert_eq!(result.size_bytes, content.len() as u64);
        assert_eq!(result.disposition, BlobWriteDisposition::Published);
        assert_eq!(
            path,
            store.root().join("sha256").join(&digest[..2]).join(digest)
        );
        assert_eq!(fs::read(path).expect("read blob"), content);
        assert_eq!(staging_entries(&store), 0);
    }

    #[test]
    fn duplicate_content_reuses_verified_immutable_blob() {
        let temp = TempDir::new().expect("tempdir");
        let store = store(&temp);
        let content = b"same original";

        let first = store.store(Cursor::new(content)).expect("first write");
        let second = store.store(Cursor::new(content)).expect("second write");

        assert_eq!(first.blob_id, second.blob_id);
        assert_eq!(first.disposition, BlobWriteDisposition::Published);
        assert_eq!(second.disposition, BlobWriteDisposition::Deduplicated);
        assert_eq!(staging_entries(&store), 0);
    }

    #[test]
    fn oversized_input_is_rejected_and_staging_is_removed() {
        let temp = TempDir::new().expect("tempdir");
        let store = BlobStore::open(temp.path().join("blobs"), 4).expect("open");

        assert!(matches!(
            store.store(Cursor::new(b"12345")),
            Err(BlobStoreError::BlobTooLarge {
                observed: 5,
                maximum: 4
            })
        ));
        assert_eq!(staging_entries(&store), 0);
        assert_eq!(
            fs::read_dir(store.root().join("sha256"))
                .expect("read content root")
                .count(),
            0
        );
    }

    struct FailingReader {
        delivered: bool,
    }

    impl Read for FailingReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.delivered {
                return Err(io::Error::other("injected read failure"));
            }
            self.delivered = true;
            buffer[..4].copy_from_slice(b"part");
            Ok(4)
        }
    }

    #[test]
    fn input_failure_removes_partial_staging_file() {
        let temp = TempDir::new().expect("tempdir");
        let store = store(&temp);

        assert!(matches!(
            store.store(FailingReader { delivered: false }),
            Err(BlobStoreError::InputRead { .. })
        ));
        assert_eq!(staging_entries(&store), 0);
    }

    #[test]
    fn corrupted_existing_target_is_never_overwritten() {
        let temp = TempDir::new().expect("tempdir");
        let store = store(&temp);
        let content = b"immutable content";
        let first = store.store(Cursor::new(content)).expect("first write");
        let path = store
            .resolve_verified(first.blob_id)
            .expect("resolve existing");
        fs::write(&path, b"corrupted bytes!").expect("corrupt test target");

        assert!(matches!(
            store.store(Cursor::new(content)),
            Err(BlobStoreError::IntegrityMismatch { expected, .. })
                if expected == first.blob_id
        ));
        assert_eq!(
            fs::read(path).expect("read corrupted target"),
            b"corrupted bytes!"
        );
        assert_eq!(staging_entries(&store), 0);
    }

    #[test]
    fn concurrent_same_content_has_one_publish_and_valid_deduplication() {
        let temp = TempDir::new().expect("tempdir");
        let store = Arc::new(store(&temp));
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();

        for _ in 0..8 {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                store
                    .store(Cursor::new(b"concurrent original"))
                    .expect("concurrent store")
            }));
        }

        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join writer"))
            .collect();
        assert_eq!(
            results
                .iter()
                .filter(|result| result.disposition == BlobWriteDisposition::Published)
                .count(),
            1
        );
        assert!(
            results
                .windows(2)
                .all(|pair| pair[0].blob_id == pair[1].blob_id)
        );
        store
            .resolve_verified(results[0].blob_id)
            .expect("verify concurrent result");
        assert_eq!(staging_entries(&store), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_root_and_existing_target_are_rejected() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().expect("tempdir");
        let real_root = temp.path().join("real");
        fs::create_dir(&real_root).expect("create real root");
        let linked_root = temp.path().join("linked");
        symlink(&real_root, &linked_root).expect("symlink root");
        assert!(matches!(
            BlobStore::open(&linked_root, MAX_BYTES),
            Err(BlobStoreError::SymlinkRejected(path)) if path == linked_root
        ));

        let store = store(&temp);
        let content = b"linked target content";
        let blob_id = BlobId::digest(content);
        let digest = blob_id.storage_key();
        let shard = store.root().join("sha256").join(&digest[..2]);
        fs::create_dir(&shard).expect("create shard");
        let outside = temp.path().join("outside");
        fs::write(&outside, content).expect("write outside");
        symlink(&outside, shard.join(digest)).expect("symlink target");

        assert!(matches!(
            store.store(Cursor::new(content)),
            Err(BlobStoreError::SymlinkRejected(_))
        ));
        assert_eq!(staging_entries(&store), 0);
    }
}
