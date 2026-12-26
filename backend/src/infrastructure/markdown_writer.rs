use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::domain::{document::MarkdownDocument, path::MarkdownPath};

use super::{
    markdown::{MarkdownReadError, MarkdownReader},
    vault::{VaultError, VaultRoot},
};

static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 단일 활성 Vault 내에서 마크다운 문서를 배타 생성(`create_new`)·OCC(`base_hash`)·원자 교체(`rename`)로 저장합니다.
#[derive(Clone, Debug)]
pub struct MarkdownWriter {
    vault: VaultRoot,
    max_bytes: u64,
    write_lock: Arc<Mutex<()>>,
}

impl MarkdownWriter {
    #[must_use]
    pub fn new(vault: VaultRoot, max_bytes: u64) -> Self {
        Self {
            vault,
            max_bytes,
            write_lock: Arc::new(Mutex::new(())),
        }
    }

    /// 동명 파일이 존재하지 않을 때만 새 마크다운 문서를 생성하고 `fsync` 후 반환합니다.
    ///
    /// # Errors
    ///
    /// 부모 경로 누락, 기존 파일 존재, 크기 제한 초과, Vault 경계 위반 또는 I/O 오류 시 [`MarkdownWriteError`]를 반환합니다.
    pub fn create(
        &self,
        path: &MarkdownPath,
        content: String,
    ) -> Result<MarkdownDocument, MarkdownWriteError> {
        self.create_with(path, content, persist_content)
    }

    fn create_with(
        &self,
        path: &MarkdownPath,
        content: String,
        persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<MarkdownDocument, MarkdownWriteError> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| MarkdownWriteError::LockPoisoned)?;

        let size = u64::try_from(content.len()).unwrap_or(u64::MAX);
        if size > self.max_bytes {
            return Err(MarkdownWriteError::FileTooLarge {
                path: path.to_string(),
                observed: size,
                maximum: self.max_bytes,
            });
        }

        let absolute = self.vault.resolve_parent_for_create(path.as_canonical())?;

        // `create_new(true)`로 존재 확인과 생성을 단일 OS 호출로 묶어 TOCTOU 덮어쓰기를 방지합니다.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&absolute)
            .map_err(|source| map_create_error(path, &absolute, source))?;

        if let Err(source) = persist(&mut file, content.as_bytes()) {
            drop(file);
            remove_incomplete_file(&absolute, path);
            return Err(MarkdownWriteError::Io {
                path: path.to_string(),
                source,
            });
        }

        let metadata = match file.metadata() {
            Ok(metadata) => metadata,
            Err(source) => {
                drop(file);
                remove_incomplete_file(&absolute, path);
                return Err(MarkdownWriteError::Metadata {
                    path: path.to_string(),
                    source,
                });
            }
        };
        let modified_at = match metadata.modified() {
            Ok(modified_at) => modified_at,
            Err(source) => {
                drop(file);
                remove_incomplete_file(&absolute, path);
                return Err(MarkdownWriteError::Metadata {
                    path: path.to_string(),
                    source,
                });
            }
        };

        let hash = format!("sha256:{}", hex::encode(Sha256::digest(content.as_bytes())));
        Ok(MarkdownDocument {
            path: path.clone(),
            content,
            hash,
            size: metadata.len(),
            modified_at,
        })
    }

    /// 현재 파일의 SHA-256이 `base_hash`와 일치할 때만 임시 파일 쓰기·재검증·`rename`으로 원자 교체합니다.
    ///
    /// # Errors
    ///
    /// 파일 부재, 비일반 파일, 크기 초과, `base_hash` 충돌 또는 I/O 오류 시 [`MarkdownUpdateError`]를 반환합니다.
    pub fn update(
        &self,
        path: &MarkdownPath,
        content: String,
        base_hash: &str,
    ) -> Result<MarkdownDocument, MarkdownUpdateError> {
        self.update_with(path, content, base_hash, persist_content)
    }

    fn update_with(
        &self,
        path: &MarkdownPath,
        content: String,
        base_hash: &str,
        persist: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    ) -> Result<MarkdownDocument, MarkdownUpdateError> {
        let size = u64::try_from(content.len()).unwrap_or(u64::MAX);
        if size > self.max_bytes {
            return Err(MarkdownUpdateError::FileTooLarge {
                path: path.to_string(),
                observed: size,
                maximum: self.max_bytes,
            });
        }

        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| MarkdownUpdateError::LockPoisoned)?;

        let reader = MarkdownReader::new(self.vault.clone(), self.max_bytes);
        let current = reader.read(path).map_err(MarkdownUpdateError::from_read)?;
        enforce_base_hash(path, base_hash, &current.hash)?;

        let target = self.vault.resolve_existing(path.as_canonical())?;

        // 같은 파일시스템에 임시 파일을 배타 생성해야 `fs::rename`이 원자적으로 교체됩니다.
        let temporary = temporary_path(&target)?;
        let mut temporary_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|source| MarkdownUpdateError::Io {
                path: path.to_string(),
                source,
            })?;

        if let Err(source) = persist(&mut temporary_file, content.as_bytes()) {
            drop(temporary_file);
            remove_temporary_file(&temporary, path);
            return Err(MarkdownUpdateError::Io {
                path: path.to_string(),
                source,
            });
        }

        // 임시 파일 쓰기 도중 외부 수정이 발생했는지 교체 직전에 `base_hash`를 재검증합니다.
        let latest = match reader.read(path) {
            Ok(document) => document,
            Err(error) => {
                drop(temporary_file);
                remove_temporary_file(&temporary, path);
                return Err(MarkdownUpdateError::from_read(error));
            }
        };
        if let Err(error) = enforce_base_hash(path, base_hash, &latest.hash) {
            drop(temporary_file);
            remove_temporary_file(&temporary, path);
            return Err(error);
        }

        let metadata = match temporary_file.metadata() {
            Ok(metadata) => metadata,
            Err(source) => {
                drop(temporary_file);
                remove_temporary_file(&temporary, path);
                return Err(MarkdownUpdateError::Metadata {
                    path: path.to_string(),
                    source,
                });
            }
        };
        let modified_at = match metadata.modified() {
            Ok(modified_at) => modified_at,
            Err(source) => {
                drop(temporary_file);
                remove_temporary_file(&temporary, path);
                return Err(MarkdownUpdateError::Metadata {
                    path: path.to_string(),
                    source,
                });
            }
        };

        // Windows에서는 열린 파일 핸들을 유지한 채 rename하면 공유 위반이 발생하므로 교체 전에 닫습니다.
        drop(temporary_file);

        if let Err(source) = fs::rename(&temporary, &target) {
            remove_temporary_file(&temporary, path);
            return Err(MarkdownUpdateError::Io {
                path: path.to_string(),
                source,
            });
        }
        let hash = format!("sha256:{}", hex::encode(Sha256::digest(content.as_bytes())));

        Ok(MarkdownDocument {
            path: path.clone(),
            content,
            hash,
            size: metadata.len(),
            modified_at,
        })
    }
}

fn persist_content(file: &mut File, content: &[u8]) -> io::Result<()> {
    file.write_all(content)?;
    file.flush()?;
    file.sync_all()
}

fn map_create_error(path: &MarkdownPath, absolute: &Path, source: io::Error) -> MarkdownWriteError {
    // Windows에서는 기존 디렉터리 경로에 `create_new`로 파일 생성 시 `PermissionDenied`가 반환됩니다.
    if source.kind() == io::ErrorKind::AlreadyExists
        || (source.kind() == io::ErrorKind::PermissionDenied
            && fs::symlink_metadata(absolute).is_ok())
    {
        MarkdownWriteError::AlreadyExists(path.to_string())
    } else {
        MarkdownWriteError::Io {
            path: path.to_string(),
            source,
        }
    }
}

fn remove_incomplete_file(absolute: &Path, path: &MarkdownPath) {
    if let Err(cleanup_error) = fs::remove_file(absolute) {
        tracing::error!(
            relative_path = %path,
            %cleanup_error,
            "failed to remove incomplete Markdown file"
        );
    }
}

fn enforce_base_hash(
    path: &MarkdownPath,
    expected: &str,
    actual: &str,
) -> Result<(), MarkdownUpdateError> {
    if expected != actual {
        return Err(MarkdownUpdateError::HashConflict {
            path: path.to_string(),
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        });
    }
    Ok(())
}

/// 프로세스 ID와 원자 순번을 결합해 같은 부모 디렉터리에 임시 파일 경로를 생성합니다.
fn temporary_path(target: &Path) -> Result<std::path::PathBuf, MarkdownUpdateError> {
    let parent = target.parent().ok_or(MarkdownUpdateError::InvalidTarget)?;
    let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(
        ".knowledgeos-{}-{sequence}.tmp",
        std::process::id()
    )))
}

fn remove_temporary_file(temporary: &Path, path: &MarkdownPath) {
    if let Err(cleanup_error) = fs::remove_file(temporary)
        && cleanup_error.kind() != io::ErrorKind::NotFound
    {
        tracing::error!(
            relative_path = %path,
            %cleanup_error,
            "failed to remove temporary Markdown file"
        );
    }
}

/// 마크다운 신규 생성 및 디스크 영속화 라이프사이클 상에서 발생하는 예외 상태 정의입니다.
#[derive(Debug, Error)]
pub enum MarkdownWriteError {
    /// Vault 영역 경계 격리 정책 및 보안 위반 시 발생하는 에러
    #[error(transparent)]
    Vault(#[from] VaultError),

    /// 동일한 경로의 파일이 이미 존재하는 상태를 감지한 오류
    #[error("Markdown file already exists: {0}")]
    AlreadyExists(String),

    /// 허용 한도 바이트 크기 이상으로 대용량 파일을 쓰려고 한 오류
    #[error("Markdown file is too large: {observed} bytes; maximum is {maximum} bytes: {path}")]
    FileTooLarge {
        path: String,
        observed: u64,
        maximum: u64,
    },

    /// 시스템 입출력 시스템 콜 실패 오류
    #[error("filesystem operation failed for {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },

    /// 시간 정보나 접근 권한 등 메타데이터 정보를 획득하는 데 실패할 때의 에러
    #[error("file metadata is unavailable for {path}: {source}")]
    Metadata {
        path: String,
        #[source]
        source: io::Error,
    },

    /// 비동기 전역 쓰기 락 뮤텍스가 타 스레드 패닉으로 오염(Poisoned)된 오류
    #[error("Markdown write lock is poisoned")]
    LockPoisoned,
}

/// 마크다운 낙관적 수정 및 디스크 원자적 교체 라이프사이클 상에서 발생하는 예외 상태 정의입니다.
#[derive(Debug, Error)]
pub enum MarkdownUpdateError {
    /// Vault 보안 규칙 및 접근 검증 실패 에러
    #[error(transparent)]
    Vault(#[from] VaultError),

    /// 수정 대상이 디스크에 실존하지 않는 오류
    #[error("Markdown file does not exist: {0}")]
    NotFound(String),

    /// 수정 대상이 일반 파일이 아니고 디렉터리 등 특수 장치인 오류
    #[error("path is not a regular file: {0}")]
    NotRegularFile(String),

    /// 수정 내용이 제한 바이트 용량을 상회하는 오류
    #[error("Markdown file is too large: {observed} bytes; maximum is {maximum} bytes: {path}")]
    FileTooLarge {
        path: String,
        observed: u64,
        maximum: u64,
    },

    /// 파일 인코딩이 정상 유니코드 규격인 UTF-8이 아닌 오류
    #[error("Markdown file is not valid UTF-8: {0}")]
    InvalidUtf8(String),

    /// 파일 판독 과정에서 다수 사용자의 수정 경합으로 정밀 스냅샷을 획득하지 못한 충돌 오류
    #[error("Markdown file changed repeatedly while being read")]
    ReadConflict,

    /// 클라이언트가 제시한 수정 시점 해시(expected)가 최신 디스크 해시(actual)와 상이할 때의 낙관적 락 충돌 오류
    #[error("Markdown hash conflict for {path}: expected {expected}, actual {actual}")]
    HashConflict {
        path: String,
        expected: String,
        actual: String,
    },

    /// 시스템 I/O 실행 실패 오류
    #[error("filesystem operation failed for {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },

    /// 메타데이터 정보 리딩 실패 오류
    #[error("file metadata is unavailable for {path}: {source}")]
    Metadata {
        path: String,
        #[source]
        source: io::Error,
    },

    /// 뮤텍스 오염(Poisoned) 감지 오류
    #[error("Markdown write lock is poisoned")]
    LockPoisoned,

    /// 수정하고자 하는 대상 파일의 상위 부모 폴더 노드가 부재하는 예외
    #[error("Markdown target has no parent directory")]
    InvalidTarget,
}

impl MarkdownUpdateError {
    /// 판독기 에러(`MarkdownReadError`)를 수정 과정 오류 타입(`MarkdownUpdateError`)으로 상세 분기 매핑해주는 유연한 변환 헬퍼입니다.
    fn from_read(error: MarkdownReadError) -> Self {
        match error {
            MarkdownReadError::Vault(error) => Self::Vault(error),
            MarkdownReadError::NotFound(path) => Self::NotFound(path),
            MarkdownReadError::NotRegularFile(path) => Self::NotRegularFile(path),
            MarkdownReadError::FileTooLarge {
                path,
                observed,
                maximum,
            } => Self::FileTooLarge {
                path,
                observed,
                maximum,
            },
            MarkdownReadError::InvalidUtf8(path) => Self::InvalidUtf8(path),
            MarkdownReadError::ReadConflict => Self::ReadConflict,
            MarkdownReadError::Io { path, source } => Self::Io { path, source },
            MarkdownReadError::Metadata(source) => Self::Metadata {
                path: "unknown".to_owned(),
                source,
            },
        }
    }
}

/// `MarkdownWriter`의 생성, 수정, 영속성 및 동시성 예외 복원 메커니즘을 상세히 단언 검증하는 단위 테스트 모듈입니다.
#[cfg(test)]
mod tests {
    use std::{fs, io, sync::Arc, thread};

    use tempfile::TempDir;

    use sha2::{Digest, Sha256};

    use super::{MarkdownWriteError, MarkdownWriter};
    use crate::{domain::path::MarkdownPath, infrastructure::vault::VaultRoot};

    /// 문자열 경로를 파싱하여 도메인용 경로 타입인 `MarkdownPath`로 바로 얻어내는 테스트 헬퍼 함수입니다.
    fn markdown_path(value: &str) -> MarkdownPath {
        MarkdownPath::parse(value).expect("test Markdown path must be valid")
    }

    /// 파일 무결성 해시값 매칭을 검사하기 위해 텍스트 콘텐츠의 SHA-256 해시를 도출해내는 테스트용 계산식입니다.
    fn content_hash(content: &str) -> String {
        format!("sha256:{}", hex::encode(Sha256::digest(content.as_bytes())))
    }

    /// 격리 폴더 내에 한글명이 섞인 마크다운 파일 생성을 요청했을 때, 정상적으로 파일이 써지고 올바른 메타데이터 구조를 뿜어내는지 확인합니다.
    #[test]
    fn creates_utf8_markdown_and_returns_metadata() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        fs::create_dir(directory.path().join("프로젝트"))
            .expect("nested directory should be created");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        );

        let document = writer
            .create(
                &markdown_path("프로젝트/지식 노트.md"),
                "# 지식\n".to_owned(),
            )
            .expect("Markdown should be created");

        assert_eq!(document.content, "# 지식\n");
        assert_eq!(document.size, "# 지식\n".len() as u64);
        assert_eq!(
            fs::read_to_string(directory.path().join("프로젝트/지식 노트.md"))
                .expect("created Markdown should be readable"),
            "# 지식\n"
        );
    }

    /// 내용이 아예 없는 빈 마크다운 생성이나 최대 용량 한계선에 딱 맞물리는 파일 쓰기는 수용하되,
    /// 1바이트라도 크기 상한을 넘으면 디스크 영역 오염 없이 즉시 거부하는지 경계선 검사를 진행합니다.
    #[test]
    fn accepts_empty_and_exact_limit_but_rejects_larger_content() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            8, // 8바이트 최대 제한 적용
        );

        // A. 빈 파일(0바이트) -> 생성되어야 함
        writer
            .create(&markdown_path("empty.md"), String::new())
            .expect("empty Markdown should be created");

        // B. 8바이트 파일 -> 생성되어야 함
        writer
            .create(&markdown_path("exact.md"), "12345678".to_owned())
            .expect("exact limit Markdown should be created");

        // C. 9바이트 파일 -> 용량 초과로 무조건 거부되어야 함
        assert!(matches!(
            writer.create(&markdown_path("large.md"), "123456789".to_owned()),
            Err(MarkdownWriteError::FileTooLarge { .. })
        ));

        // 거부 확인: 디스크에 찌꺼기 파일이 남아있지 않는지 확인 단언
        assert!(!directory.path().join("large.md").exists());
    }

    /// 새로운 파일을 만드는 `create` 명령 실행 시, 이미 물리 파일이 해당 위치에 존재하는 상태라면
    /// 덮어쓰거나 수정하지 않고 "이미 존재함" 에러로 명확히 밀어내어 기존 데이터를 보존하는지 단언합니다.
    #[test]
    fn never_overwrites_an_existing_target() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        fs::write(directory.path().join("existing.md"), "original")
            .expect("existing Markdown should be written");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        );

        // 기존 파일에 create를 다시 찔렀을 때의 거부 반응 테스트
        assert!(matches!(
            writer.create(&markdown_path("existing.md"), "replacement".to_owned()),
            Err(MarkdownWriteError::AlreadyExists(path)) if path == "existing.md"
        ));

        // 기존 원본의 훼손 유무를 단언 검증
        assert_eq!(
            fs::read_to_string(directory.path().join("existing.md"))
                .expect("original Markdown should remain readable"),
            "original"
        );
    }

    /// 동일한 경로에 두 개의 스레드가 동시에 `create`를 통해 신규 파일 작성을 격렬히 시도하더라도,
    /// 동시성 가드 및 락 장치가 발동해 오직 하나의 요청만 성공하고 하나는 중복 에러로 탈락되는지 확인합니다.
    #[test]
    fn allows_only_one_concurrent_create_for_the_same_path() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        // 두 스레드가 writer 소유권을 나누어 가질 수 있게 Arc로 래핑합니다.
        let writer = Arc::new(MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        ));
        let mut handles = Vec::new();

        // 두 가닥의 독립 스레드를 띄워 동일 경로("race.md")에 상이한 데이터를 들이붓게 기동합니다.
        for content in ["first", "second"] {
            let writer = Arc::clone(&writer);
            handles.push(thread::spawn(move || {
                writer.create(&markdown_path("race.md"), content.to_owned())
            }));
        }

        let results = handles
            .into_iter()
            .map(|handle| handle.join().expect("create thread should finish"))
            .collect::<Vec<_>>();

        // 결과 분석: 무조건 1개만 Ok이고, 나머지 1개는 AlreadyExists 에러여야 함
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(result, Err(MarkdownWriteError::AlreadyExists(_))))
                .count(),
            1
        );
    }

    /// 파일 write·flush·sync 과정에서 오류가 났을 때,
    /// 찌꺼기 incomplete 임시 구조물이 디렉터리에 잔존하지 않게 자동 뒤처리가 실행되는지 검증합니다.
    #[test]
    fn removes_an_incomplete_file_when_persistence_fails() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        );
        let path = markdown_path("incomplete.md");

        // 인위적인 쓰기 실패 시나리오 주입:
        // 내용을 3바이트만 임시 기록하다가 강제로 I/O 에러를 리턴시킵니다.
        let result = writer.create_with(&path, "content".to_owned(), |file, content| {
            use std::io::Write;

            file.write_all(&content[..3])?;
            Err(io::Error::other("injected persistence failure"))
        });

        // 입출력 에러를 잘 반환했는지 검사하고 파일이 최종 소거되었는지 검증
        assert!(matches!(result, Err(MarkdownWriteError::Io { .. })));
        assert!(!directory.path().join("incomplete.md").exists());
    }

    /// 파일 수정 요청 시 제공한 `base_hash`가 원본 파일 해시와 정직하게 부합할 때,
    /// 디렉터리 내 타겟이 안정적으로 수정 및 교체 완료되는지 기본 동시성 락 수용 여부를 테스트합니다.
    #[test]
    fn updates_a_file_when_the_base_hash_matches() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        fs::write(directory.path().join("note.md"), "original")
            .expect("original Markdown should be written");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        );

        let document = writer
            .update(
                &markdown_path("note.md"),
                "updated".to_owned(),
                &content_hash("original"), // 원본 해시 제공
            )
            .expect("matching hash should update Markdown");

        assert_eq!(document.content, "updated");
        assert_eq!(document.hash, content_hash("updated"));
        assert_eq!(
            fs::read_to_string(directory.path().join("note.md"))
                .expect("updated Markdown should be readable"),
            "updated"
        );
    }

    /// 업데이트 요청에 실어 보낸 이전 해시값이 디바이스 내 해시와 불일치하거나(락 충돌),
    /// 임시 파일에 수정 데이터 기입 중 입출력 물리 장애가 나면,
    /// 원본 데이터를 파괴하거나 교체하지 않고 깨끗하게 지켜내는지 안전 복원성을 테스트합니다.
    #[test]
    fn stale_hash_and_persistence_failure_preserve_the_original() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        fs::write(directory.path().join("note.md"), "original")
            .expect("original Markdown should be written");
        let writer = MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        );
        let path = markdown_path("note.md");

        // Case A. 어긋난 엉뚱한 해시 정보 전송 시도 -> HashConflict로 거부 확인
        assert!(matches!(
            writer.update(&path, "stale".to_owned(), &content_hash("older")),
            Err(super::MarkdownUpdateError::HashConflict { .. })
        ));

        // Case B. 올바른 해시를 주었으나 데이터 기록 도중 영속화 에러가 난 시나리오
        let failed = writer.update_with(
            &path,
            "replacement".to_owned(),
            &content_hash("original"),
            |file, content| {
                use std::io::Write;

                file.write_all(&content[..3])?;
                Err(io::Error::other("injected persistence failure"))
            },
        );

        // 결과 검증: 두 실패 상황을 밟았음에도 원본 파일은 오염되지 않고 "original"로 잘 생존했는가?
        assert!(matches!(failed, Err(super::MarkdownUpdateError::Io { .. })));
        assert_eq!(
            fs::read_to_string(directory.path().join("note.md"))
                .expect("original Markdown should remain readable"),
            "original"
        );

        // Vault 내부에 지저분한 임시 파일이 정리되지 않고 축적되어 방치되지 않았는지 파일 개수를 확인 단언
        assert_eq!(
            fs::read_dir(directory.path())
                .expect("Vault should be readable")
                .count(),
            1
        );
    }

    /// 동일 원본 해시(`base_hash`)를 기준으로 두 명의 수정 요청자가 비동기 스레드로 덤벼들어 동시에 덮어쓰기를 꾀할 때,
    /// 오직 한 명만 200 OK 수정을 완수하고, 다른 하나는 락 충돌(`HashConflict`)을 먹고 튕겨 나가는지 트랜잭션의 정합성을 단언합니다.
    #[test]
    fn concurrent_updates_with_one_base_hash_allow_only_one_success() {
        let directory = TempDir::new().expect("temporary Vault should be created");
        fs::write(directory.path().join("note.md"), "original")
            .expect("original Markdown should be written");
        let writer = Arc::new(MarkdownWriter::new(
            VaultRoot::open(directory.path()).expect("Vault should open"),
            1024,
        ));
        let base_hash = content_hash("original");
        let mut handles = Vec::new();

        // 2개의 스레드가 "note.md"에 동일한 base_hash를 쥐고 비동기로 쓰기를 경합시킵니다.
        for content in ["first", "second"] {
            let writer = Arc::clone(&writer);
            let base_hash = base_hash.clone();
            handles.push(thread::spawn(move || {
                writer.update(&markdown_path("note.md"), content.to_owned(), &base_hash)
            }));
        }

        let results = handles
            .into_iter()
            .map(|handle| handle.join().expect("update thread should finish"))
            .collect::<Vec<_>>();

        // 정합성 검증: 무조건 1개만 수정 성공, 1개는 HashConflict 에러여야 함
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|result| matches!(
                    result,
                    Err(super::MarkdownUpdateError::HashConflict { .. })
                ))
                .count(),
            1
        );
    }
}
