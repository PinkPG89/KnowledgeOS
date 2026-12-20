use std::{collections::HashSet, fs, ops::Range, path::Path};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::domain::{
    links::{
        Backlink, DocumentHeading, DocumentMetadata, LinkKind, LinkResolutionStatus,
        LinkTargetKind, ResolvedLink,
    },
    path::{AttachmentKind, AttachmentPath, CanonicalPath, MarkdownPath},
};

use super::{
    markdown::{MarkdownReadError, MarkdownReader},
    markdown_projection::MarkdownProjectionParser,
    vault::VaultRoot,
};

const TRASH_ROOT: &str = "_trash";

/// 계정 권한 범위(`scope`) 안에서 문서의 헤딩, 나가는 링크·첨부 후보와 백링크를 해석합니다.
#[derive(Clone, Debug)]
pub struct VaultLinkResolver {
    vault: VaultRoot,
    reader: MarkdownReader,
}

impl VaultLinkResolver {
    #[must_use]
    pub fn new(vault: VaultRoot, max_markdown_bytes: u64) -> Self {
        Self {
            reader: MarkdownReader::new(vault.clone(), max_markdown_bytes),
            vault,
        }
    }

    /// 단일 Markdown 문서의 제목, 태그, 헤딩, 링크 해석 결과와 백링크를 계산합니다.
    ///
    /// # Errors
    ///
    /// 요청한 문서를 읽을 수 없거나 Vault 정책을 위반하면 [`MarkdownReadError`]를 반환합니다.
    pub fn resolve_document(
        &self,
        path: &MarkdownPath,
        scope: Option<&CanonicalPath>,
    ) -> Result<DocumentMetadata, MarkdownReadError> {
        let document = self.reader.read(path)?;
        let projection = MarkdownProjectionParser::parse(&document);
        let headings = extract_headings(&document.content);

        let catalog = self.scan_catalog(scope);
        let extracted = extract_links(&document.content);
        let links = extracted
            .into_iter()
            .map(|link| resolve_link(path.as_str(), &link, &catalog))
            .collect();

        let mut backlinks = Vec::new();
        let mut seen_backlinks = HashSet::new();
        for other_path in &catalog.notes {
            if other_path == path {
                continue;
            }
            let other_doc = match self.reader.read(other_path) {
                Ok(doc) => doc,
                Err(error) => {
                    tracing::warn!(%error, path = %other_path, "skipping unreadable note during backlink resolution");
                    continue;
                }
            };
            let other_projection = MarkdownProjectionParser::parse(&other_doc);
            for raw_link in extract_links(&other_doc.content) {
                let resolved = resolve_link(other_path.as_str(), &raw_link, &catalog);
                if resolved.target_kind == LinkTargetKind::Note
                    && resolved
                        .candidates
                        .iter()
                        .any(|candidate| candidate == path.as_str())
                {
                    let key = (other_path.as_str().to_owned(), resolved.raw.clone());
                    if seen_backlinks.insert(key) {
                        backlinks.push(Backlink {
                            path: other_path.as_str().to_owned(),
                            title: other_projection.title.clone(),
                            raw: resolved.raw,
                            anchor: resolved.anchor,
                            ambiguous: resolved.status == LinkResolutionStatus::Ambiguous,
                        });
                    }
                }
            }
        }
        backlinks.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.raw.cmp(&right.raw))
        });

        Ok(DocumentMetadata {
            path: document.path,
            title: projection.title,
            tags: projection.tags,
            headings,
            links,
            backlinks,
        })
    }

    fn scan_catalog(&self, scope: Option<&CanonicalPath>) -> VaultCatalog {
        let mut catalog = VaultCatalog::default();
        let (start_dir, mut relative_segments) = match scope {
            Some(scope_path) => match self.vault.resolve_existing(scope_path) {
                Ok(dir) => (
                    dir,
                    scope_path.segments().map(str::to_owned).collect::<Vec<_>>(),
                ),
                Err(_) => return catalog,
            },
            None => (self.vault.canonical_path().to_path_buf(), Vec::new()),
        };

        scan_catalog_directory(&start_dir, &mut relative_segments, &mut catalog);
        catalog.notes.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        catalog
            .attachments
            .sort_by(|a, b| a.as_str().cmp(b.as_str()));
        catalog
    }
}

#[derive(Default)]
struct VaultCatalog {
    notes: Vec<MarkdownPath>,
    attachments: Vec<AttachmentPath>,
}

fn scan_catalog_directory(
    absolute: &Path,
    relative_segments: &mut Vec<String>,
    catalog: &mut VaultCatalog,
) {
    let Ok(read_dir) = fs::read_dir(absolute) else {
        return;
    };
    for entry in read_dir.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || (relative_segments.is_empty() && name == TRASH_ROOT) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }

        relative_segments.push(name);
        let raw_path = relative_segments.join("/");
        if file_type.is_dir() {
            if CanonicalPath::parse(&raw_path).is_ok() {
                scan_catalog_directory(&entry.path(), relative_segments, catalog);
            }
        } else if file_type.is_file() {
            if let Ok(note) = MarkdownPath::parse(&raw_path) {
                catalog.notes.push(note);
            } else if let Ok(attachment) = AttachmentPath::parse(&raw_path) {
                catalog.attachments.push(attachment);
            }
        }
        relative_segments.pop();
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ExtractedLink {
    kind: LinkKind,
    raw: String,
    dest: String,
    label: String,
}

fn extract_headings(content: &str) -> Vec<DocumentHeading> {
    let mut headings = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut index = 0;

    if lines.first().copied() == Some("---")
        && let Some(end_offset) = lines[1..]
            .iter()
            .position(|line| *line == "---" || *line == "...")
    {
        index = end_offset + 2;
    }

    let mut active_fence: Option<(char, usize)> = None;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim_start();
        if let Some((fence_char, fence_len)) = active_fence {
            if is_closing_fence(trimmed, fence_char, fence_len) {
                active_fence = None;
            }
            index += 1;
            continue;
        }
        if let Some(fence) = opening_fence(trimmed) {
            active_fence = Some(fence);
            index += 1;
            continue;
        }

        if let Some((level, text)) = parse_atx_heading(trimmed) {
            headings.push(DocumentHeading {
                level,
                anchor: text.clone(),
                text,
                line: index + 1,
            });
        }
        index += 1;
    }

    headings
}

fn opening_fence(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|ch| *ch == first).count();
    (count >= 3).then_some((first, count))
}

fn is_closing_fence(trimmed: &str, fence_char: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|ch| *ch == fence_char).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_atx_heading(trimmed: &str) -> Option<(u8, String)> {
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let cleaned = rest.trim().trim_end_matches('#').trim();
    if cleaned.is_empty() {
        return None;
    }
    let level = u8::try_from(hashes).ok()?;
    Some((level, cleaned.to_owned()))
}

fn strip_frontmatter_for_links(content: &str) -> &str {
    let delimiter_length = if content.starts_with("---\n") {
        4
    } else if content.starts_with("---\r\n") {
        5
    } else {
        return content;
    };
    let mut offset = delimiter_length;
    for segment in content[delimiter_length..].split_inclusive('\n') {
        let line = segment
            .strip_suffix('\n')
            .unwrap_or(segment)
            .strip_suffix('\r')
            .unwrap_or(segment);
        if line == "---" || line == "..." {
            return &content[offset + segment.len()..];
        }
        offset += segment.len();
    }
    content
}

fn extract_links(content: &str) -> Vec<ExtractedLink> {
    let body = strip_frontmatter_for_links(content);
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;

    let mut links = Vec::new();
    let mut excluded_ranges: Vec<Range<usize>> = Vec::new();
    let mut in_code_block = false;
    let mut code_block_start = None;
    let mut active_md_link: Option<(LinkKind, String, String, usize)> = None;

    for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
                code_block_start = Some(range.start);
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                if let Some(start) = code_block_start.take() {
                    excluded_ranges.push(start..range.end);
                }
            }
            Event::Code(value) => {
                excluded_ranges.push(range);
                if let Some((_, _, label, _)) = active_md_link.as_mut() {
                    label.push_str(&value);
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                excluded_ranges.push(range);
            }
            Event::Start(Tag::Link { dest_url, .. }) if !in_code_block => {
                active_md_link = Some((
                    LinkKind::Markdown,
                    dest_url.to_string(),
                    String::new(),
                    range.start,
                ));
            }
            Event::Start(Tag::Image { dest_url, .. }) if !in_code_block => {
                active_md_link = Some((
                    LinkKind::MarkdownImage,
                    dest_url.to_string(),
                    String::new(),
                    range.start,
                ));
            }
            Event::Text(value) if !in_code_block => {
                if let Some((_, _, label, _)) = active_md_link.as_mut() {
                    label.push_str(&value);
                }
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((kind, dest, label, start)) = active_md_link.take() {
                    let raw = body
                        .get(start..range.end)
                        .unwrap_or(&dest)
                        .trim()
                        .to_owned();
                    let trimmed_dest = dest.trim().to_owned();
                    if !trimmed_dest.is_empty() && !is_external_url(&trimmed_dest) {
                        push_unique_link(
                            &mut links,
                            ExtractedLink {
                                kind,
                                raw,
                                label: if label.trim().is_empty() {
                                    trimmed_dest.clone()
                                } else {
                                    label.trim().to_owned()
                                },
                                dest: trimmed_dest,
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }

    let mut cursor = 0;
    for range in &excluded_ranges {
        if cursor < range.start {
            extract_wiki_links(&body[cursor..range.start], &mut links);
        }
        cursor = cursor.max(range.end);
    }
    if cursor < body.len() {
        extract_wiki_links(&body[cursor..], &mut links);
    }

    links
}

fn extract_wiki_links(text: &str, links: &mut Vec<ExtractedLink>) {
    let mut remainder = text;
    while let Some(opening) = remainder.find("[[") {
        let embedded = remainder[..opening].ends_with('!');
        let candidate = &remainder[opening + 2..];
        let Some(closing) = candidate.find("]]") else {
            break;
        };
        let inner = &candidate[..closing];
        if !inner.contains('\n') && !inner.contains('\r') {
            let (dest_part, alias_part) = inner
                .split_once('|')
                .map_or((inner, None), |(dest, alias)| (dest, Some(alias)));
            let dest = dest_part.trim();
            if !dest.is_empty() {
                let raw = if embedded {
                    format!("![[{inner}]]")
                } else {
                    format!("[[{inner}]]")
                };
                let label = alias_part
                    .map(str::trim)
                    .filter(|alias| !alias.is_empty())
                    .map_or_else(|| dest.to_owned(), str::to_owned);
                push_unique_link(
                    links,
                    ExtractedLink {
                        kind: if embedded {
                            LinkKind::WikiEmbed
                        } else {
                            LinkKind::Wiki
                        },
                        raw,
                        dest: dest.to_owned(),
                        label,
                    },
                );
            }
        }
        remainder = &candidate[closing + 2..];
    }
}

fn push_unique_link(links: &mut Vec<ExtractedLink>, link: ExtractedLink) {
    if !links.contains(&link) {
        links.push(link);
    }
}

fn is_external_url(dest: &str) -> bool {
    let lower = dest.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("data:")
}

fn resolve_link(source_path: &str, link: &ExtractedLink, catalog: &VaultCatalog) -> ResolvedLink {
    match link.kind {
        LinkKind::Markdown | LinkKind::MarkdownImage => {
            resolve_markdown_link(source_path, link, catalog)
        }
        LinkKind::Wiki | LinkKind::WikiEmbed => resolve_wiki_link(source_path, link, catalog),
    }
}

fn resolve_markdown_link(
    source_path: &str,
    link: &ExtractedLink,
    catalog: &VaultCatalog,
) -> ResolvedLink {
    let (raw_path, raw_anchor) = split_anchor(&link.dest);
    let target = percent_decode_utf8(raw_path.trim());
    let anchor = raw_anchor
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(percent_decode_utf8);

    if target.is_empty() {
        return ResolvedLink {
            kind: link.kind,
            raw: link.raw.clone(),
            target: String::new(),
            anchor,
            label: link.label.clone(),
            target_kind: LinkTargetKind::Note,
            status: LinkResolutionStatus::Resolved,
            candidates: vec![source_path.to_owned()],
        };
    }

    let target_kind = if link.kind == LinkKind::MarkdownImage
        || AttachmentKind::from_file_name(&target).is_some()
    {
        LinkTargetKind::Attachment
    } else {
        LinkTargetKind::Note
    };

    let Some(normalized) = resolve_relative_path(source_path, &target) else {
        return ResolvedLink {
            kind: link.kind,
            raw: link.raw.clone(),
            target,
            anchor,
            label: link.label.clone(),
            target_kind,
            status: LinkResolutionStatus::Unresolved,
            candidates: Vec::new(),
        };
    };

    let candidates = match target_kind {
        LinkTargetKind::Note => {
            let exact = catalog
                .notes
                .iter()
                .find(|note| note.as_str() == normalized)
                .or_else(|| {
                    let with_md = format!("{normalized}.md");
                    catalog.notes.iter().find(|note| note.as_str() == with_md)
                });
            exact
                .map(|note| vec![note.as_str().to_owned()])
                .unwrap_or_default()
        }
        LinkTargetKind::Attachment => catalog
            .attachments
            .iter()
            .find(|attachment| attachment.as_str() == normalized)
            .map(|attachment| vec![attachment.as_str().to_owned()])
            .unwrap_or_default(),
    };

    let status = status_for_candidates(&candidates);
    ResolvedLink {
        kind: link.kind,
        raw: link.raw.clone(),
        target,
        anchor,
        label: link.label.clone(),
        target_kind,
        status,
        candidates,
    }
}

fn resolve_wiki_link(
    source_path: &str,
    link: &ExtractedLink,
    catalog: &VaultCatalog,
) -> ResolvedLink {
    let (raw_target, raw_anchor) = split_anchor(&link.dest);
    let target = raw_target.trim().to_owned();
    let anchor = raw_anchor
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);

    if target.is_empty() {
        return ResolvedLink {
            kind: link.kind,
            raw: link.raw.clone(),
            target: String::new(),
            anchor,
            label: link.label.clone(),
            target_kind: LinkTargetKind::Note,
            status: LinkResolutionStatus::Resolved,
            candidates: vec![source_path.to_owned()],
        };
    }

    let is_attachment = AttachmentKind::from_file_name(&target).is_some();
    let target_kind = if is_attachment {
        LinkTargetKind::Attachment
    } else {
        LinkTargetKind::Note
    };

    if target.contains('\\') || target.contains('\0') || target.chars().any(char::is_control) {
        return ResolvedLink {
            kind: link.kind,
            raw: link.raw.clone(),
            target,
            anchor,
            label: link.label.clone(),
            target_kind,
            status: LinkResolutionStatus::Unresolved,
            candidates: Vec::new(),
        };
    }

    let cleaned_target = target.trim_start_matches("./");
    let candidates = match target_kind {
        LinkTargetKind::Attachment => match_attachment_candidates(cleaned_target, catalog),
        LinkTargetKind::Note => match_note_candidates(cleaned_target, catalog),
    };

    let status = status_for_candidates(&candidates);
    ResolvedLink {
        kind: link.kind,
        raw: link.raw.clone(),
        target,
        anchor,
        label: link.label.clone(),
        target_kind,
        status,
        candidates,
    }
}

fn match_note_candidates(query: &str, catalog: &VaultCatalog) -> Vec<String> {
    let normalized = if Path::new(query)
        .extension()
        .is_some_and(|extension| extension == "md")
    {
        query.to_owned()
    } else {
        format!("{query}.md")
    };
    if normalized.contains('/') {
        if let Some(exact) = catalog
            .notes
            .iter()
            .find(|note| note.as_str() == normalized)
        {
            return vec![exact.as_str().to_owned()];
        }
        let suffix = format!("/{normalized}");
        return catalog
            .notes
            .iter()
            .filter(|note| note.as_str().ends_with(&suffix))
            .map(|note| note.as_str().to_owned())
            .collect();
    }

    catalog
        .notes
        .iter()
        .filter(|note| file_name(note.as_str()) == normalized)
        .map(|note| note.as_str().to_owned())
        .collect()
}

fn match_attachment_candidates(query: &str, catalog: &VaultCatalog) -> Vec<String> {
    if query.contains('/') {
        if let Some(exact) = catalog
            .attachments
            .iter()
            .find(|item| item.as_str() == query)
        {
            return vec![exact.as_str().to_owned()];
        }
        let suffix = format!("/{query}");
        return catalog
            .attachments
            .iter()
            .filter(|item| item.as_str().ends_with(&suffix))
            .map(|item| item.as_str().to_owned())
            .collect();
    }

    let exact_matches: Vec<String> = catalog
        .attachments
        .iter()
        .filter(|item| file_name(item.as_str()) == query)
        .map(|item| item.as_str().to_owned())
        .collect();
    if !exact_matches.is_empty() {
        return exact_matches;
    }

    catalog
        .attachments
        .iter()
        .filter(|item| file_name(item.as_str()).eq_ignore_ascii_case(query))
        .map(|item| item.as_str().to_owned())
        .collect()
}

fn status_for_candidates(candidates: &[String]) -> LinkResolutionStatus {
    match candidates.len() {
        0 => LinkResolutionStatus::Unresolved,
        1 => LinkResolutionStatus::Resolved,
        _ => LinkResolutionStatus::Ambiguous,
    }
}

fn split_anchor(dest: &str) -> (&str, Option<&str>) {
    dest.split_once('#')
        .map_or((dest, None), |(target, anchor)| (target, Some(anchor)))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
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
    let joined = stack.join("/");
    CanonicalPath::parse(&joined)
        .ok()
        .map(|path| path.to_string())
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

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{VaultLinkResolver, extract_headings};
    use crate::{
        domain::{
            links::{LinkKind, LinkResolutionStatus, LinkTargetKind},
            path::{CanonicalPath, MarkdownPath},
        },
        infrastructure::vault::VaultRoot,
    };

    fn setup_link_vault() -> TempDir {
        let dir = TempDir::new().expect("tempdir");
        for folder in [
            "team/notes/a",
            "team/notes/b",
            "team/notes/_attachments",
            "team/private",
        ] {
            fs::create_dir_all(dir.path().join(folder)).expect("mkdir");
        }
        fs::write(
            dir.path().join("team/notes/회의 메모.md"),
            "---\ntitle: 회의 메모\ntags: [mac]\n---\n\n# 회의 메모\n\n## 결정 사항\n\n- 상대: [샘플](./a/공통.md#개요)\n- 동명: [[공통#세부 내용|공통 보기]]\n- 경로지정: [[b/공통]]\n- 자체앵커: [[#결정 사항]]\n- 그림: ![[도표 1.png]]\n- PDF: ![[명세서.pdf]]\n- 비공개시도: [비밀](../private/비밀.md)\n",
        )
        .expect("write main");
        fs::write(
            dir.path().join("team/notes/a/공통.md"),
            "# 공통 A\n\n## 개요\n\n[[회의 메모#결정 사항]]\n",
        )
        .expect("write a");
        fs::write(
            dir.path().join("team/notes/b/공통.md"),
            "# 공통 B\n\n## 세부 내용\n\n[회의로](../회의%20메모.md)\n",
        )
        .expect("write b");
        fs::write(
            dir.path().join("team/private/비밀.md"),
            "# 비밀\n\n[[회의 메모]]\n",
        )
        .expect("write private");
        fs::write(dir.path().join("team/private/공통.md"), "# 비공개 동명\n")
            .expect("write private dup");
        fs::write(
            dir.path().join("team/notes/_attachments/도표 1.png"),
            [0x89, b'P', b'N', b'G'],
        )
        .expect("write png");
        fs::write(
            dir.path().join("team/notes/_attachments/명세서.pdf"),
            b"%PDF-1.4\n%%EOF\n",
        )
        .expect("write pdf");
        dir
    }

    #[test]
    fn resolves_relative_wikilinks_ambiguous_names_attachments_and_backlinks_within_scope() {
        let dir = setup_link_vault();
        let resolver =
            VaultLinkResolver::new(VaultRoot::open(dir.path()).expect("vault"), 1024 * 1024);
        let scope = CanonicalPath::parse("team/notes").expect("scope");
        let target = MarkdownPath::parse("team/notes/회의 메모.md").expect("path");
        let meta = resolver
            .resolve_document(&target, Some(&scope))
            .expect("resolve metadata");

        assert_eq!(meta.title, "회의 메모");
        assert_eq!(meta.headings.len(), 2);
        assert_eq!(meta.headings[1].text, "결정 사항");
        assert_eq!(meta.headings[1].line, 8);

        let relative = meta
            .links
            .iter()
            .find(|link| link.kind == LinkKind::Markdown && link.target == "./a/공통.md")
            .expect("relative link");
        assert_eq!(relative.status, LinkResolutionStatus::Resolved);
        assert_eq!(relative.anchor.as_deref(), Some("개요"));
        assert_eq!(relative.candidates, vec!["team/notes/a/공통.md"]);

        let ambiguous = meta
            .links
            .iter()
            .find(|link| link.kind == LinkKind::Wiki && link.target == "공통")
            .expect("ambiguous wikilink");
        assert_eq!(ambiguous.status, LinkResolutionStatus::Ambiguous);
        assert_eq!(ambiguous.anchor.as_deref(), Some("세부 내용"));
        assert_eq!(ambiguous.label, "공통 보기");
        assert_eq!(
            ambiguous.candidates,
            vec!["team/notes/a/공통.md", "team/notes/b/공통.md"]
        );

        let disambiguated = meta
            .links
            .iter()
            .find(|link| link.kind == LinkKind::Wiki && link.target == "b/공통")
            .expect("path-qualified wikilink");
        assert_eq!(disambiguated.status, LinkResolutionStatus::Resolved);
        assert_eq!(disambiguated.candidates, vec!["team/notes/b/공통.md"]);

        let png = meta
            .links
            .iter()
            .find(|link| link.kind == LinkKind::WikiEmbed && link.target == "도표 1.png")
            .expect("png embed");
        assert_eq!(png.target_kind, LinkTargetKind::Attachment);
        assert_eq!(png.status, LinkResolutionStatus::Resolved);
        assert_eq!(png.candidates, vec!["team/notes/_attachments/도표 1.png"]);

        let pdf = meta
            .links
            .iter()
            .find(|link| link.kind == LinkKind::WikiEmbed && link.target == "명세서.pdf")
            .expect("pdf embed");
        assert_eq!(pdf.target_kind, LinkTargetKind::Attachment);
        assert_eq!(pdf.status, LinkResolutionStatus::Resolved);
        assert_eq!(pdf.candidates, vec!["team/notes/_attachments/명세서.pdf"]);

        let private_link = meta
            .links
            .iter()
            .find(|link| link.target == "../private/비밀.md")
            .expect("private link");
        assert_eq!(private_link.status, LinkResolutionStatus::Unresolved);
        assert_eq!(private_link.candidates, Vec::<String>::new());

        let backlink_paths: Vec<&str> = meta.backlinks.iter().map(|b| b.path.as_str()).collect();
        assert_eq!(
            backlink_paths,
            vec!["team/notes/a/공통.md", "team/notes/b/공통.md"]
        );
        assert_eq!(meta.backlinks[0].anchor.as_deref(), Some("결정 사항"));
    }

    #[test]
    fn headings_skip_frontmatter_and_fenced_code_blocks() {
        let content = "---\ntitle: 무시\n---\n\n# 첫 제목\n\n```sh\n# 주석\n```\n\n## 둘째 제목\n";
        let headings = extract_headings(content);
        assert_eq!(headings.len(), 2);
        assert_eq!(headings[0].text, "첫 제목");
        assert_eq!(headings[0].line, 5);
        assert_eq!(headings[1].text, "둘째 제목");
        assert_eq!(headings[1].line, 11);
    }
}
