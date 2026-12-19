use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::{
    domain::path::{CanonicalPath, MarkdownPath},
    infrastructure::vault::VaultError,
};

use super::{
    RestoreResult, TRASH_ROOT, TrashEntry, TrashResult, VaultOpError, VaultOrganizer,
    ensure_parent_directories_safe, is_under_trash, scope_allows_path,
};

const DATE_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");

impl VaultOrganizer {
    /// Markdown 파일을 삭제하지 않고 `_trash/<YYYY-MM-DD>/...`로 이동합니다.
    ///
    /// # Errors
    ///
    /// 파일이 없거나 이미 `_trash/` 아래에 있거나 이동 I/O가 실패하면 오류를 반환합니다.
    pub fn trash_file(&self, path: &MarkdownPath) -> Result<TrashResult, VaultOpError> {
        if is_under_trash(path.as_canonical()) {
            return Err(VaultOpError::InvalidRequest("file is already in _trash"));
        }
        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| VaultOpError::LockPoisoned)?;
        let src_abs = self.vault.resolve_existing(path.as_canonical())?;
        let meta = fs::symlink_metadata(&src_abs).map_err(|source| VaultOpError::Io {
            path: path.to_string(),
            source,
        })?;
        if meta.file_type().is_symlink() {
            return Err(VaultOpError::Vault(VaultError::SymlinkNotAllowed(
                path.to_string(),
            )));
        }
        if !meta.is_file() {
            return Err(VaultOpError::NotMarkdownFile(path.to_string()));
        }

        let today = OffsetDateTime::now_utc()
            .format(DATE_FORMAT)
            .unwrap_or_else(|_| "1970-01-01".to_owned());
        let (trashed_rel, trashed_abs) = self.allocate_trash_target(&today, path.as_str())?;
        fs::rename(&src_abs, &trashed_abs).map_err(|source| VaultOpError::Io {
            path: path.to_string(),
            source,
        })?;

        if let Some(sync) = &self.index_sync {
            let _ = sync.delete_path(path);
        }

        Ok(TrashResult {
            path: path.to_string(),
            trashed_path: trashed_rel,
        })
    }

    /// 계정 권한 범위(`scope`)에 속하는 `_trash/` 항목 목록을 반환합니다.
    #[must_use]
    pub fn list_trash(&self, scope: Option<&CanonicalPath>) -> Vec<TrashEntry> {
        let Ok(trash_root_path) = CanonicalPath::parse(TRASH_ROOT) else {
            return Vec::new();
        };
        let Ok(trash_abs) = self.vault.resolve_existing(&trash_root_path) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        let mut segments = vec![TRASH_ROOT.to_owned()];
        scan_trash_directory(&trash_abs, &mut segments, scope, &mut entries);
        entries.sort_by(|a, b| {
            b.trashed_date
                .cmp(&a.trashed_date)
                .then_with(|| a.original_path.cmp(&b.original_path))
        });
        entries
    }

    /// `_trash/<date>/<original_path>` 파일을 원래 경로(또는 지정된 허용 경로)로 복원합니다.
    ///
    /// # Errors
    ///
    /// 휴지통 경로 형식이 맞지 않거나, 권한 밖이거나, 대상 경로에 이미 파일이 있으면 오류를 반환합니다.
    pub fn restore_trash(
        &self,
        trashed_path: &MarkdownPath,
        target_override: Option<&MarkdownPath>,
        scope: Option<&CanonicalPath>,
    ) -> Result<RestoreResult, VaultOpError> {
        let (_, inferred_original) = parse_trash_components(trashed_path.as_str())
            .ok_or(VaultOpError::InvalidRequest("invalid _trash entry path"))?;
        let inferred_md = MarkdownPath::parse(&inferred_original)
            .map_err(|_| VaultOpError::NotMarkdownFile(inferred_original.clone()))?;
        if !scope_allows_path(scope, inferred_md.as_canonical()) {
            return Err(VaultOpError::Forbidden(inferred_original));
        }

        let destination = target_override.unwrap_or(&inferred_md);
        if is_under_trash(destination.as_canonical()) {
            return Err(VaultOpError::InvalidRequest(
                "cannot restore a file into _trash",
            ));
        }
        if !scope_allows_path(scope, destination.as_canonical()) {
            return Err(VaultOpError::Forbidden(destination.to_string()));
        }

        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| VaultOpError::LockPoisoned)?;
        let src_abs = self.vault.resolve_existing(trashed_path.as_canonical())?;
        let src_meta = fs::symlink_metadata(&src_abs).map_err(|source| VaultOpError::Io {
            path: trashed_path.to_string(),
            source,
        })?;
        if src_meta.file_type().is_symlink() {
            return Err(VaultOpError::Vault(VaultError::SymlinkNotAllowed(
                trashed_path.to_string(),
            )));
        }
        if !src_meta.is_file() {
            return Err(VaultOpError::NotMarkdownFile(trashed_path.to_string()));
        }

        ensure_parent_directories_safe(&self.vault, destination.as_canonical())?;
        let dst_abs = self
            .vault
            .resolve_parent_for_create(destination.as_canonical())?;
        if fs::symlink_metadata(&dst_abs).is_ok() {
            return Err(VaultOpError::AlreadyExists(destination.to_string()));
        }

        fs::rename(&src_abs, &dst_abs).map_err(|source| VaultOpError::Io {
            path: destination.to_string(),
            source,
        })?;

        if let Some(sync) = &self.index_sync
            && let Ok(doc) = self.reader.read(destination)
        {
            let _ = sync.upsert_document(&doc);
        }

        Ok(RestoreResult {
            trashed_path: trashed_path.to_string(),
            restored_path: destination.to_string(),
        })
    }

    fn allocate_trash_target(
        &self,
        date: &str,
        original_path: &str,
    ) -> Result<(String, PathBuf), VaultOpError> {
        let base_rel = format!("{TRASH_ROOT}/{date}/{original_path}");
        for suffix in 0_u32..1000 {
            let candidate_rel = if suffix == 0 {
                base_rel.clone()
            } else {
                let stem = base_rel.strip_suffix(".md").unwrap_or(&base_rel);
                format!("{stem}-{suffix}.md")
            };
            let canonical = CanonicalPath::parse(&candidate_rel).map_err(|_| {
                VaultOpError::InvalidRequest("trashed path exceeds path policy limits")
            })?;
            ensure_parent_directories_safe(&self.vault, &canonical)?;
            let abs = self.vault.resolve_parent_for_create(&canonical)?;
            match fs::symlink_metadata(&abs) {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Ok((candidate_rel, abs));
                }
                Err(source) => {
                    return Err(VaultOpError::Io {
                        path: candidate_rel,
                        source,
                    });
                }
            }
        }
        Err(VaultOpError::AlreadyExists(base_rel))
    }
}

fn scan_trash_directory(
    dir: &Path,
    segments: &mut Vec<String>,
    scope: Option<&CanonicalPath>,
    out: &mut Vec<TrashEntry>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        segments.push(name);
        let rel = segments.join("/");
        if meta.is_dir() {
            if CanonicalPath::parse(&rel).is_ok() {
                scan_trash_directory(&entry.path(), segments, scope, out);
            }
        } else if meta.is_file()
            && MarkdownPath::parse(&rel).is_ok()
            && let Some((date, original_path)) = parse_trash_components(&rel)
            && let Ok(original_canonical) = CanonicalPath::parse(&original_path)
            && scope_allows_path(scope, &original_canonical)
        {
            let modified_at = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push(TrashEntry {
                trashed_path: rel,
                original_path,
                trashed_date: date,
                size: meta.len(),
                modified_at,
            });
        }
        segments.pop();
    }
}

fn parse_trash_components(trashed_path: &str) -> Option<(String, String)> {
    let rest = trashed_path.strip_prefix("_trash/")?;
    let (date, original) = rest.split_once('/')?;
    if date.is_empty() || original.is_empty() {
        return None;
    }
    Some((date.to_owned(), original.to_owned()))
}
