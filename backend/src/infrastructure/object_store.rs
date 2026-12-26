use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex},
};

use thiserror::Error;
use tracing::warn;
use uuid::Uuid;

use crate::domain::knowledge_object::{
    identity::{BlobId, IdentityError, ObjectId},
    manifest::ObjectManifest,
};

use super::blob_store::{BlobStore, BlobStoreError};

const MANIFEST_FILE_NAME: &str = "object.json";
const STAGING_DIRECTORY: &str = ".staging";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// `object.json`의 exact bytes를 식별하는 SHA-256 compare-and-swap token입니다.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ManifestHash(BlobId);

impl ManifestHash {
    #[must_use]
    pub fn digest(bytes: &[u8]) -> Self {
        Self(BlobId::digest(bytes))
    }

    /// `sha256:<64 lowercase hex>` 형태의 manifest hash를 parse합니다.
    ///
    /// # Errors
    ///
    /// canonical SHA-256 표현이 아니면 [`IdentityError`]를 반환합니다.
    pub fn parse(raw: &str) -> Result<Self, IdentityError> {
        BlobId::parse(raw).map(Self)
    }
}

impl fmt::Display for ManifestHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl FromStr for ManifestHash {
    type Err = IdentityError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

/// strict parse와 identity 검증을 마친 manifest read 결과입니다.
#[derive(Clone, Debug, PartialEq)]
pub struct ManifestSnapshot {
    pub manifest: ObjectManifest,
    pub hash: ManifestHash,
}

/// Object bundle이 처음으로 publish된 결과입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedObject {
    pub object_id: ObjectId,
    pub directory: PathBuf,
    pub manifest_hash: ManifestHash,
}

/// `ObjectManifest`와 immutable blob 사이의 durable filesystem boundary입니다.
///
/// 신규 object 생성과 `base_manifest_hash` compare-and-swap manifest 수정을 담당합니다.
#[derive(Clone, Debug)]
pub struct ObjectStore {
    root: PathBuf,
    staging_root: PathBuf,
    blobs: BlobStore,
    publish_lock: Arc<Mutex<()>>,
}

impl ObjectStore {
    /// object root layout을 생성하고 symlink와 file type을 검증합니다.
    ///
    /// # Errors
    ///
    /// root가 절대 경로가 아니거나 directory 생성·검증에 실패하면 오류를 반환합니다.
    pub fn open(root: impl AsRef<Path>, blobs: BlobStore) -> Result<Self, ObjectStoreError> {
        let root = root.as_ref();
        if !root.is_absolute() {
            return Err(ObjectStoreError::RelativeRoot(root.to_path_buf()));
        }

        ensure_directory(root)?;
        let staging_root = root.join(STAGING_DIRECTORY);
        ensure_directory(&staging_root)?;

        Ok(Self {
            root: root.to_path_buf(),
            staging_root,
            blobs,
            publish_lock: Arc::new(Mutex::new(())),
        })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// manifest가 참조하는 blob을 먼저 검증한 뒤 object bundle을 atomic publish합니다.
    ///
    /// # Errors
    ///
    /// 참조 blob의 hash/size가 맞지 않거나, 같은 `ObjectId`가 이미 존재하거나,
    /// staging write·sync·rename이 실패하면 오류를 반환합니다.
    pub fn create(&self, manifest: &ObjectManifest) -> Result<PublishedObject, ObjectStoreError> {
        self.create_with(manifest, persist_manifest)
    }

    /// object directory와 `object.json`을 검증하고 exact-byte manifest hash를 반환합니다.
    ///
    /// # Errors
    ///
    /// object가 없거나 symlink·비정규 파일인 경우, manifest 크기가 제한을 넘는 경우,
    /// strict JSON parse 또는 내부 `ObjectId` 일치 검증에 실패하면 오류를 반환합니다.
    pub fn read(&self, object_id: ObjectId) -> Result<ManifestSnapshot, ObjectStoreError> {
        verify_directory(&self.root)?;
        self.read_snapshot(object_id)
    }

    /// 현재 exact-byte hash가 `base_manifest_hash`와 같을 때만 manifest를 교체합니다.
    ///
    /// 새 manifest는 같은 `ObjectId`와 정확히 현재 revision + 1을 가져야 합니다.
    /// 참조하는 durable blob을 먼저 검증하고, 임시 파일을 동기화한 뒤 atomic rename합니다.
    ///
    /// # Errors
    ///
    /// base hash가 오래됐거나 revision이 연속적이지 않은 경우, blob/manifest 검증 또는
    /// filesystem 작업이 실패하면 기존 manifest를 보존하고 오류를 반환합니다.
    pub fn update(
        &self,
        manifest: &ObjectManifest,
        base_manifest_hash: ManifestHash,
    ) -> Result<ManifestSnapshot, ObjectStoreError> {
        self.update_with(manifest, base_manifest_hash, persist_manifest)
    }

    fn create_with(
        &self,
        manifest: &ObjectManifest,
        persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<PublishedObject, ObjectStoreError> {
        verify_directory(&self.root)?;
        verify_directory(&self.staging_root)?;
        self.verify_referenced_blobs(manifest)?;

        let manifest_bytes =
            serialize_manifest(manifest).map_err(ObjectStoreError::SerializeManifest)?;
        enforce_manifest_size(&manifest_bytes)?;
        let manifest_hash = ManifestHash::digest(&manifest_bytes);
        let staging = self.create_staging_directory()?;
        let result = Self::write_staging_manifest(&staging, &manifest_bytes, persist)
            .and_then(|()| self.publish(&staging, manifest.object_id(), manifest_hash));

        if result.is_err() {
            remove_staging_best_effort(&staging);
        }
        result
    }

    fn update_with(
        &self,
        manifest: &ObjectManifest,
        base_manifest_hash: ManifestHash,
        persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<ManifestSnapshot, ObjectStoreError> {
        verify_directory(&self.root)?;
        let observed = self.read_snapshot(manifest.object_id())?;
        enforce_base_hash(base_manifest_hash, observed.hash)?;
        enforce_next_revision(observed.manifest.revision(), manifest.revision())?;
        self.verify_referenced_blobs(manifest)?;
        let manifest_bytes =
            serialize_manifest(manifest).map_err(ObjectStoreError::SerializeManifest)?;
        enforce_manifest_size(&manifest_bytes)?;
        let proposed_hash = ManifestHash::digest(&manifest_bytes);

        let _guard = self
            .publish_lock
            .lock()
            .map_err(|_| ObjectStoreError::LockPoisoned)?;
        let current = self.read_snapshot(manifest.object_id())?;
        enforce_base_hash(base_manifest_hash, current.hash)?;
        enforce_next_revision(current.manifest.revision(), manifest.revision())?;

        let object_directory = self.object_directory(manifest.object_id());
        let (temporary, mut temporary_file) = create_manifest_temporary(&object_directory)?;
        let write_result =
            write_manifest_temporary(&temporary, &mut temporary_file, &manifest_bytes, persist);
        drop(temporary_file);
        let result = write_result.and_then(|()| {
            let latest = self.read_snapshot(manifest.object_id())?;
            enforce_base_hash(base_manifest_hash, latest.hash)?;
            replace_manifest(&temporary, &object_directory.join(MANIFEST_FILE_NAME))?;
            sync_directory(&object_directory)?;
            Ok(ManifestSnapshot {
                manifest: manifest.clone(),
                hash: proposed_hash,
            })
        });

        if result.is_err() {
            remove_file_best_effort(&temporary);
        }
        result
    }

    fn verify_referenced_blobs(&self, manifest: &ObjectManifest) -> Result<(), ObjectStoreError> {
        for artifact in manifest.artifacts() {
            let descriptor = artifact.blob();
            self.blobs
                .resolve_descriptor(descriptor.blob_id(), descriptor.size_bytes())
                .map_err(|source| ObjectStoreError::InvalidBlobReference {
                    object_id: manifest.object_id(),
                    source,
                })?;
        }
        Ok(())
    }

    fn create_staging_directory(&self) -> Result<PathBuf, ObjectStoreError> {
        for _ in 0..4 {
            let path = self
                .staging_root
                .join(format!("{}.object.tmp", Uuid::now_v7()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(path),
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(ObjectStoreError::Io {
                        operation: "create object staging directory",
                        path,
                        source,
                    });
                }
            }
        }
        Err(ObjectStoreError::StagingNameExhausted)
    }

    fn write_staging_manifest(
        staging: &Path,
        manifest_bytes: &[u8],
        persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<(), ObjectStoreError> {
        let path = staging.join(MANIFEST_FILE_NAME);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|source| ObjectStoreError::Io {
                operation: "create staged object manifest",
                path: path.clone(),
                source,
            })?;

        persist(&mut file, manifest_bytes).map_err(|source| ObjectStoreError::Io {
            operation: "persist staged object manifest",
            path: path.clone(),
            source,
        })?;
        file.sync_all().map_err(|source| ObjectStoreError::Io {
            operation: "sync staged object manifest",
            path,
            source,
        })?;
        drop(file);
        sync_directory(staging)
    }

    fn publish(
        &self,
        staging: &Path,
        object_id: ObjectId,
        manifest_hash: ManifestHash,
    ) -> Result<PublishedObject, ObjectStoreError> {
        let _guard = self
            .publish_lock
            .lock()
            .map_err(|_| ObjectStoreError::LockPoisoned)?;
        let destination = self.object_directory(object_id);

        match fs::symlink_metadata(&destination) {
            Ok(_) => return Err(classify_existing_target(&destination, object_id)),
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(ObjectStoreError::Io {
                    operation: "inspect object destination",
                    path: destination,
                    source,
                });
            }
        }

        if let Err(source) = fs::rename(staging, &destination) {
            if fs::symlink_metadata(&destination).is_ok() {
                return Err(classify_existing_target(&destination, object_id));
            }
            return Err(ObjectStoreError::Io {
                operation: "publish object directory",
                path: destination,
                source,
            });
        }
        sync_directory(&self.root)?;

        Ok(PublishedObject {
            object_id,
            directory: destination,
            manifest_hash,
        })
    }

    fn read_snapshot(&self, object_id: ObjectId) -> Result<ManifestSnapshot, ObjectStoreError> {
        let directory = self.object_directory(object_id);
        verify_object_directory(&directory, object_id)?;
        let path = directory.join(MANIFEST_FILE_NAME);
        let bytes = read_bounded_regular_file(&path)?;
        let manifest = serde_json::from_slice::<ObjectManifest>(&bytes)
            .map_err(|source| ObjectStoreError::InvalidManifest { object_id, source })?;
        if manifest.object_id() != object_id {
            return Err(ObjectStoreError::ObjectIdMismatch {
                expected: object_id,
                actual: manifest.object_id(),
            });
        }
        Ok(ManifestSnapshot {
            hash: ManifestHash::digest(&bytes),
            manifest,
        })
    }

    fn object_directory(&self, object_id: ObjectId) -> PathBuf {
        self.root.join(object_id.to_string())
    }
}

fn serialize_manifest(manifest: &ObjectManifest) -> Result<Vec<u8>, serde_json::Error> {
    let mut bytes = serde_json::to_vec_pretty(manifest)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn persist_manifest(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.flush()
}

fn enforce_manifest_size(bytes: &[u8]) -> Result<(), ObjectStoreError> {
    let observed = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if observed > MAX_MANIFEST_BYTES {
        return Err(ObjectStoreError::ManifestTooLarge {
            observed,
            maximum: MAX_MANIFEST_BYTES,
        });
    }
    Ok(())
}

fn enforce_base_hash(expected: ManifestHash, actual: ManifestHash) -> Result<(), ObjectStoreError> {
    if expected != actual {
        return Err(ObjectStoreError::ManifestConflict { expected, actual });
    }
    Ok(())
}

fn enforce_next_revision(current: u64, proposed: u64) -> Result<(), ObjectStoreError> {
    let expected = current
        .checked_add(1)
        .ok_or(ObjectStoreError::RevisionExhausted)?;
    if proposed != expected {
        return Err(ObjectStoreError::InvalidRevision {
            current,
            proposed,
            expected,
        });
    }
    Ok(())
}

fn verify_object_directory(path: &Path, object_id: ObjectId) -> Result<(), ObjectStoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(ObjectStoreError::SymlinkRejected(path.to_path_buf()))
        }
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(ObjectStoreError::NotDirectory(path.to_path_buf())),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            Err(ObjectStoreError::ObjectNotFound(object_id))
        }
        Err(source) => Err(ObjectStoreError::Io {
            operation: "inspect object directory",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn read_bounded_regular_file(path: &Path) -> Result<Vec<u8>, ObjectStoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| ObjectStoreError::Io {
        operation: "inspect object manifest",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(ObjectStoreError::SymlinkRejected(path.to_path_buf()));
    }
    if !metadata.is_file() {
        return Err(ObjectStoreError::NotRegularFile(path.to_path_buf()));
    }
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(ObjectStoreError::ManifestTooLarge {
            observed: metadata.len(),
            maximum: MAX_MANIFEST_BYTES,
        });
    }

    let file = File::open(path).map_err(|source| ObjectStoreError::Io {
        operation: "open object manifest",
        path: path.to_path_buf(),
        source,
    })?;
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(usize::MAX));
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| ObjectStoreError::Io {
            operation: "read object manifest",
            path: path.to_path_buf(),
            source,
        })?;
    enforce_manifest_size(&bytes)?;
    Ok(bytes)
}

fn create_manifest_temporary(object_directory: &Path) -> Result<(PathBuf, File), ObjectStoreError> {
    for _ in 0..4 {
        let path = object_directory.join(format!(".{}.manifest.tmp", Uuid::now_v7()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(ObjectStoreError::Io {
                    operation: "create manifest temporary file",
                    path,
                    source,
                });
            }
        }
    }
    Err(ObjectStoreError::ManifestTemporaryNameExhausted)
}

fn write_manifest_temporary(
    path: &Path,
    file: &mut File,
    bytes: &[u8],
    persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
) -> Result<(), ObjectStoreError> {
    persist(file, bytes).map_err(|source| ObjectStoreError::Io {
        operation: "persist manifest temporary file",
        path: path.to_path_buf(),
        source,
    })?;
    file.sync_all().map_err(|source| ObjectStoreError::Io {
        operation: "sync manifest temporary file",
        path: path.to_path_buf(),
        source,
    })
}

fn replace_manifest(temporary: &Path, target: &Path) -> Result<(), ObjectStoreError> {
    fs::rename(temporary, target).map_err(|source| ObjectStoreError::Io {
        operation: "replace object manifest",
        path: target.to_path_buf(),
        source,
    })
}

fn ensure_directory(path: &Path) -> Result<(), ObjectStoreError> {
    match fs::symlink_metadata(path) {
        Ok(_) => verify_directory(path),
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
                Err(source) => {
                    return Err(ObjectStoreError::Io {
                        operation: "create directory",
                        path: path.to_path_buf(),
                        source,
                    });
                }
            }
            verify_directory(path)
        }
        Err(source) => Err(ObjectStoreError::Io {
            operation: "inspect directory",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn verify_directory(path: &Path) -> Result<(), ObjectStoreError> {
    let metadata = fs::symlink_metadata(path).map_err(|source| ObjectStoreError::Io {
        operation: "inspect directory",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.file_type().is_symlink() {
        return Err(ObjectStoreError::SymlinkRejected(path.to_path_buf()));
    }
    if !metadata.is_dir() {
        return Err(ObjectStoreError::NotDirectory(path.to_path_buf()));
    }
    Ok(())
}

fn classify_existing_target(path: &Path, object_id: ObjectId) -> ObjectStoreError {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            ObjectStoreError::SymlinkRejected(path.to_path_buf())
        }
        Ok(_) => ObjectStoreError::ObjectAlreadyExists(object_id),
        Err(source) => ObjectStoreError::Io {
            operation: "inspect existing object destination",
            path: path.to_path_buf(),
            source,
        },
    }
}

fn remove_staging_best_effort(path: &Path) {
    if let Err(source) = fs::remove_dir_all(path)
        && source.kind() != io::ErrorKind::NotFound
    {
        warn!(
            path = %path.display(),
            error = %source,
            "failed to remove ObjectStore staging directory"
        );
    }
}

fn remove_file_best_effort(path: &Path) {
    if let Err(source) = fs::remove_file(path)
        && source.kind() != io::ErrorKind::NotFound
    {
        warn!(
            path = %path.display(),
            error = %source,
            "failed to remove ObjectStore temporary manifest"
        );
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), ObjectStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| ObjectStoreError::Io {
            operation: "sync object directory",
            path: path.to_path_buf(),
            source,
        })
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync_directory(_path: &Path) -> Result<(), ObjectStoreError> {
    Ok(())
}

#[derive(Debug, Error)]
pub enum ObjectStoreError {
    #[error("object store root must be an absolute path: {0}")]
    RelativeRoot(PathBuf),
    #[error("object store path must not be a symbolic link: {0}")]
    SymlinkRejected(PathBuf),
    #[error("object store path is not a directory: {0}")]
    NotDirectory(PathBuf),
    #[error("object store path is not a regular file: {0}")]
    NotRegularFile(PathBuf),
    #[error("object not found: {0}")]
    ObjectNotFound(ObjectId),
    #[error("object already exists: {0}")]
    ObjectAlreadyExists(ObjectId),
    #[error("manifest for object {object_id} has an invalid blob reference")]
    InvalidBlobReference {
        object_id: ObjectId,
        #[source]
        source: BlobStoreError,
    },
    #[error("failed to serialize object manifest")]
    SerializeManifest(#[source] serde_json::Error),
    #[error("object manifest for {object_id} is invalid")]
    InvalidManifest {
        object_id: ObjectId,
        #[source]
        source: serde_json::Error,
    },
    #[error("object manifest id mismatch: expected {expected}, actual {actual}")]
    ObjectIdMismatch {
        expected: ObjectId,
        actual: ObjectId,
    },
    #[error("object manifest exceeds size limit: observed {observed} bytes, maximum {maximum}")]
    ManifestTooLarge { observed: u64, maximum: u64 },
    #[error("manifest compare-and-swap conflict: expected {expected}, actual {actual}")]
    ManifestConflict {
        expected: ManifestHash,
        actual: ManifestHash,
    },
    #[error(
        "manifest revision must increment by one: current {current}, proposed {proposed}, expected {expected}"
    )]
    InvalidRevision {
        current: u64,
        proposed: u64,
        expected: u64,
    },
    #[error("manifest revision cannot be incremented beyond u64::MAX")]
    RevisionExhausted,
    #[error("object publish lock is poisoned")]
    LockPoisoned,
    #[error("could not allocate a unique object staging directory")]
    StagingNameExhausted,
    #[error("could not allocate a unique manifest temporary filename")]
    ManifestTemporaryNameExhausted,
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
        collections::BTreeMap,
        fs::{self, File},
        io::{self, Cursor, Write},
        sync::{Arc, Barrier},
        thread,
    };

    use tempfile::TempDir;

    use super::{ManifestHash, ObjectStore, ObjectStoreError};
    use crate::{
        domain::knowledge_object::{
            identity::{ArtifactId, MediaType, ObjectId},
            manifest::{
                Artifact, ArtifactRole, ArtifactSourceKind, BlobDescriptor, KnowledgeObjectType,
                ObjectManifest, ObjectOrigin, Timestamp,
            },
        },
        infrastructure::blob_store::BlobStore,
    };

    const MAX_BLOB_BYTES: u64 = 1024 * 1024;

    fn stores(temp: &TempDir) -> (BlobStore, ObjectStore) {
        let blobs = BlobStore::open(temp.path().join("blobs"), MAX_BLOB_BYTES).expect("open blobs");
        let objects =
            ObjectStore::open(temp.path().join("objects"), blobs.clone()).expect("open objects");
        (blobs, objects)
    }

    fn manifest(
        object_id: ObjectId,
        blob_id: crate::domain::knowledge_object::identity::BlobId,
        size_bytes: u64,
    ) -> ObjectManifest {
        let timestamp = Timestamp::parse("2026-07-28T12:00:03+09:00").expect("timestamp");
        let artifact = Artifact::try_new(
            ArtifactId::generate(),
            ArtifactRole::OriginalAudio,
            ArtifactSourceKind::Original,
            BlobDescriptor::new(
                blob_id,
                MediaType::parse("audio/webm").expect("media type"),
                size_bytes,
            ),
            timestamp,
            None,
        )
        .expect("artifact");
        ObjectManifest::try_new(
            1,
            object_id,
            KnowledgeObjectType::VoiceNote,
            1,
            "음성 메모".to_owned(),
            vec!["voice".to_owned()],
            timestamp,
            timestamp,
            timestamp,
            ObjectOrigin::try_new("test-client".to_owned(), "test-device".to_owned())
                .expect("origin"),
            vec![artifact],
            BTreeMap::new(),
        )
        .expect("manifest")
    }

    fn staging_entries(store: &ObjectStore) -> usize {
        fs::read_dir(store.root().join(".staging"))
            .expect("read staging")
            .count()
    }

    fn revised(manifest: &ObjectManifest, title: &str, revision: u64) -> ObjectManifest {
        ObjectManifest::try_new(
            manifest.schema_version(),
            manifest.object_id(),
            manifest.object_type(),
            revision,
            title.to_owned(),
            manifest.tags().to_vec(),
            manifest.captured_at(),
            manifest.received_at(),
            manifest.updated_at(),
            manifest.origin().clone(),
            manifest.artifacts().to_vec(),
            manifest.extensions().clone(),
        )
        .expect("revised manifest")
    }

    fn temporary_manifest_entries(store: &ObjectStore, object_id: ObjectId) -> usize {
        fs::read_dir(store.root().join(object_id.to_string()))
            .expect("read object directory")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".manifest.tmp")
            })
            .count()
    }

    #[test]
    fn open_creates_object_staging_layout_and_rejects_invalid_roots() {
        let temp = TempDir::new().expect("tempdir");
        let blobs = BlobStore::open(temp.path().join("blobs"), MAX_BLOB_BYTES).expect("open blobs");
        let store =
            ObjectStore::open(temp.path().join("objects"), blobs.clone()).expect("open objects");
        assert!(store.root().join(".staging").is_dir());
        assert!(matches!(
            ObjectStore::open("relative/objects", blobs.clone()),
            Err(ObjectStoreError::RelativeRoot(_))
        ));

        let file = temp.path().join("file");
        fs::write(&file, b"not a directory").expect("write file");
        assert!(matches!(
            ObjectStore::open(&file, blobs),
            Err(ObjectStoreError::NotDirectory(path)) if path == file
        ));
    }

    #[test]
    fn manifest_hash_uses_canonical_sha256_tokens() {
        let hash = ManifestHash::digest(b"object manifest");
        assert_eq!(
            ManifestHash::parse(&hash.to_string()).expect("parse manifest hash"),
            hash
        );
        assert!(ManifestHash::parse("sha256:ABC").is_err());
    }

    #[test]
    fn create_verifies_blob_then_atomically_publishes_manifest() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let content = b"voice object original";
        let stored = blobs.store(Cursor::new(content)).expect("store blob");
        let manifest = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);

        let published = objects.create(&manifest).expect("publish object");
        let bytes =
            fs::read(published.directory.join("object.json")).expect("read published manifest");
        let restored: ObjectManifest =
            serde_json::from_slice(&bytes).expect("parse published manifest");

        assert_eq!(published.object_id, manifest.object_id());
        assert_eq!(restored, manifest);
        assert!(bytes.ends_with(b"\n"));
        assert_eq!(published.manifest_hash, ManifestHash::digest(&bytes));
        assert_eq!(
            objects.read(manifest.object_id()).expect("read object"),
            super::ManifestSnapshot {
                manifest: manifest.clone(),
                hash: published.manifest_hash,
            }
        );
        assert_eq!(staging_entries(&objects), 0);
    }

    #[test]
    fn read_rejects_missing_invalid_and_mismatched_manifests() {
        let temp = TempDir::new().expect("tempdir");
        let (_blobs, objects) = stores(&temp);
        let missing_id = ObjectId::generate();
        assert!(matches!(
            objects.read(missing_id),
            Err(ObjectStoreError::ObjectNotFound(id)) if id == missing_id
        ));

        let invalid_id = ObjectId::generate();
        let invalid_directory = objects.root().join(invalid_id.to_string());
        fs::create_dir(&invalid_directory).expect("create invalid object");
        fs::write(invalid_directory.join("object.json"), b"not json").expect("invalid manifest");
        assert!(matches!(
            objects.read(invalid_id),
            Err(ObjectStoreError::InvalidManifest { object_id, .. }) if object_id == invalid_id
        ));

        let oversized_id = ObjectId::generate();
        let oversized_directory = objects.root().join(oversized_id.to_string());
        fs::create_dir(&oversized_directory).expect("create oversized object");
        File::create(oversized_directory.join("object.json"))
            .expect("create oversized manifest")
            .set_len(super::MAX_MANIFEST_BYTES + 1)
            .expect("expand manifest");
        assert!(matches!(
            objects.read(oversized_id),
            Err(ObjectStoreError::ManifestTooLarge {
                observed,
                maximum
            }) if observed == super::MAX_MANIFEST_BYTES + 1
                && maximum == super::MAX_MANIFEST_BYTES
        ));

        let (blobs, _) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"mismatch")).expect("blob");
        let actual_id = ObjectId::generate();
        let expected_id = ObjectId::generate();
        let mismatched = manifest(actual_id, stored.blob_id, stored.size_bytes);
        let expected_directory = objects.root().join(expected_id.to_string());
        fs::create_dir(&expected_directory).expect("create mismatch object");
        fs::write(
            expected_directory.join("object.json"),
            serde_json::to_vec(&mismatched).expect("serialize mismatch"),
        )
        .expect("write mismatch");
        assert!(matches!(
            objects.read(expected_id),
            Err(ObjectStoreError::ObjectIdMismatch { expected, actual })
                if expected == expected_id && actual == actual_id
        ));
    }

    #[test]
    fn update_with_matching_hash_replaces_manifest_and_increments_revision() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let initial = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&initial).expect("create");
        let updated = revised(&initial, "수정된 음성 메모", 2);

        let snapshot = objects
            .update(&updated, published.manifest_hash)
            .expect("CAS update");

        assert_eq!(snapshot.manifest, updated);
        assert_ne!(snapshot.hash, published.manifest_hash);
        assert_eq!(
            objects.read(initial.object_id()).expect("read updated"),
            snapshot
        );
        assert_eq!(temporary_manifest_entries(&objects, initial.object_id()), 0);
    }

    #[test]
    fn stale_hash_and_invalid_revision_preserve_current_manifest() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let initial = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&initial).expect("create");
        let invalid_revision = revised(&initial, "revision skipped", 3);

        assert!(matches!(
            objects.update(&invalid_revision, published.manifest_hash),
            Err(ObjectStoreError::InvalidRevision {
                current: 1,
                proposed: 3,
                expected: 2
            })
        ));

        let valid = revised(&initial, "valid update", 2);
        let current = objects
            .update(&valid, published.manifest_hash)
            .expect("valid update");
        let stale = revised(&valid, "stale overwrite", 3);
        assert!(matches!(
            objects.update(&stale, published.manifest_hash),
            Err(ObjectStoreError::ManifestConflict { actual, .. }) if actual == current.hash
        ));
        assert_eq!(
            objects.read(initial.object_id()).expect("preserved"),
            current
        );
        assert_eq!(temporary_manifest_entries(&objects, initial.object_id()), 0);
    }

    #[test]
    fn update_rejects_missing_blob_before_writing_temporary_manifest() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let initial = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&initial).expect("create");
        let replacement = manifest(
            initial.object_id(),
            crate::domain::knowledge_object::identity::BlobId::digest(b"missing replacement"),
            19,
        );
        let replacement = revised(&replacement, "missing blob", 2);

        assert!(matches!(
            objects.update(&replacement, published.manifest_hash),
            Err(ObjectStoreError::InvalidBlobReference { .. })
        ));
        assert_eq!(
            objects
                .read(initial.object_id())
                .expect("initial preserved"),
            super::ManifestSnapshot {
                manifest: initial.clone(),
                hash: published.manifest_hash,
            }
        );
        assert_eq!(temporary_manifest_entries(&objects, initial.object_id()), 0);
    }

    #[test]
    fn failed_update_write_preserves_manifest_and_cleans_temporary_file() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let initial = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&initial).expect("create");
        let updated = revised(&initial, "failed update", 2);

        let result = objects.update_with(&updated, published.manifest_hash, |file, bytes| {
            file.write_all(&bytes[..8])?;
            Err(io::Error::other("injected update failure"))
        });

        assert!(matches!(result, Err(ObjectStoreError::Io { .. })));
        assert_eq!(
            objects
                .read(initial.object_id())
                .expect("initial preserved"),
            super::ManifestSnapshot {
                manifest: initial.clone(),
                hash: published.manifest_hash,
            }
        );
        assert_eq!(temporary_manifest_entries(&objects, initial.object_id()), 0);
    }

    #[test]
    fn concurrent_updates_with_one_base_hash_allow_one_success() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let initial = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&initial).expect("create");
        let objects = Arc::new(objects);
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();

        for index in 0..8 {
            let candidate = revised(&initial, &format!("candidate {index}"), 2);
            let objects = Arc::clone(&objects);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                objects.update(&candidate, published.manifest_hash)
            }));
        }

        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join update"))
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(ObjectStoreError::ManifestConflict { .. })))
                .count(),
            7
        );
        let current = objects.read(initial.object_id()).expect("current");
        assert_eq!(current.manifest.revision(), 2);
        assert_eq!(temporary_manifest_entries(&objects, initial.object_id()), 0);
    }

    #[test]
    fn missing_or_wrong_size_blob_prevents_any_object_staging() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let content = b"known original";
        let stored = blobs.store(Cursor::new(content)).expect("store blob");

        let wrong_size = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes + 1);
        assert!(matches!(
            objects.create(&wrong_size),
            Err(ObjectStoreError::InvalidBlobReference { .. })
        ));

        let missing = manifest(
            ObjectId::generate(),
            crate::domain::knowledge_object::identity::BlobId::digest(b"missing"),
            7,
        );
        assert!(matches!(
            objects.create(&missing),
            Err(ObjectStoreError::InvalidBlobReference { .. })
        ));
        assert_eq!(staging_entries(&objects), 0);
        assert_eq!(
            fs::read_dir(objects.root())
                .expect("read object root")
                .count(),
            1
        );
    }

    #[test]
    fn duplicate_object_id_is_a_conflict_and_never_replaces_manifest() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let first_blob = blobs.store(Cursor::new(b"first")).expect("first blob");
        let second_blob = blobs.store(Cursor::new(b"second")).expect("second blob");
        let object_id = ObjectId::generate();
        let first = manifest(object_id, first_blob.blob_id, first_blob.size_bytes);
        let second = manifest(object_id, second_blob.blob_id, second_blob.size_bytes);

        let published = objects.create(&first).expect("first object");
        let original = fs::read(published.directory.join("object.json")).expect("read original");
        assert!(matches!(
            objects.create(&second),
            Err(ObjectStoreError::ObjectAlreadyExists(id)) if id == object_id
        ));
        assert_eq!(
            fs::read(published.directory.join("object.json")).expect("read preserved"),
            original
        );
        assert_eq!(staging_entries(&objects), 0);
    }

    #[test]
    fn manifest_write_failure_removes_partial_staging_directory() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let manifest = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);

        let result = objects.create_with(&manifest, |file, bytes| {
            file.write_all(&bytes[..8])?;
            Err(io::Error::other("injected persistence failure"))
        });
        assert!(matches!(result, Err(ObjectStoreError::Io { .. })));
        assert_eq!(staging_entries(&objects), 0);
        assert!(
            !objects
                .root()
                .join(manifest.object_id().to_string())
                .exists()
        );
    }

    #[test]
    fn concurrent_same_object_id_allows_exactly_one_publish() {
        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"concurrent")).expect("blob");
        let manifest = Arc::new(manifest(
            ObjectId::generate(),
            stored.blob_id,
            stored.size_bytes,
        ));
        let objects = Arc::new(objects);
        let barrier = Arc::new(Barrier::new(8));
        let mut handles = Vec::new();

        for _ in 0..8 {
            let manifest = Arc::clone(&manifest);
            let objects = Arc::clone(&objects);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                objects.create(&manifest)
            }));
        }

        let results: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().expect("join writer"))
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(ObjectStoreError::ObjectAlreadyExists(_))))
                .count(),
            7
        );
        assert_eq!(staging_entries(&objects), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_root_and_destination_are_rejected() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().expect("tempdir");
        let blobs = BlobStore::open(temp.path().join("blobs"), MAX_BLOB_BYTES).expect("open blobs");
        let real_root = temp.path().join("real-objects");
        fs::create_dir(&real_root).expect("create real root");
        let linked_root = temp.path().join("linked-objects");
        symlink(&real_root, &linked_root).expect("symlink root");
        assert!(matches!(
            ObjectStore::open(&linked_root, blobs.clone()),
            Err(ObjectStoreError::SymlinkRejected(path)) if path == linked_root
        ));

        let objects =
            ObjectStore::open(temp.path().join("objects"), blobs.clone()).expect("objects");
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let manifest = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let outside = temp.path().join("outside");
        fs::create_dir(&outside).expect("outside");
        let destination = objects.root().join(manifest.object_id().to_string());
        symlink(&outside, &destination).expect("destination symlink");

        assert!(matches!(
            objects.create(&manifest),
            Err(ObjectStoreError::SymlinkRejected(path)) if path == destination
        ));
        assert_eq!(staging_entries(&objects), 0);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_manifest_is_rejected_without_following_it() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().expect("tempdir");
        let (blobs, objects) = stores(&temp);
        let stored = blobs.store(Cursor::new(b"original")).expect("blob");
        let manifest = manifest(ObjectId::generate(), stored.blob_id, stored.size_bytes);
        let published = objects.create(&manifest).expect("create");
        let manifest_path = published.directory.join("object.json");
        let outside = temp.path().join("outside.json");
        fs::rename(&manifest_path, &outside).expect("move manifest outside");
        symlink(&outside, &manifest_path).expect("symlink manifest");

        assert!(matches!(
            objects.read(manifest.object_id()),
            Err(ObjectStoreError::SymlinkRejected(path)) if path == manifest_path
        ));
    }
}
