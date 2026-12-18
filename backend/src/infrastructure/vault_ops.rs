use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use thiserror::Error;
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};

use crate::domain::path::{CanonicalPath, MarkdownPath};

use super::{
    index_sync::SearchIndexSynchronizer,
    markdown::MarkdownReader,
    vault::{VaultError, VaultRoot},
};

const TRASH_ROOT: &str = "_trash";
const DATE_FORMAT: &[FormatItem<'static>] = format_description!("[year]-[month]-[day]");
static TEMP_REWRITE_SEQ: AtomicU64 = AtomicU64::new(0);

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

    /// Markdown 파일 또는 디렉터리를 이동·이름 변경하고 권한 범위 내 링크를 갱신합니다.
    ///
    /// # Errors
    ///
    /// 대상이 없거나 이미 존재하거나 `_trash`를 침범하거나 순환 이동이면 오류를 반환합니다.
    pub fn move_entry(
        &self,
        from: &CanonicalPath,
        to: &CanonicalPath,
        scope: Option<&CanonicalPath>,
    ) -> Result<MoveResult, VaultOpError> {
        if from == to {
            return Err(VaultOpError::InvalidRequest(
                "source and destination paths must differ",
            ));
        }
        if is_under_trash(from) || is_under_trash(to) {
            return Err(VaultOpError::InvalidRequest(
                "use trash and restore endpoints for _trash paths",
            ));
        }
        if is_descendant_of(to.as_str(), from.as_str()) {
            return Err(VaultOpError::InvalidRequest(
                "cannot move a directory inside itself",
            ));
        }

        let _guard = self
            .op_lock
            .lock()
            .map_err(|_| VaultOpError::LockPoisoned)?;
        let src_abs = self.vault.resolve_existing(from)?;
        let src_meta = fs::symlink_metadata(&src_abs).map_err(|source| VaultOpError::Io {
            path: from.to_string(),
            source,
        })?;
        if src_meta.file_type().is_symlink() {
            return Err(VaultOpError::Vault(VaultError::SymlinkNotAllowed(
                from.to_string(),
            )));
        }

        let kind = if src_meta.is_dir() {
            MovedKind::Directory
        } else if src_meta.is_file() {
            if MarkdownPath::parse(from.as_str()).is_err() {
                return Err(VaultOpError::NotMarkdownFile(from.to_string()));
            }
            if MarkdownPath::parse(to.as_str()).is_err() {
                return Err(VaultOpError::NotMarkdownFile(to.to_string()));
            }
            MovedKind::File
        } else {
            return Err(VaultOpError::InvalidRequest(
                "only Markdown files and directories can be moved",
            ));
        };

        let dst_abs = self.vault.resolve_parent_for_create(to)?;

        // 이동 전 범위 내 노트 목록과 이동되는 노트 경로 매핑을 수집합니다.
        let notes_before = self.scan_scoped_notes(scope);
        let moved_pairs = collect_moved_pairs(kind, from.as_str(), to.as_str(), &notes_before);
        let old_to_new: HashMap<String, String> = moved_pairs.iter().cloned().collect();
        let new_to_old: HashMap<String, String> = moved_pairs
            .iter()
            .map(|(old, new)| (new.clone(), old.clone()))
            .collect();

        fs::rename(&src_abs, &dst_abs).map_err(|source| VaultOpError::Io {
            path: format!("{from} -> {to}"),
            source,
        })?;

        let notes_after = self.scan_scoped_notes(scope);
        let stem_counts_before = count_note_stems(&notes_before);
        let stem_counts_after = count_note_stems(&notes_after);

        let mut updated_links = Vec::new();
        for current_note in &notes_after {
            let previous_source_path = new_to_old
                .get(current_note.as_str())
                .map_or(current_note.as_str(), String::as_str);
            let Ok(doc) = self.reader.read(current_note) else {
                continue;
            };
            let (rewritten, count) = rewrite_links_in_document(
                previous_source_path,
                current_note.as_str(),
                &doc.content,
                &old_to_new,
                &stem_counts_before,
                &stem_counts_after,
            );
            if count > 0 && rewritten != doc.content {
                atomic_rewrite_file(&self.vault, current_note, &rewritten)?;
                updated_links.push(UpdatedLinkFile {
                    path: current_note.to_string(),
                    rewrites: count,
                });
            }
        }
        updated_links.sort_by(|a, b| a.path.cmp(&b.path));

        // 검색 인덱스를 갱신합니다 (best-effort).
        self.sync_moved_index(&moved_pairs, &updated_links);

        Ok(MoveResult {
            from: from.to_string(),
            to: to.to_string(),
            kind,
            updated_links,
        })
    }

    fn sync_moved_index(
        &self,
        moved_pairs: &[(String, String)],
        updated_links: &[UpdatedLinkFile],
    ) {
        let Some(sync) = &self.index_sync else {
            return;
        };
        for (old_path, new_path) in moved_pairs {
            if let Ok(old_md) = MarkdownPath::parse(old_path) {
                let _ = sync.delete_path(&old_md);
            }
            if let Ok(new_md) = MarkdownPath::parse(new_path)
                && let Ok(doc) = self.reader.read(&new_md)
            {
                let _ = sync.upsert_document(&doc);
            }
        }
        for updated in updated_links {
            if let Ok(md_path) = MarkdownPath::parse(&updated.path)
                && let Ok(doc) = self.reader.read(&md_path)
            {
                let _ = sync.upsert_document(&doc);
            }
        }
    }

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

fn atomic_rewrite_file(
    vault: &VaultRoot,
    path: &MarkdownPath,
    content: &str,
) -> Result<(), VaultOpError> {
    let target = vault.resolve_existing(path.as_canonical())?;
    let parent = target.parent().ok_or(VaultOpError::InvalidRequest(
        "target file has no parent directory",
    ))?;
    let seq = TEMP_REWRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".knowledgeos-rewrite-{}-{seq}.tmp",
        std::process::id()
    ));
    let write_res = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, &target)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    write_res.map_err(|source| VaultOpError::Io {
        path: path.to_string(),
        source,
    })
}

fn collect_moved_pairs(
    kind: MovedKind,
    from: &str,
    to: &str,
    notes_before: &[MarkdownPath],
) -> Vec<(String, String)> {
    match kind {
        MovedKind::File => vec![(from.to_owned(), to.to_owned())],
        MovedKind::Directory => {
            let prefix = format!("{from}/");
            notes_before
                .iter()
                .filter_map(|note| {
                    let tail = note.as_str().strip_prefix(&prefix)?;
                    Some((note.as_str().to_owned(), format!("{to}/{tail}")))
                })
                .collect()
        }
    }
}

fn count_note_stems(notes: &[MarkdownPath]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for note in notes {
        let stem = note_stem(note.as_str()).to_owned();
        *counts.entry(stem).or_insert(0) += 1;
    }
    counts
}

fn note_stem(path: &str) -> &str {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    file_name.strip_suffix(".md").unwrap_or(file_name)
}

fn rewrite_links_in_document(
    old_source_path: &str,
    new_source_path: &str,
    content: &str,
    old_to_new: &HashMap<String, String>,
    stem_counts_before: &HashMap<String, usize>,
    stem_counts_after: &HashMap<String, usize>,
) -> (String, usize) {
    let mut out = String::with_capacity(content.len());
    let mut rewrites = 0_usize;
    let mut in_frontmatter = false;
    let mut frontmatter_checked = false;
    let mut active_fence: Option<(char, usize)> = None;

    for segment in content.split_inclusive('\n') {
        let line_no_nl = segment.strip_suffix('\n').unwrap_or(segment);
        let line_clean = line_no_nl.strip_suffix('\r').unwrap_or(line_no_nl);
        let nl = &segment[line_no_nl.len()..];
        let trimmed = line_clean.trim_start();

        if !frontmatter_checked {
            frontmatter_checked = true;
            if line_clean == "---" {
                in_frontmatter = true;
                out.push_str(segment);
                continue;
            }
        } else if in_frontmatter {
            if line_clean == "---" || line_clean == "..." {
                in_frontmatter = false;
            }
            out.push_str(segment);
            continue;
        }

        if let Some((fc, flen)) = active_fence {
            let count = trimmed.chars().take_while(|c| *c == fc).count();
            if count >= flen && trimmed[count..].trim().is_empty() {
                active_fence = None;
            }
            out.push_str(segment);
            continue;
        }
        if let Some(first) = trimmed.chars().next()
            && (first == '`' || first == '~')
        {
            let count = trimmed.chars().take_while(|c| *c == first).count();
            if count >= 3 {
                active_fence = Some((first, count));
                out.push_str(segment);
                continue;
            }
        }

        let (rewritten_line, line_rewrites) = rewrite_line_outside_code(
            line_no_nl,
            old_source_path,
            new_source_path,
            old_to_new,
            stem_counts_before,
            stem_counts_after,
        );
        rewrites += line_rewrites;
        out.push_str(&rewritten_line);
        out.push_str(nl);
    }

    (out, rewrites)
}

fn rewrite_line_outside_code(
    line: &str,
    old_source_path: &str,
    new_source_path: &str,
    old_to_new: &HashMap<String, String>,
    stem_counts_before: &HashMap<String, usize>,
    stem_counts_after: &HashMap<String, usize>,
) -> (String, usize) {
    let mut out = String::with_capacity(line.len());
    let mut rewrites = 0_usize;
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Inline code span: skip untouched.
        if bytes[i] == b'`' {
            let start = i;
            let ticks = bytes[i..].iter().take_while(|b| **b == b'`').count();
            i += ticks;
            let needle = &line[start..start + ticks];
            if let Some(end_rel) = line[i..].find(needle) {
                i += end_rel + ticks;
            } else {
                i = bytes.len();
            }
            out.push_str(&line[start..i]);
            continue;
        }

        // Wikilink `[[...]]` (not embed `![[...]]`).
        if line[i..].starts_with("[[") && (i == 0 || bytes[i - 1] != b'!') {
            if let Some(close_rel) = line[i + 2..].find("]]") {
                let inner = &line[i + 2..i + 2 + close_rel];
                if let Some(replacement) =
                    rewrite_wikilink_inner(inner, old_to_new, stem_counts_before, stem_counts_after)
                {
                    out.push_str("[[");
                    out.push_str(&replacement);
                    out.push_str("]]");
                    rewrites += 1;
                } else {
                    out.push_str(&line[i..i + 2 + close_rel + 2]);
                }
                i += 2 + close_rel + 2;
                continue;
            }
        }

        // Standard Markdown link `[label](dest)` (not image `![alt](dest)`).
        if bytes[i] == b'['
            && !line[i..].starts_with("[[")
            && (i == 0 || bytes[i - 1] != b'!')
            && let Some(mid_rel) = line[i + 1..].find("](")
        {
            let label = &line[i + 1..i + 1 + mid_rel];
            if !label.contains('[') && !label.contains(']') {
                let dest_start = i + 1 + mid_rel + 2;
                if let Some(close_rel) = line[dest_start..].find(')') {
                    let dest = &line[dest_start..dest_start + close_rel];
                    if let Some(new_dest) =
                        rewrite_markdown_dest(dest, old_source_path, new_source_path, old_to_new)
                    {
                        out.push('[');
                        out.push_str(label);
                        out.push_str("](");
                        out.push_str(&new_dest);
                        out.push(')');
                        rewrites += 1;
                    } else {
                        out.push_str(&line[i..=(dest_start + close_rel)]);
                    }
                    i = dest_start + close_rel + 1;
                    continue;
                }
            }
        }

        let ch = line[i..].chars().next().expect("valid char boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, rewrites)
}

fn rewrite_wikilink_inner(
    inner: &str,
    old_to_new: &HashMap<String, String>,
    stem_counts_before: &HashMap<String, usize>,
    stem_counts_after: &HashMap<String, usize>,
) -> Option<String> {
    let (target_and_anchor, alias) = inner
        .split_once('|')
        .map_or((inner, None), |(left, right)| (left, Some(right)));
    let (raw_target, anchor) = target_and_anchor
        .split_once('#')
        .map_or((target_and_anchor, None), |(left, right)| {
            (left, Some(right))
        });
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return None;
    }

    let had_md_ext = Path::new(trimmed)
        .extension()
        .is_some_and(|ext| ext == "md");
    let query_md = if had_md_ext {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.md")
    };

    let matched: Vec<(&String, &String)> = if query_md.contains('/') {
        let suffix = format!("/{query_md}");
        old_to_new
            .iter()
            .filter(|(old, _)| *old == &query_md || old.ends_with(&suffix))
            .collect()
    } else {
        // Unqualified wikilink: only rewrite if it uniquely referred to this moved note.
        let stem = note_stem(&query_md);
        if stem_counts_before.get(stem).copied().unwrap_or(0) != 1 {
            return None;
        }
        old_to_new
            .iter()
            .filter(|(old, _)| note_stem(old) == stem)
            .collect()
    };

    if matched.len() != 1 {
        return None;
    }
    let (_, new_path) = matched[0];
    let new_stem = note_stem(new_path);
    let new_target =
        if query_md.contains('/') || stem_counts_after.get(new_stem).copied().unwrap_or(0) > 1 {
            if had_md_ext {
                new_path.clone()
            } else {
                new_path.strip_suffix(".md").unwrap_or(new_path).to_owned()
            }
        } else if had_md_ext {
            format!("{new_stem}.md")
        } else {
            new_stem.to_owned()
        };

    if new_target == trimmed {
        return None;
    }

    let mut rebuilt = new_target;
    if let Some(anchor) = anchor {
        rebuilt.push('#');
        rebuilt.push_str(anchor);
    }
    if let Some(alias) = alias {
        rebuilt.push('|');
        rebuilt.push_str(alias);
    }
    Some(rebuilt)
}

fn rewrite_markdown_dest(
    dest: &str,
    old_source_path: &str,
    new_source_path: &str,
    old_to_new: &HashMap<String, String>,
) -> Option<String> {
    let trimmed = dest.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("data:")
    {
        return None;
    }

    let (raw_path, anchor) = trimmed
        .split_once('#')
        .map_or((trimmed, None), |(left, right)| (left, Some(right)));
    if raw_path.is_empty() {
        return None;
    }

    let decoded = percent_decode_utf8(raw_path);
    let resolved_old = resolve_relative_path(old_source_path, &decoded)?;
    let target_old = if old_to_new.contains_key(&resolved_old) {
        resolved_old.clone()
    } else {
        let with_md = format!("{resolved_old}.md");
        if old_to_new.contains_key(&with_md) {
            with_md
        } else {
            resolved_old
        }
    };

    let target_new = old_to_new
        .get(&target_old)
        .map_or(target_old.as_str(), String::as_str);

    // Neither source nor target moved -> keep untouched.
    if old_source_path == new_source_path && target_new == target_old {
        return None;
    }

    let relative = compute_relative_path(new_source_path, target_new);
    let encoded = if raw_path.contains("%20") {
        relative.replace(' ', "%20")
    } else {
        relative
    };
    let mut rebuilt = encoded;
    if let Some(anchor) = anchor {
        rebuilt.push('#');
        rebuilt.push_str(anchor);
    }
    (rebuilt != trimmed).then_some(rebuilt)
}

fn resolve_relative_path(source_path: &str, raw_target: &str) -> Option<String> {
    if raw_target.is_empty() || raw_target.starts_with('/') || raw_target.contains('\\') {
        return None;
    }
    let mut stack: Vec<&str> = match source_path.rsplit_once('/') {
        Some((parent, _)) => parent.split('/').collect(),
        None => Vec::new(),
    };
    for segment in raw_target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            part if part.starts_with('.') => return None,
            part => stack.push(part),
        }
    }
    if stack.is_empty() {
        return None;
    }
    CanonicalPath::parse(&stack.join("/"))
        .ok()
        .map(|p| p.to_string())
}

fn compute_relative_path(from_file: &str, to_file: &str) -> String {
    let from_dirs: Vec<&str> = from_file
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').collect())
        .unwrap_or_default();
    let to_parts: Vec<&str> = to_file.split('/').collect();
    let to_dirs = &to_parts[..to_parts.len().saturating_sub(1)];
    let to_name = to_parts.last().copied().unwrap_or(to_file);

    let mut common = 0;
    while common < from_dirs.len() && common < to_dirs.len() && from_dirs[common] == to_dirs[common]
    {
        common += 1;
    }

    let mut parts = Vec::new();
    let up = from_dirs.len() - common;
    if up == 0 {
        parts.push(".");
    } else {
        parts.extend(std::iter::repeat_n("..", up));
    }
    parts.extend_from_slice(&to_dirs[common..]);
    parts.push(to_name);
    parts.join("/")
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
        {
            decoded.push((high << 4) | low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| input.to_owned())
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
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
