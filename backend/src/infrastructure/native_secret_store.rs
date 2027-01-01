//! 서드파티 `keyring` 크레이트를 대체하는 플랫폼별 네이티브 비밀 저장소 백엔드입니다.
//!
//! - **Linux**: 전용 `0700` 디렉터리·`0600` 원자 파일 저장소(심볼릭 링크·권한 과다 fail-closed,
//!   `KNOWLEDGEOS_KEYSTORE_MASTER_KEY_FILE` 설정 시 `ChaCha20Poly1305` AEAD 봉투 암호화 + AAD 바인딩).
//! - **Windows**: Microsoft 공식 `windows-sys` 기반 `knowledgeos-win-cred`를 통해
//!   Windows Credential Manager(`CredReadW`/`CredWriteW`/`CredDeleteW`)를 직접 호출합니다.
//! - **기타 OS(macOS 등)**: 기존 정책대로 `UnsupportedPlatform`으로 fail-closed합니다.

#[cfg(target_os = "linux")]
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::Payload};
#[cfg(target_os = "linux")]
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

#[cfg(target_os = "linux")]
const KEYSTORE_DIR_ENV: &str = "KNOWLEDGEOS_KEYSTORE_DIR";
#[cfg(target_os = "linux")]
const MASTER_KEY_FILE_ENV: &str = "KNOWLEDGEOS_KEYSTORE_MASTER_KEY_FILE";
#[cfg(target_os = "linux")]
const KEYSTORE_SUBDIR: &str = "keystore";
#[cfg(target_os = "linux")]
const RAW_MAGIC: &[u8; 5] = b"KOSR1";
#[cfg(target_os = "linux")]
const AEAD_MAGIC: &[u8; 5] = b"KOSK1";
#[cfg(target_os = "linux")]
const NONCE_BYTES: usize = 12;
#[cfg(target_os = "linux")]
const MASTER_KEY_BYTES: usize = 32;
#[cfg(target_os = "linux")]
const MAX_SECRET_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeSecretError {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Missing,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    LockedOrDenied,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    InvalidLocator,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    InvalidStoredSecret,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    PlatformFailure,
    #[cfg(not(target_os = "linux"))]
    UnsupportedPlatform,
}

pub(crate) fn read_secret(
    state_root: Option<&std::path::Path>,
    service: &str,
    account: &str,
) -> Result<Zeroizing<Vec<u8>>, NativeSecretError> {
    #[cfg(target_os = "linux")]
    {
        linux::read_secret(state_root, service, account)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = state_root;
        knowledgeos_win_cred::read_secret(service, account).map_err(map_win_cred_error)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (state_root, service, account);
        Err(NativeSecretError::UnsupportedPlatform)
    }
}

pub(crate) fn write_secret(
    state_root: Option<&std::path::Path>,
    service: &str,
    account: &str,
    material: &[u8],
) -> Result<(), NativeSecretError> {
    #[cfg(target_os = "linux")]
    {
        linux::write_secret(state_root, service, account, material)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = state_root;
        knowledgeos_win_cred::write_secret(service, account, material).map_err(map_win_cred_error)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (state_root, service, account, material);
        Err(NativeSecretError::UnsupportedPlatform)
    }
}

pub(crate) fn delete_secret(
    state_root: Option<&std::path::Path>,
    service: &str,
    account: &str,
) -> Result<(), NativeSecretError> {
    #[cfg(target_os = "linux")]
    {
        linux::delete_secret(state_root, service, account)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = state_root;
        knowledgeos_win_cred::delete_secret(service, account).map_err(map_win_cred_error)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (state_root, service, account);
        Err(NativeSecretError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
const fn map_win_cred_error(err: knowledgeos_win_cred::WinCredError) -> NativeSecretError {
    match err {
        knowledgeos_win_cred::WinCredError::NotFound => NativeSecretError::Missing,
        knowledgeos_win_cred::WinCredError::AccessDenied => NativeSecretError::LockedOrDenied,
        knowledgeos_win_cred::WinCredError::InvalidLocator => NativeSecretError::InvalidLocator,
        knowledgeos_win_cred::WinCredError::InvalidSecretLength => {
            NativeSecretError::InvalidStoredSecret
        }
        knowledgeos_win_cred::WinCredError::PlatformFailure => NativeSecretError::PlatformFailure,
        knowledgeos_win_cred::WinCredError::UnsupportedPlatform => {
            NativeSecretError::UnsupportedPlatform
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{
        AEAD_MAGIC, ChaCha20Poly1305, Digest, DirBuilder, DirBuilderExt, KEYSTORE_DIR_ENV,
        KEYSTORE_SUBDIR, KeyInit, MASTER_KEY_BYTES, MASTER_KEY_FILE_ENV, MAX_SECRET_BYTES,
        NONCE_BYTES, NativeSecretError, Nonce, OpenOptions, OpenOptionsExt, Path, PathBuf, Payload,
        PermissionsExt, RAW_MAGIC, Sha256, Write, Zeroizing, env, fs, io,
    };
    use chacha20poly1305::aead::Aead;

    pub(super) fn read_secret(
        state_root: Option<&Path>,
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, NativeSecretError> {
        let aad = build_aad(service, account)?;
        let dir = resolve_keystore_dir(state_root)?;
        if !dir_exists_and_secure(&dir)? {
            return Err(NativeSecretError::Missing);
        }
        let path = entry_path(&dir, &aad);
        verify_secret_file(&path)?;

        let bytes = Zeroizing::new(fs::read(&path).map_err(|err| map_io_error(&err))?);
        let master_key = load_optional_master_key()?;
        decode_record(&bytes, &aad, master_key.as_ref())
    }

    pub(super) fn write_secret(
        state_root: Option<&Path>,
        service: &str,
        account: &str,
        material: &[u8],
    ) -> Result<(), NativeSecretError> {
        if material.len() > MAX_SECRET_BYTES {
            return Err(NativeSecretError::InvalidStoredSecret);
        }
        let aad = build_aad(service, account)?;
        let dir = resolve_keystore_dir(state_root)?;
        ensure_secure_dir(&dir)?;

        let path = entry_path(&dir, &aad);
        reject_symlink(&path)?;
        let master_key = load_optional_master_key()?;
        let encoded = encode_record(material, &aad, master_key.as_ref())?;
        atomic_write_private(&dir, &path, &encoded)
    }

    pub(super) fn delete_secret(
        state_root: Option<&Path>,
        service: &str,
        account: &str,
    ) -> Result<(), NativeSecretError> {
        let aad = build_aad(service, account)?;
        let dir = resolve_keystore_dir(state_root)?;
        if !dir_exists_and_secure(&dir)? {
            return Err(NativeSecretError::Missing);
        }
        let path = entry_path(&dir, &aad);
        verify_secret_file(&path)?;

        if let Ok(metadata) = fs::metadata(&path)
            && let Ok(mut file) = OpenOptions::new().write(true).open(&path)
        {
            let zeros = vec![0u8; usize::try_from(metadata.len()).unwrap_or(0).min(8192)];
            let _ = file.write_all(&zeros);
            let _ = file.sync_all();
        }
        fs::remove_file(&path).map_err(|err| map_io_error(&err))
    }

    pub(super) fn build_aad(service: &str, account: &str) -> Result<Vec<u8>, NativeSecretError> {
        if service.is_empty()
            || account.is_empty()
            || service.len() > 256
            || account.len() > 256
            || service.contains('\0')
            || account.contains('\0')
        {
            return Err(NativeSecretError::InvalidLocator);
        }
        let mut aad = Vec::with_capacity(24 + service.len() + 1 + account.len());
        aad.extend_from_slice(b"knowledgeos-keystore-v1\0");
        aad.extend_from_slice(service.as_bytes());
        aad.push(0);
        aad.extend_from_slice(account.as_bytes());
        Ok(aad)
    }

    fn resolve_keystore_dir(state_root: Option<&Path>) -> Result<PathBuf, NativeSecretError> {
        if let Some(root) = state_root {
            return Ok(root.join(KEYSTORE_SUBDIR));
        }
        if let Some(override_dir) = env::var_os(KEYSTORE_DIR_ENV).filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(override_dir));
        }
        if let Some(xdg) = env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join("knowledgeos").join(KEYSTORE_SUBDIR));
        }
        if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join(".local/share/knowledgeos")
                .join(KEYSTORE_SUBDIR));
        }
        Err(NativeSecretError::LockedOrDenied)
    }

    fn entry_path(dir: &Path, aad: &[u8]) -> PathBuf {
        let digest = Sha256::digest(aad);
        dir.join(format!("{}.key", hex::encode(digest)))
    }

    fn reject_symlink(path: &Path) -> Result<(), NativeSecretError> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => Err(NativeSecretError::LockedOrDenied),
            Ok(_) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(map_io_error(&err)),
        }
    }

    fn dir_exists_and_secure(dir: &Path) -> Result<bool, NativeSecretError> {
        match fs::symlink_metadata(dir) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(map_io_error(&err)),
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(NativeSecretError::LockedOrDenied);
                }
                if meta.permissions().mode() & 0o077 != 0 {
                    return Err(NativeSecretError::LockedOrDenied);
                }
                Ok(true)
            }
        }
    }

    fn ensure_secure_dir(dir: &Path) -> Result<(), NativeSecretError> {
        if dir_exists_and_secure(dir)? {
            return Ok(());
        }
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|err| map_io_error(&err))?;
        let mut perms = fs::symlink_metadata(dir)
            .map_err(|err| map_io_error(&err))?
            .permissions();
        perms.set_mode(0o700);
        fs::set_permissions(dir, perms).map_err(|err| map_io_error(&err))?;
        if !dir_exists_and_secure(dir)? {
            return Err(NativeSecretError::LockedOrDenied);
        }
        Ok(())
    }

    fn verify_secret_file(path: &Path) -> Result<(), NativeSecretError> {
        let meta = fs::symlink_metadata(path).map_err(|err| map_io_error(&err))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(NativeSecretError::LockedOrDenied);
        }
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(NativeSecretError::LockedOrDenied);
        }
        Ok(())
    }

    fn atomic_write_private(
        dir: &Path,
        target: &Path,
        payload: &[u8],
    ) -> Result<(), NativeSecretError> {
        let mut nonce = [0u8; 8];
        getrandom::getrandom(&mut nonce).map_err(|_| NativeSecretError::PlatformFailure)?;
        let tmp_path = dir.join(format!(".tmp-{}.key", hex::encode(nonce)));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)
            .map_err(|err| map_io_error(&err))?;
        let write_result = (|| -> io::Result<()> {
            file.write_all(payload)?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(map_io_error(&err));
        }
        fs::rename(&tmp_path, target).map_err(|err| {
            let _ = fs::remove_file(&tmp_path);
            map_io_error(&err)
        })
    }

    fn load_optional_master_key()
    -> Result<Option<Zeroizing<[u8; MASTER_KEY_BYTES]>>, NativeSecretError> {
        let Some(path) = env::var_os(MASTER_KEY_FILE_ENV).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        verify_secret_file(&path)?;
        let raw = Zeroizing::new(fs::read(&path).map_err(|err| map_io_error(&err))?);
        parse_master_key(&raw).map(Some)
    }

    pub(super) fn parse_master_key(
        raw: &[u8],
    ) -> Result<Zeroizing<[u8; MASTER_KEY_BYTES]>, NativeSecretError> {
        if raw.len() == MASTER_KEY_BYTES {
            let mut key = Zeroizing::new([0u8; MASTER_KEY_BYTES]);
            key.copy_from_slice(raw);
            return Ok(key);
        }
        let trimmed = std::str::from_utf8(raw)
            .map_err(|_| NativeSecretError::LockedOrDenied)?
            .trim();
        if trimmed.len() == MASTER_KEY_BYTES * 2 {
            let decoded = Zeroizing::new(
                hex::decode(trimmed).map_err(|_| NativeSecretError::LockedOrDenied)?,
            );
            if decoded.len() == MASTER_KEY_BYTES {
                let mut key = Zeroizing::new([0u8; MASTER_KEY_BYTES]);
                key.copy_from_slice(&decoded);
                return Ok(key);
            }
        }
        Err(NativeSecretError::LockedOrDenied)
    }

    pub(super) fn encode_record(
        secret: &[u8],
        aad: &[u8],
        master_key: Option<&Zeroizing<[u8; MASTER_KEY_BYTES]>>,
    ) -> Result<Zeroizing<Vec<u8>>, NativeSecretError> {
        if let Some(key) = master_key {
            let cipher = ChaCha20Poly1305::new(key.as_ref().into());
            let mut nonce_bytes = [0u8; NONCE_BYTES];
            getrandom::getrandom(&mut nonce_bytes)
                .map_err(|_| NativeSecretError::PlatformFailure)?;
            let ciphertext = cipher
                .encrypt(
                    Nonce::from_slice(&nonce_bytes),
                    Payload { msg: secret, aad },
                )
                .map_err(|_| NativeSecretError::PlatformFailure)?;
            let mut out = Vec::with_capacity(AEAD_MAGIC.len() + NONCE_BYTES + ciphertext.len());
            out.extend_from_slice(AEAD_MAGIC);
            out.extend_from_slice(&nonce_bytes);
            out.extend_from_slice(&ciphertext);
            Ok(Zeroizing::new(out))
        } else {
            let mut out = Vec::with_capacity(RAW_MAGIC.len() + secret.len());
            out.extend_from_slice(RAW_MAGIC);
            out.extend_from_slice(secret);
            Ok(Zeroizing::new(out))
        }
    }

    pub(super) fn decode_record(
        bytes: &[u8],
        aad: &[u8],
        master_key: Option<&Zeroizing<[u8; MASTER_KEY_BYTES]>>,
    ) -> Result<Zeroizing<Vec<u8>>, NativeSecretError> {
        if let Some(rest) = bytes.strip_prefix(AEAD_MAGIC) {
            let Some(key) = master_key else {
                return Err(NativeSecretError::LockedOrDenied);
            };
            if rest.len() <= NONCE_BYTES {
                return Err(NativeSecretError::InvalidStoredSecret);
            }
            let (nonce_bytes, ciphertext) = rest.split_at(NONCE_BYTES);
            let cipher = ChaCha20Poly1305::new(key.as_ref().into());
            let plaintext = cipher
                .decrypt(
                    Nonce::from_slice(nonce_bytes),
                    Payload {
                        msg: ciphertext,
                        aad,
                    },
                )
                .map_err(|_| NativeSecretError::InvalidStoredSecret)?;
            return Ok(Zeroizing::new(plaintext));
        }
        if let Some(rest) = bytes.strip_prefix(RAW_MAGIC) {
            if master_key.is_some() {
                return Err(NativeSecretError::InvalidStoredSecret);
            }
            return Ok(Zeroizing::new(rest.to_vec()));
        }
        Err(NativeSecretError::InvalidStoredSecret)
    }

    fn map_io_error(err: &io::Error) -> NativeSecretError {
        match err.kind() {
            io::ErrorKind::NotFound => NativeSecretError::Missing,
            io::ErrorKind::PermissionDenied => NativeSecretError::LockedOrDenied,
            _ => NativeSecretError::PlatformFailure,
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    use tempfile::TempDir;
    use zeroize::Zeroizing;

    use super::{NativeSecretError, delete_secret, linux, read_secret, write_secret};

    #[test]
    fn linux_keystore_round_trips_enforces_0700_0600_and_deletes_cleanly() {
        let dir = TempDir::new().expect("temp dir");
        let service = "io.knowledgeos.secure-vault";
        let account = "vault-001:key-v1";
        let secret = [0x5Au8; 32];

        assert_eq!(
            read_secret(Some(dir.path()), service, account),
            Err(NativeSecretError::Missing)
        );

        write_secret(Some(dir.path()), service, account, &secret).expect("write");
        let keystore_dir = dir.path().join("keystore");
        assert_eq!(
            fs::symlink_metadata(&keystore_dir)
                .expect("dir meta")
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        let loaded = read_secret(Some(dir.path()), service, account).expect("read");
        assert_eq!(&*loaded, &secret);

        delete_secret(Some(dir.path()), service, account).expect("delete");
        assert_eq!(
            read_secret(Some(dir.path()), service, account),
            Err(NativeSecretError::Missing)
        );
    }

    #[test]
    fn linux_keystore_rejects_symlinks_and_group_or_world_permissions() {
        let dir = TempDir::new().expect("temp dir");
        let service = "io.knowledgeos.secure-vault";
        let account = "vault-002:key-v1";
        write_secret(Some(dir.path()), service, account, &[0x11; 32]).expect("write");

        let keystore_dir = dir.path().join("keystore");
        let key_file = fs::read_dir(&keystore_dir)
            .expect("read_dir")
            .next()
            .expect("entry")
            .expect("entry ok")
            .path();

        // Group-readable secret file must be rejected fail-closed.
        let mut perms = fs::metadata(&key_file).expect("meta").permissions();
        perms.set_mode(0o640);
        fs::set_permissions(&key_file, perms).expect("chmod 0640");
        assert_eq!(
            read_secret(Some(dir.path()), service, account),
            Err(NativeSecretError::LockedOrDenied)
        );

        // Symlinked keystore directory must be rejected fail-closed.
        let sym_root = TempDir::new().expect("sym root");
        symlink(&keystore_dir, sym_root.path().join("keystore")).expect("symlink");
        assert_eq!(
            read_secret(Some(sym_root.path()), service, account),
            Err(NativeSecretError::LockedOrDenied)
        );
    }

    #[test]
    fn linux_keystore_aead_envelope_binds_aad_and_rejects_wrong_key_or_tamper() {
        let aad = linux::build_aad("io.knowledgeos.secure-vault", "v1:k1").expect("aad");
        let other_aad = linux::build_aad("io.knowledgeos.secure-vault", "v1:k2").expect("aad2");
        let key = linux::parse_master_key(&[0x33u8; 32]).expect("key");
        let hex_key = linux::parse_master_key(hex::encode([0x33u8; 32]).as_bytes()).expect("hex");
        assert_eq!(*key, *hex_key);
        let wrong_key = Zeroizing::new([0x44u8; 32]);

        let mut encoded = linux::encode_record(&[0xAB; 32], &aad, Some(&key)).expect("encode");
        let plain = linux::decode_record(&encoded, &aad, Some(&key)).expect("decode");
        assert_eq!(&*plain, &[0xAB; 32]);

        // Wrong key, wrong AAD (cross-account swap), missing key, or bit flip all fail closed.
        assert_eq!(
            linux::decode_record(&encoded, &aad, Some(&wrong_key)),
            Err(NativeSecretError::InvalidStoredSecret)
        );
        assert_eq!(
            linux::decode_record(&encoded, &other_aad, Some(&key)),
            Err(NativeSecretError::InvalidStoredSecret)
        );
        assert_eq!(
            linux::decode_record(&encoded, &aad, None),
            Err(NativeSecretError::LockedOrDenied)
        );
        let last = encoded.len() - 1;
        encoded[last] ^= 0x01;
        assert_eq!(
            linux::decode_record(&encoded, &aad, Some(&key)),
            Err(NativeSecretError::InvalidStoredSecret)
        );
    }
}
