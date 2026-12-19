use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    domain::path::{CanonicalPath, MarkdownPath},
    infrastructure::vault::{VaultError, VaultRoot},
};

use super::{
    MoveResult, MovedKind, UpdatedLinkFile, VaultOpError, VaultOrganizer, is_descendant_of,
    is_under_trash,
};

static TEMP_REWRITE_SEQ: AtomicU64 = AtomicU64::new(0);

impl VaultOrganizer {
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
