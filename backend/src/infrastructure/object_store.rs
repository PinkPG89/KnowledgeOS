use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use thiserror::Error;
use tracing::warn;
use uuid::Uuid;

use crate::domain::knowledge_object::{identity::ObjectId, manifest::ObjectManifest};

use super::blob_store::{BlobStore, BlobStoreError};

const MANIFEST_FILE_NAME: &str = "object.json";
const STAGING_DIRECTORY: &str = ".staging";

/// Object bundle이 처음으로 publish된 결과입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedObject {
    pub object_id: ObjectId,
    pub directory: PathBuf,
}

/// `ObjectManifest`와 immutable blob 사이의 durable filesystem boundary입니다.
///
/// 이 단계의 adapter는 신규 object 생성만 담당합니다. 수정과
/// `base_manifest_hash` compare-and-swap은 별도 update 경계에서 구현합니다.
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
        let staging = self.create_staging_directory()?;
        let result = Self::write_staging_manifest(&staging, &manifest_bytes, persist)
            .and_then(|()| self.publish(&staging, manifest.object_id()));

        if result.is_err() {
            remove_staging_best_effort(&staging);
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
    #[error("object publish lock is poisoned")]
    LockPoisoned,
    #[error("could not allocate a unique object staging directory")]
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
        collections::BTreeMap,
        fs,
        io::{self, Cursor, Write},
        sync::{Arc, Barrier},
        thread,
    };

    use tempfile::TempDir;

    use super::{ObjectStore, ObjectStoreError};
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
        assert_eq!(staging_entries(&objects), 0);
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
}
