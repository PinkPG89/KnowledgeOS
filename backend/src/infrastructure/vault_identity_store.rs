use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use fs4::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::domain::knowledge_object::identity::{KeyId, VaultId};

const FILE_NAME: &str = "vault-identity.json";
const LOCK_FILE_NAME: &str = "vault-identity.lock";
const SCHEMA_VERSION: u32 = 1;
const MAX_RECORD_BYTES: u64 = 4 * 1024;
const BINDING_PREFIX: &str = "sha256:";

/// state root에 영구 저장되는 active Vault의 non-secret identity입니다.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActiveVaultIdentity {
    vault_id: VaultId,
    provisioning_token_id: KeyId,
}

impl ActiveVaultIdentity {
    #[must_use]
    pub const fn vault_id(&self) -> VaultId {
        self.vault_id
    }

    #[must_use]
    pub const fn provisioning_token_id(&self) -> KeyId {
        self.provisioning_token_id
    }
}

/// 한 state root가 정확히 한 canonical Vault와 동일한 stable identity를 사용하도록 강제합니다.
#[derive(Clone, Debug)]
pub struct VaultIdentityStore {
    state_root: PathBuf,
    record_path: PathBuf,
    lock_path: PathBuf,
    vault_binding: String,
}

impl VaultIdentityStore {
    /// state root와 현재 canonical Vault path를 검증해 identity store를 준비합니다.
    ///
    /// # Errors
    ///
    /// state root가 안전한 directory가 아니거나 identity path가 symlink이면 거부합니다.
    pub fn open(
        state_root: impl AsRef<Path>,
        canonical_vault_path: impl AsRef<Path>,
    ) -> Result<Self, VaultIdentityStoreError> {
        let state_root = prepare_state_root(state_root.as_ref())?;
        let canonical_vault_path =
            fs::canonicalize(canonical_vault_path.as_ref()).map_err(|source| {
                VaultIdentityStoreError::Io {
                    path: canonical_vault_path.as_ref().to_path_buf(),
                    source,
                }
            })?;
        let metadata =
            fs::metadata(&canonical_vault_path).map_err(|source| VaultIdentityStoreError::Io {
                path: canonical_vault_path.clone(),
                source,
            })?;
        if !metadata.is_dir() {
            return Err(VaultIdentityStoreError::VaultPathNotDirectory);
        }

        let record_path = state_root.join(FILE_NAME);
        let lock_path = state_root.join(LOCK_FILE_NAME);
        reject_symlink_if_present(&record_path)?;
        prepare_lock_file(&lock_path)?;
        Ok(Self {
            state_root,
            record_path,
            lock_path,
            vault_binding: path_binding(&canonical_vault_path),
        })
    }

    #[must_use]
    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    #[must_use]
    pub fn record_path(&self) -> &Path {
        &self.record_path
    }

    /// 기존 identity를 검증해 읽거나, 없으면 create-only로 새 identity를 publish합니다.
    ///
    /// 동시에 여러 프로세스가 최초 실행돼도 `create_new`에서 한 record만 승리하고 나머지는 그
    /// record를 읽습니다. 기존 record 손상이나 Vault binding 불일치는 자동 교체하지 않습니다.
    ///
    /// # Errors
    ///
    /// record I/O, schema, identity 또는 Vault binding 검증이 실패하면 fail-closed합니다.
    pub fn load_or_create(&self) -> Result<ActiveVaultIdentity, VaultIdentityStoreError> {
        let lock_file = open_lock_file(&self.lock_path)?;
        FileExt::lock(&lock_file).map_err(|source| VaultIdentityStoreError::Io {
            path: self.lock_path.clone(),
            source,
        })?;
        match self.load_unlocked() {
            Ok(identity) => return Ok(identity),
            Err(VaultIdentityStoreError::RecordMissing) => {}
            Err(error) => return Err(error),
        }

        let stored = StoredVaultIdentity {
            schema_version: SCHEMA_VERSION,
            vault_id: VaultId::generate(),
            provisioning_token_id: KeyId::generate(),
            vault_binding: self.vault_binding.clone(),
        };
        let mut encoded =
            serde_json::to_vec_pretty(&stored).map_err(VaultIdentityStoreError::Serialize)?;
        encoded.push(b'\n');

        match open_identity_create_new(&self.record_path) {
            Ok(mut file) => {
                if let Err(source) = write_identity(&mut file, &encoded) {
                    return Err(VaultIdentityStoreError::Io {
                        path: self.record_path.clone(),
                        source,
                    });
                }
                sync_directory(&self.state_root)?;
                Ok(stored.into_identity())
            }
            Err(source) if source.kind() == io::ErrorKind::AlreadyExists => self.load_unlocked(),
            Err(source) => Err(VaultIdentityStoreError::Io {
                path: self.record_path.clone(),
                source,
            }),
        }
    }

    /// # Errors
    ///
    /// record가 없거나 안전하게 읽고 검증할 수 없으면 오류를 반환합니다.
    pub fn load(&self) -> Result<ActiveVaultIdentity, VaultIdentityStoreError> {
        let lock_file = open_lock_file(&self.lock_path)?;
        FileExt::lock_shared(&lock_file).map_err(|source| VaultIdentityStoreError::Io {
            path: self.lock_path.clone(),
            source,
        })?;
        self.load_unlocked()
    }

    fn load_unlocked(&self) -> Result<ActiveVaultIdentity, VaultIdentityStoreError> {
        reject_symlink_if_present(&self.record_path)?;
        let file = File::open(&self.record_path).map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                VaultIdentityStoreError::RecordMissing
            } else {
                VaultIdentityStoreError::Io {
                    path: self.record_path.clone(),
                    source,
                }
            }
        })?;
        let metadata = file
            .metadata()
            .map_err(|source| VaultIdentityStoreError::Io {
                path: self.record_path.clone(),
                source,
            })?;
        if !metadata.is_file() {
            return Err(VaultIdentityStoreError::RecordNotFile);
        }
        reject_symlink_if_present(&self.record_path)?;

        let mut encoded = Vec::new();
        file.take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut encoded)
            .map_err(|source| VaultIdentityStoreError::Io {
                path: self.record_path.clone(),
                source,
            })?;
        if encoded.len() as u64 > MAX_RECORD_BYTES {
            return Err(VaultIdentityStoreError::RecordTooLarge);
        }
        let stored: StoredVaultIdentity =
            serde_json::from_slice(&encoded).map_err(VaultIdentityStoreError::InvalidRecord)?;
        if stored.schema_version != SCHEMA_VERSION {
            return Err(VaultIdentityStoreError::UnsupportedSchemaVersion(
                stored.schema_version,
            ));
        }
        if stored.vault_binding != self.vault_binding {
            return Err(VaultIdentityStoreError::VaultBindingMismatch);
        }
        Ok(stored.into_identity())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredVaultIdentity {
    schema_version: u32,
    vault_id: VaultId,
    provisioning_token_id: KeyId,
    vault_binding: String,
}

impl StoredVaultIdentity {
    fn into_identity(self) -> ActiveVaultIdentity {
        ActiveVaultIdentity {
            vault_id: self.vault_id,
            provisioning_token_id: self.provisioning_token_id,
        }
    }
}

fn prepare_state_root(configured: &Path) -> Result<PathBuf, VaultIdentityStoreError> {
    match fs::metadata(configured) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(VaultIdentityStoreError::StateRootNotDirectory);
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(configured).map_err(|source| VaultIdentityStoreError::Io {
                path: configured.to_path_buf(),
                source,
            })?;
        }
        Err(source) => {
            return Err(VaultIdentityStoreError::Io {
                path: configured.to_path_buf(),
                source,
            });
        }
    }
    let canonical = fs::canonicalize(configured).map_err(|source| VaultIdentityStoreError::Io {
        path: configured.to_path_buf(),
        source,
    })?;
    fs::read_dir(&canonical).map_err(|source| VaultIdentityStoreError::Io {
        path: canonical.clone(),
        source,
    })?;
    Ok(canonical)
}

fn open_identity_create_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn prepare_lock_file(path: &Path) -> Result<(), VaultIdentityStoreError> {
    let file = open_lock_file(path)?;
    set_private_permissions(path, &file)
}

fn open_lock_file(path: &Path) -> Result<File, VaultIdentityStoreError> {
    reject_symlink_if_present(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(path)
        .map_err(|source| VaultIdentityStoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if !file
        .metadata()
        .map_err(|source| VaultIdentityStoreError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .is_file()
    {
        return Err(VaultIdentityStoreError::RecordNotFile);
    }
    reject_symlink_if_present(path)?;
    Ok(file)
}

#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn set_private_permissions(path: &Path, file: &File) -> Result<(), VaultIdentityStoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = file
            .metadata()
            .map_err(|source| VaultIdentityStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .permissions();
        permissions.set_mode(0o600);
        file.set_permissions(permissions)
            .map_err(|source| VaultIdentityStoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, file);
    }
    Ok(())
}

fn write_identity(file: &mut File, encoded: &[u8]) -> io::Result<()> {
    file.write_all(encoded)?;
    file.sync_all()
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), VaultIdentityStoreError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|source| VaultIdentityStoreError::Io {
            path: path.to_path_buf(),
            source,
        })
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn sync_directory(_path: &Path) -> Result<(), VaultIdentityStoreError> {
    Ok(())
}

fn reject_symlink_if_present(path: &Path) -> Result<(), VaultIdentityStoreError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(VaultIdentityStoreError::SymlinkNotAllowed)
        }
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(VaultIdentityStoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn path_binding(path: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"knowledgeos:vault-path-binding:v1\0");
    update_path_digest(&mut hasher, path);
    format!("{BINDING_PREFIX}{}", hex::encode(hasher.finalize()))
}

#[cfg(unix)]
fn update_path_digest(hasher: &mut Sha256, path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    hasher.update(path.as_os_str().as_bytes());
}

#[cfg(windows)]
fn update_path_digest(hasher: &mut Sha256, path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    for unit in path.as_os_str().encode_wide() {
        hasher.update(unit.to_le_bytes());
    }
}

#[cfg(not(any(unix, windows)))]
fn update_path_digest(hasher: &mut Sha256, path: &Path) {
    hasher.update(path.as_os_str().to_string_lossy().as_bytes());
}

#[derive(Debug, Error)]
pub enum VaultIdentityStoreError {
    #[error("Vault identity state root is not a directory")]
    StateRootNotDirectory,
    #[error("active Vault path is not a directory")]
    VaultPathNotDirectory,
    #[error("Vault identity path must not be a symbolic link")]
    SymlinkNotAllowed,
    #[error("Vault identity record is not a regular file")]
    RecordNotFile,
    #[error("Vault identity record is missing")]
    RecordMissing,
    #[error("Vault identity record exceeds its size limit")]
    RecordTooLarge,
    #[error("Vault identity filesystem operation failed for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("Vault identity serialization failed: {0}")]
    Serialize(#[source] serde_json::Error),
    #[error("Vault identity record is invalid: {0}")]
    InvalidRecord(#[source] serde_json::Error),
    #[error("Vault identity schema version is unsupported: {0}")]
    UnsupportedSchemaVersion(u32),
    #[error("Vault identity record belongs to a different canonical Vault")]
    VaultBindingMismatch,
}

#[cfg(test)]
mod tests {
    use std::{fs, sync::Arc, thread};

    use tempfile::TempDir;

    use super::{VaultIdentityStore, VaultIdentityStoreError};

    fn roots() -> (TempDir, TempDir) {
        (
            TempDir::new().expect("state root"),
            TempDir::new().expect("vault root"),
        )
    }

    #[test]
    fn creates_private_identity_once_and_reloads_stable_ids() {
        let (state, vault) = roots();
        let store = VaultIdentityStore::open(state.path(), vault.path()).expect("store");
        let created = store.load_or_create().expect("create");
        let loaded = store.load_or_create().expect("reload");
        assert_eq!(created, loaded);
        assert!(store.record_path().starts_with(store.state_root()));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(store.record_path())
                    .expect("metadata")
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn same_state_root_rejects_a_different_vault_without_replacing_record() {
        let state = TempDir::new().expect("state");
        let first_vault = TempDir::new().expect("first Vault");
        let second_vault = TempDir::new().expect("second Vault");
        let first = VaultIdentityStore::open(state.path(), first_vault.path()).expect("first");
        let identity = first.load_or_create().expect("identity");
        let bytes = fs::read(first.record_path()).expect("record");

        let second = VaultIdentityStore::open(state.path(), second_vault.path()).expect("second");
        assert!(matches!(
            second.load_or_create(),
            Err(VaultIdentityStoreError::VaultBindingMismatch)
        ));
        assert_eq!(fs::read(first.record_path()).expect("record"), bytes);
        assert_eq!(first.load().expect("original"), identity);
    }

    #[test]
    fn invalid_schema_and_unknown_fields_fail_closed() {
        for content in [
            br#"{"schema_version":2,"vault_id":"invalid"}"#.as_slice(),
            br#"{"schema_version":1,"unexpected":true}"#.as_slice(),
        ] {
            let (state, vault) = roots();
            let store = VaultIdentityStore::open(state.path(), vault.path()).expect("store");
            fs::write(store.record_path(), content).expect("write invalid");
            assert!(store.load_or_create().is_err());
            assert_eq!(fs::read(store.record_path()).expect("unchanged"), content);
        }
    }

    #[test]
    fn oversized_record_fails_closed() {
        let (state, vault) = roots();
        let store = VaultIdentityStore::open(state.path(), vault.path()).expect("store");
        fs::write(store.record_path(), vec![b'x'; 4097]).expect("oversized");
        assert!(matches!(
            store.load(),
            Err(VaultIdentityStoreError::RecordTooLarge)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_record_and_lock_are_rejected() {
        use std::os::unix::fs::symlink;

        let (state, vault) = roots();
        let target = state.path().join("target");
        fs::write(&target, b"target").expect("target");
        symlink(&target, state.path().join("vault-identity.json")).expect("record symlink");
        assert!(matches!(
            VaultIdentityStore::open(state.path(), vault.path()),
            Err(VaultIdentityStoreError::SymlinkNotAllowed)
        ));

        fs::remove_file(state.path().join("vault-identity.json")).expect("remove record link");
        symlink(&target, state.path().join("vault-identity.lock")).expect("lock symlink");
        assert!(matches!(
            VaultIdentityStore::open(state.path(), vault.path()),
            Err(VaultIdentityStoreError::SymlinkNotAllowed)
        ));
    }

    #[test]
    fn concurrent_stores_converge_on_one_identity() {
        let (state, vault) = roots();
        let first = Arc::new(VaultIdentityStore::open(state.path(), vault.path()).expect("first"));
        let second =
            Arc::new(VaultIdentityStore::open(state.path(), vault.path()).expect("second"));
        let handles = [first, second]
            .into_iter()
            .map(|store| thread::spawn(move || store.load_or_create().expect("identity")))
            .collect::<Vec<_>>();
        let identities = handles
            .into_iter()
            .map(|handle| handle.join().expect("thread"))
            .collect::<Vec<_>>();
        assert_eq!(identities[0], identities[1]);
    }
}
