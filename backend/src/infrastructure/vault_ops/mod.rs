mod move_links;
mod trash;

use std::{
    fs, io,
    path::Path,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use thiserror::Error;

use crate::domain::path::{CanonicalPath, MarkdownPath};

use super::{
    index_sync::SearchIndexSynchronizer,
    markdown::MarkdownReader,
    vault::{VaultError, VaultRoot},
};

const TRASH_ROOT: &str = "_trash";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovedKind {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdatedLinkFile {
    pub path: String,
    pub rewrites: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MoveResult {
    pub from: String,
    pub to: String,
    pub kind: MovedKind,
    pub updated_links: Vec<UpdatedLinkFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrashResult {
    pub path: String,
    pub trashed_path: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrashEntry {
    pub trashed_path: String,
    pub original_path: String,
    pub trashed_date: String,
    pub size: u64,
    pub modified_at: SystemTime,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreResult {
    pub trashed_path: String,
    pub restored_path: String,
}

#[derive(Debug, Error)]
pub enum VaultOpError {
    #[error(transparent)]
    Vault(#[from] VaultError),

    #[error("invalid vault operation: {0}")]
    InvalidRequest(&'static str),

    #[error("entry not found: {0}")]
    NotFound(String),

    #[error("entry already exists: {0}")]
    AlreadyExists(String),

    #[error("path must reference a Markdown file: {0}")]
    NotMarkdownFile(String),

    #[error("path is outside account scope: {0}")]
    Forbidden(String),

    #[error("vault operation lock poisoned")]
    LockPoisoned,

    #[error("filesystem operation failed for {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
}

/// 폴더 생성, 이동·이름 변경(링크 자동 갱신 포함) 및 `_trash/` 이동·복원을 담당합니다.
#[derive(Clone, Debug)]
pub struct VaultOrganizer {
    vault: VaultRoot,
    reader: MarkdownReader,
    index_sync: Option<SearchIndexSynchronizer>,
    op_lock: Arc<Mutex<()>>,
}

impl VaultOrganizer {
    #[must_use]
    pub fn new(
        vault: VaultRoot,
        max_markdown_bytes: u64,
        index_sync: Option<SearchIndexSynchronizer>,
    ) -> Self {
        Self {
            reader: MarkdownReader::new(vault.clone(), max_markdown_bytes),
            vault,
            index_sync,
            op_lock: Arc::new(Mutex::new(())),
        }
    }

    /// 새 디렉터리를 배타적으로 생성합니다.
    ///
    /// # Errors
    ///
    /// 부모 디렉터리가 없거나 이미 존재하거나 Vault 경계 정책을 위반하면 오류를 반환합니다.
    pub fn create_directory(&self, path: &CanonicalPath) -> Result<CanonicalPath, VaultOpError> {
        if is_under_trash(path) {
            return Err(VaultOpError::InvalidRequest(
                "cannot create directories directly inside _trash",
            ));
        }
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| VaultOpError::LockPoisoned)?;
        let absolute = self.vault.resolve_parent_for_create(path)?;
        fs::create_dir(&absolute).map_err(|source| map_create_dir_error(path.as_str(), source))?;
        Ok(path.clone())
    }

    /// 호스팅 사용자의 개인 전용 폴더(`users/<user_id>`)를 symlink/경로 탈출 검증과 함께 멱등 생성합니다.
    ///
    /// # Errors
    ///
    /// 사용자 ID가 유효한 경로 세그먼트가 아니거나 Vault 경계 정책 위반 또는 I/O 오류가 발생하면 [`VaultOpError`]를 반환합니다.
    pub fn ensure_user_folder(&self, user_id: &str) -> Result<CanonicalPath, VaultOpError> {
        self.ensure_user_folder_checked(user_id)
            .map(|(path, _)| path)
    }

    /// 호스팅 사용자의 개인 전용 폴더(`users/<user_id>`)를 생성하고, 이번에 새로 생성되었는지 여부도 반환합니다.
    ///
    /// # Errors
    ///
    /// 사용자 ID가 유효한 경로 세그먼트가 아니거나 Vault 경계 정책 위반 또는 I/O 오류가 발생하면 [`VaultOpError`]를 반환합니다.
    pub fn ensure_user_folder_checked(
        &self,
        user_id: &str,
    ) -> Result<(CanonicalPath, bool), VaultOpError> {
        let path = CanonicalPath::parse(&format!("users/{user_id}"))
            .map_err(|_| VaultOpError::InvalidRequest("invalid user folder path"))?;
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| VaultOpError::LockPoisoned)?;
        ensure_parent_directories_safe(&self.vault, &path)?;
        let absolute = self.vault.resolve_parent_for_create(&path)?;
        match fs::symlink_metadata(&absolute) {
            Ok(meta) if meta.file_type().is_symlink() => Err(VaultOpError::Vault(
                VaultError::SymlinkNotAllowed(path.to_string()),
            )),
            Ok(meta) if meta.is_dir() => Ok((path, false)),
            Ok(_) => Err(VaultOpError::AlreadyExists(path.to_string())),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&absolute)
                    .map_err(|source| map_create_dir_error(path.as_str(), source))?;
                Ok((path, true))
            }
            Err(source) => Err(VaultOpError::Io {
                path: path.to_string(),
                source,
            }),
        }
    }

    /// 초대 가입 트랜잭션이 실패했을 때 방금 만든 빈 `users/<user_id>` 폴더만 안전하게 정리합니다.
    /// 비어 있지 않은 폴더는 `fs::remove_dir`가 거부하므로 기존 사용자 데이터는 절대 삭제되지 않습니다.
    pub fn rollback_empty_user_folder(&self, user_id: &str) {
        let Ok(path) = CanonicalPath::parse(&format!("users/{user_id}")) else {
            return;
        };
        let Ok(_guard) = self.op_lock.lock() else {
            return;
        };
        if let Ok(absolute) = self.vault.resolve_existing(&path) {
            let _ = fs::remove_dir(&absolute);
        }
    }

    fn scan_scoped_notes(&self, scope: Option<&CanonicalPath>) -> Vec<MarkdownPath> {
        let (start_dir, mut segments) = match scope {
            Some(scope_path) => match self.vault.resolve_existing(scope_path) {
                Ok(dir) => (dir, scope_path.segments().map(str::to_owned).collect()),
                Err(_) => return Vec::new(),
            },
            None => (self.vault.canonical_path().to_path_buf(), Vec::new()),
        };
        let mut notes = Vec::new();
        scan_notes_recursive(&start_dir, &mut segments, &mut notes);
        notes.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        notes
    }
}

fn scan_notes_recursive(dir: &Path, segments: &mut Vec<String>, out: &mut Vec<MarkdownPath>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || (segments.is_empty() && name == TRASH_ROOT) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        segments.push(name);
        let rel = segments.join("/");
        if file_type.is_dir() {
            if CanonicalPath::parse(&rel).is_ok() {
                scan_notes_recursive(&entry.path(), segments, out);
            }
        } else if file_type.is_file()
            && let Ok(md_path) = MarkdownPath::parse(&rel)
        {
            out.push(md_path);
        }
        segments.pop();
    }
}

fn scope_allows_path(scope: Option<&CanonicalPath>, path: &CanonicalPath) -> bool {
    let Some(root) = scope else {
        return true;
    };
    path != root
        && path
            .as_str()
            .strip_prefix(root.as_str())
            .is_some_and(|tail| tail.starts_with('/'))
}

fn is_under_trash(path: &CanonicalPath) -> bool {
    path.segments().next() == Some(TRASH_ROOT)
}

fn is_descendant_of(candidate: &str, ancestor: &str) -> bool {
    candidate
        .strip_prefix(ancestor)
        .is_some_and(|tail| tail.starts_with('/'))
}

fn ensure_parent_directories_safe(
    vault: &VaultRoot,
    target: &CanonicalPath,
) -> Result<(), VaultOpError> {
    let segments: Vec<&str> = target.segments().collect();
    if segments.len() <= 1 {
        return Ok(());
    }
    let mut current = vault.canonical_path().to_path_buf();
    let mut rel_parts = Vec::new();
    for segment in &segments[..segments.len() - 1] {
        current.push(segment);
        rel_parts.push(*segment);
        match fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(VaultOpError::Vault(VaultError::SymlinkNotAllowed(
                    rel_parts.join("/"),
                )));
            }
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(VaultOpError::Vault(VaultError::NonDirectoryAncestor(
                    rel_parts.join("/"),
                )));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|source| VaultOpError::Io {
                    path: rel_parts.join("/"),
                    source,
                })?;
            }
            Err(source) => {
                return Err(VaultOpError::Io {
                    path: rel_parts.join("/"),
                    source,
                });
            }
        }
    }
    Ok(())
}

fn map_create_dir_error(path: &str, source: io::Error) -> VaultOpError {
    if source.kind() == io::ErrorKind::AlreadyExists {
        VaultOpError::AlreadyExists(path.to_owned())
    } else {
        VaultOpError::Io {
            path: path.to_owned(),
            source,
        }
    }
}
