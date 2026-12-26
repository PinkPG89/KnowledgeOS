use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    time::SystemTime,
};

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::domain::path::{AttachmentKind, AttachmentPath};

use super::vault::{VaultError, VaultRoot};

/// 디스크에서 원본 바이트 그대로 판독한 첨부파일 스냅샷입니다.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttachmentPayload {
    pub path: AttachmentPath,
    pub kind: AttachmentKind,
    pub bytes: Vec<u8>,
    pub hash: String,
    pub size: u64,
    pub modified_at: SystemTime,
}

/// Vault 경계와 심볼릭링크 정책 아래 허용된 첨부파일의 원본 바이트를 읽습니다.
#[derive(Clone, Debug)]
pub struct AttachmentReader {
    vault: VaultRoot,
    max_bytes: u64,
}

impl AttachmentReader {
    #[must_use]
    pub const fn new(vault: VaultRoot, max_bytes: u64) -> Self {
        Self { vault, max_bytes }
    }

    /// 첨부파일을 읽기 전후 메타데이터 검증과 함께 판독합니다.
    ///
    /// # Errors
    ///
    /// 경로가 존재하지 않거나, 일반 파일이 아니거나, 크기 제한을 초과하거나,
    /// 읽는 중 반복 변경이 발생하면 [`AttachmentReadError`]를 반환합니다.
    pub fn read(&self, path: &AttachmentPath) -> Result<AttachmentPayload, AttachmentReadError> {
        with_single_retry(|| self.read_once(path))
    }

    fn read_once(&self, path: &AttachmentPath) -> Result<AttachmentPayload, ReadAttemptError> {
        let absolute = self
            .vault
            .resolve_existing(path.as_canonical())
            .map_err(AttachmentReadError::Vault)?;

        let pre_open = fs::symlink_metadata(&absolute)
            .map_err(|source| map_io_error(path.as_str(), source))?;
        if !pre_open.file_type().is_file() {
            return Err(AttachmentReadError::NotRegularFile(path.to_string()).into());
        }

        let mut file = match File::open(&absolute) {
            Ok(file) => file,
            Err(source) => {
                if fs::symlink_metadata(&absolute).is_ok_and(|meta| !meta.file_type().is_file()) {
                    return Err(AttachmentReadError::NotRegularFile(path.to_string()).into());
                }
                return Err(map_io_error(path.as_str(), source).into());
            }
        };
        let before = file
            .metadata()
            .map_err(|source| map_io_error(path.as_str(), source))?;
        if !before.file_type().is_file() {
            return Err(AttachmentReadError::NotRegularFile(path.to_string()).into());
        }
        enforce_size(path, before.len(), self.max_bytes)?;

        let mut bytes = Vec::new();
        file.by_ref()
            .take(self.max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|source| map_io_error(path.as_str(), source))?;
        enforce_size(path, bytes.len() as u64, self.max_bytes)?;

        let after = file
            .metadata()
            .map_err(|source| map_io_error(path.as_str(), source))?;
        if metadata_changed(&before, &after, bytes.len() as u64)? {
            return Err(ReadAttemptError::Changed);
        }

        let hash = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        let size = bytes.len() as u64;
        let modified_at = after
            .modified()
            .map_err(|source| map_io_error(path.as_str(), source))?;

        Ok(AttachmentPayload {
            path: path.clone(),
            kind: path.kind(),
            bytes,
            hash,
            size,
            modified_at,
        })
    }
}

fn with_single_retry<T>(
    mut attempt: impl FnMut() -> Result<T, ReadAttemptError>,
) -> Result<T, AttachmentReadError> {
    match attempt() {
        Ok(value) => Ok(value),
        Err(ReadAttemptError::Read(error)) => Err(error),
        Err(ReadAttemptError::Changed) => match attempt() {
            Ok(value) => Ok(value),
            Err(ReadAttemptError::Read(error)) => Err(error),
            Err(ReadAttemptError::Changed) => Err(AttachmentReadError::ReadConflict),
        },
    }
}

fn enforce_size(
    path: &AttachmentPath,
    observed: u64,
    maximum: u64,
) -> Result<(), AttachmentReadError> {
    if observed > maximum {
        return Err(AttachmentReadError::FileTooLarge {
            path: path.to_string(),
            observed,
            maximum,
        });
    }
    Ok(())
}

fn metadata_changed(
    before: &Metadata,
    after: &Metadata,
    bytes_read: u64,
) -> Result<bool, AttachmentReadError> {
    let before_modified = before.modified().map_err(AttachmentReadError::Metadata)?;
    let after_modified = after.modified().map_err(AttachmentReadError::Metadata)?;
    Ok(before.len() != after.len()
        || after.len() != bytes_read
        || before_modified != after_modified)
}

fn map_io_error(path: &str, source: io::Error) -> AttachmentReadError {
    if source.kind() == io::ErrorKind::NotFound {
        AttachmentReadError::NotFound(path.to_owned())
    } else {
        AttachmentReadError::Io {
            path: path.to_owned(),
            source,
        }
    }
}

enum ReadAttemptError {
    Changed,
    Read(AttachmentReadError),
}

impl From<AttachmentReadError> for ReadAttemptError {
    fn from(value: AttachmentReadError) -> Self {
        Self::Read(value)
    }
}

#[derive(Debug, Error)]
pub enum AttachmentReadError {
    #[error(transparent)]
    Vault(#[from] VaultError),

    #[error("attachment file does not exist: {0}")]
    NotFound(String),

    #[error("path is not a regular file: {0}")]
    NotRegularFile(String),

    #[error("attachment file is too large: {observed} bytes; maximum is {maximum} bytes: {path}")]
    FileTooLarge {
        path: String,
        observed: u64,
        maximum: u64,
    },

    #[error("attachment file changed repeatedly while being read")]
    ReadConflict,

    #[error("filesystem operation failed for {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },

    #[error("file metadata is unavailable: {0}")]
    Metadata(#[source] io::Error),
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{AttachmentReadError, AttachmentReader};
    use crate::{
        domain::path::{AttachmentKind, AttachmentPath},
        infrastructure::vault::VaultRoot,
    };

    #[test]
    fn reads_exact_binary_bytes_and_sha256_for_png_and_pdf() {
        let dir = TempDir::new().expect("tempdir");
        fs::create_dir_all(dir.path().join("_attachments")).expect("mkdir");
        let png_bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0xFF];
        let pdf_bytes = b"%PDF-1.4\n%binary\xE2\xE3\xCF\xD3\n%%EOF\n".to_vec();
        fs::write(dir.path().join("_attachments/도표 1.png"), &png_bytes).expect("write png");
        fs::write(dir.path().join("_attachments/명세서.pdf"), &pdf_bytes).expect("write pdf");

        let reader = AttachmentReader::new(VaultRoot::open(dir.path()).expect("vault"), 1024);

        let png = reader
            .read(&AttachmentPath::parse("_attachments/도표 1.png").expect("png path"))
            .expect("read png");
        assert_eq!(png.kind, AttachmentKind::Png);
        assert_eq!(png.bytes, png_bytes);
        assert_eq!(png.size, png_bytes.len() as u64);
        assert!(png.hash.starts_with("sha256:"));

        let pdf = reader
            .read(&AttachmentPath::parse("_attachments/명세서.pdf").expect("pdf path"))
            .expect("read pdf");
        assert_eq!(pdf.kind, AttachmentKind::Pdf);
        assert_eq!(pdf.bytes, pdf_bytes);
    }

    #[test]
    fn rejects_oversized_attachment() {
        let dir = TempDir::new().expect("tempdir");
        fs::write(dir.path().join("big.pdf"), vec![b'x'; 64]).expect("write");
        let reader = AttachmentReader::new(VaultRoot::open(dir.path()).expect("vault"), 32);

        assert!(matches!(
            reader.read(&AttachmentPath::parse("big.pdf").expect("path")),
            Err(AttachmentReadError::FileTooLarge {
                observed: 64,
                maximum: 32,
                ..
            })
        ));
    }

    #[test]
    fn rejects_directory_with_attachment_extension() {
        let dir = TempDir::new().expect("tempdir");
        fs::create_dir(dir.path().join("directory.png")).expect("mkdir");
        let reader = AttachmentReader::new(VaultRoot::open(dir.path()).expect("vault"), 1024);

        assert!(matches!(
            reader.read(&AttachmentPath::parse("directory.png").expect("path")),
            Err(AttachmentReadError::NotRegularFile(_))
        ));
    }
}
