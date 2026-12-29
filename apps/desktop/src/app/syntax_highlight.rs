use eframe::egui::{
    Color32, FontFamily, FontId, Stroke,
    text::{LayoutJob, TextFormat},
};

use super::theme::SurfacePalette;

const EDITOR_FONT_SIZE: f32 = 15.5;
const EDITOR_MONO_SIZE: f32 = 14.5;

#[derive(Clone, Copy)]
struct InlineStyle {
    font_size: f32,
    color: Color32,
    background: Color32,
    italics: bool,
    underline: bool,
    strikethrough: bool,
    monospace: bool,
}

impl InlineStyle {
    fn base(color: Color32) -> Self {
        Self {
            font_size: EDITOR_FONT_SIZE,
            color,
            background: Color32::TRANSPARENT,
            italics: false,
            underline: false,
            strikethrough: false,
            monospace: false,
        }
    }

    fn to_format(self) -> TextFormat {
        let family = if self.monospace {
            FontFamily::Monospace
        } else {
            FontFamily::Proportional
        };
        let mut fmt = TextFormat::simple(FontId::new(self.font_size, family), self.color);
        fmt.background = self.background;
        fmt.italics = self.italics;
        if self.underline {
            fmt.underline = Stroke::new(1.0, self.color);
        }
        if self.strikethrough {
            fmt.strikethrough = Stroke::new(1.0, self.color);
        }
        fmt
    }
}

/// Builds a byte-exact `LayoutJob` for `egui::TextEdit::multiline` with Markdown
/// and fenced code block keyword highlighting.
///
/// Invariant: `job.text == source` byte-for-byte so cursor indices, selection,
/// and Korean IME composition offsets never drift.
pub(super) fn highlight_markdown_editor_job(
    source: &str,
    wrap_width: f32,
    pal: &SurfacePalette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    if source.is_empty() {
        return job;
    }

    let frontmatter_end_line = detect_frontmatter_end_line(source);
    let mut fence: Option<(char, usize, String)> = None;

    for (line_idx, raw_line) in source.split_inclusive('\n').enumerate() {
        let (line, newline) = split_trailing_newline(raw_line);

        if let Some(end_idx) = frontmatter_end_line
            && line_idx <= end_idx
        {
            highlight_frontmatter_line(&mut job, line, pal);
            append_plain(&mut job, newline, InlineStyle::base(pal.text));
            continue;
        }

        if let Some((fence_ch, fence_len, ref lang)) = fence {
            if is_closing_fence(line, fence_ch, fence_len) {
                let mut marker = InlineStyle::base(pal.syn_comment);
                marker.monospace = true;
                marker.font_size = EDITOR_MONO_SIZE;
                append_plain(&mut job, line, marker);
                append_plain(&mut job, newline, InlineStyle::base(pal.text));
                fence = None;
            } else {
                append_code_line_tokens(&mut job, line, lang, EDITOR_MONO_SIZE, pal.code, pal);
                let mut nl_style = InlineStyle::base(pal.text);
                nl_style.background = pal.code;
                append_plain(&mut job, newline, nl_style);
            }
            continue;
        }

        if let Some((fence_ch, fence_len, prefix_len, lang_slice)) = parse_opening_fence(line) {
            let mut marker = InlineStyle::base(pal.syn_comment);
            marker.monospace = true;
            marker.font_size = EDITOR_MONO_SIZE;
            append_plain(&mut job, &line[..prefix_len], marker);

            let mut lang_style = InlineStyle::base(pal.syn_type);
            lang_style.monospace = true;
            lang_style.font_size = EDITOR_MONO_SIZE;
            append_plain(&mut job, lang_slice, lang_style);
            append_plain(&mut job, newline, InlineStyle::base(pal.text));

            let lang_token = lang_slice
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            fence = Some((fence_ch, fence_len, lang_token));
            continue;
        }

        highlight_markdown_line(&mut job, line, pal);
        append_plain(&mut job, newline, InlineStyle::base(pal.text));
    }

    debug_assert_eq!(job.text, source);
    job
}

/// Highlights a fenced code block for Read / Split Preview mode.
pub(super) fn highlight_code_block_job(
    code: &str,
    language: &str,
    font_size: f32,
    wrap_width: f32,
    pal: &SurfacePalette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let lang = language.trim().to_ascii_lowercase();
    for raw_line in code.split_inclusive('\n') {
        let (line, newline) = split_trailing_newline(raw_line);
        append_code_line_tokens(&mut job, line, &lang, font_size, Color32::TRANSPARENT, pal);
        let mut nl = InlineStyle::base(pal.text);
        nl.monospace = true;
        nl.font_size = font_size;
        append_plain(&mut job, newline, nl);
    }
    job
}

pub(super) fn callout_accent_color(kind: &str, pal: &SurfacePalette) -> Color32 {
    match kind.to_ascii_uppercase().as_str() {
        "TIP" | "HINT" | "SUCCESS" | "CHECK" | "DONE" => pal.syn_callout_tip,
        "IMPORTANT" | "EXAMPLE" => pal.syn_callout_important,
        "WARNING" | "CAUTION" | "ATTENTION" => pal.warning,
        "DANGER" | "ERROR" | "BUG" | "FAIL" | "FAILURE" => pal.error,
        _ => pal.syn_callout_note,
    }
}

fn split_trailing_newline(raw_line: &str) -> (&str, &str) {
    if let Some(stripped) = raw_line.strip_suffix('\n') {
        let pos = stripped.len();
        (&raw_line[..pos], &raw_line[pos..])
    } else {
        (raw_line, "")
    }
}

fn detect_frontmatter_end_line(source: &str) -> Option<usize> {
    let mut lines = source.split_inclusive('\n').enumerate();
    let (_, first_raw) = lines.next()?;
    let (first, _) = split_trailing_newline(first_raw);
    if first.trim_end_matches('\r') != "---" {
        return None;
    }
    let mut saw_colon = false;
    for (idx, raw) in lines {
        let (line, _) = split_trailing_newline(raw);
        let clean = line.trim_end_matches('\r');
        if clean == "---" || clean == "..." {
            return saw_colon.then_some(idx);
        }
        if clean.contains(':') {
            saw_colon = true;
        }
    }
    None
}

fn highlight_frontmatter_line(job: &mut LayoutJob, line: &str, pal: &SurfacePalette) {
    let trimmed = line.trim_end_matches('\r');
    let cr = &line[trimmed.len()..];
    let mut mono_muted = InlineStyle::base(pal.syn_comment);
    mono_muted.monospace = true;
    mono_muted.font_size = EDITOR_MONO_SIZE;

    if trimmed == "---" || trimmed == "..." {
        append_plain(job, trimmed, mono_muted);
        append_plain(job, cr, mono_muted);
        return;
    }
    if trimmed.trim_start().starts_with('#') {
        append_plain(job, trimmed, mono_muted);
        append_plain(job, cr, mono_muted);
        return;
    }
    if let Some(colon_idx) = trimmed.find(':') {
        let key_part = &trimmed[..colon_idx];
        let key_trimmed = key_part.trim_start();
        if !key_trimmed.is_empty() && !key_trimmed.starts_with('-') {
            let indent_len = key_part.len() - key_trimmed.len();
            append_plain(job, &key_part[..indent_len], mono_muted);

            let mut key_style = InlineStyle::base(pal.syn_type);
            key_style.monospace = true;
            key_style.font_size = EDITOR_MONO_SIZE;
            append_plain(job, key_trimmed, key_style);
            append_plain(job, ":", mono_muted);
            append_code_line_tokens(
                job,
                &trimmed[colon_idx + 1..],
                "yaml",
                EDITOR_MONO_SIZE,
                Color32::TRANSPARENT,
                pal,
            );
            append_plain(job, cr, mono_muted);
            return;
        }
    }
    append_code_line_tokens(
        job,
        trimmed,
        "yaml",
        EDITOR_MONO_SIZE,
        Color32::TRANSPARENT,
        pal,
    );
    append_plain(job, cr, mono_muted);
}

fn parse_opening_fence(line: &str) -> Option<(char, usize, usize, &str)> {
    let clean = line.trim_end_matches('\r');
    let indent = clean.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &clean[indent..];
    let ch = rest.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = rest.bytes().take_while(|&b| b == ch as u8).count();
    if count < 3 {
        return None;
    }
    let info = &line[indent + count..];
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch, count, indent + count, info))
}

fn is_closing_fence(line: &str, fence_ch: char, min_len: usize) -> bool {
    let clean = line.trim_end_matches('\r');
    let indent = clean.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &clean[indent..];
    let count = rest.bytes().take_while(|&b| b == fence_ch as u8).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn is_horizontal_rule_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    for marker in ['-', '*', '_'] {
        let mut count = 0usize;
        let mut ok = true;
        for ch in trimmed.chars() {
            if ch == marker {
                count += 1;
            } else if !ch.is_whitespace() {
                ok = false;
                break;
            }
        }
        if ok && count >= 3 {
            return true;
        }
    }
    false
}

fn highlight_markdown_line(job: &mut LayoutJob, line: &str, pal: &SurfacePalette) {
    let clean = line.trim_end_matches('\r');
    let cr = &line[clean.len()..];

    if clean.is_empty() {
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    if is_horizontal_rule_line(clean) {
        append_plain(job, clean, InlineStyle::base(pal.syn_comment));
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    let leading_ws_len = clean.len() - clean.trim_start_matches([' ', '\t']).len();
    let trimmed = &clean[leading_ws_len..];

    // ATX Heading (# .. ######)
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with([' ', '\t']) {
        append_plain(job, &clean[..leading_ws_len], InlineStyle::base(pal.text));
        let mut marker_style = InlineStyle::base(pal.accent);
        marker_style.font_size = match hashes {
            1 => 18.5,
            2 => 17.5,
            3 => 16.5,
            _ => EDITOR_FONT_SIZE,
        };
        append_plain(job, &trimmed[..hashes + 1], marker_style);
        let mut heading_base = InlineStyle::base(pal.syn_heading);
        heading_base.font_size = marker_style.font_size;
        append_inline_markdown_tokens(job, &trimmed[hashes + 1..], heading_base, pal);
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    // Blockquote / Obsidian Callout (> or > [!NOTE])
    if trimmed.starts_with('>') {
        append_plain(job, &clean[..leading_ws_len], InlineStyle::base(pal.text));
        let mut prefix_end = 0;
        for ch in trimmed.chars() {
            if ch == '>' || ch == ' ' {
                prefix_end += ch.len_utf8();
            } else {
                break;
            }
        }
        append_plain(job, &trimmed[..prefix_end], InlineStyle::base(pal.accent));
        let after_quote = &trimmed[prefix_end..];
        if let Some((callout_token, kind, rest)) = parse_callout_badge_prefix(after_quote) {
            let color = callout_accent_color(kind, pal);
            let mut badge_style = InlineStyle::base(color);
            badge_style.monospace = true;
            badge_style.font_size = EDITOR_MONO_SIZE;
            append_plain(job, callout_token, badge_style);
            append_inline_markdown_tokens(job, rest, InlineStyle::base(color), pal);
        } else {
            let mut quote_style = InlineStyle::base(pal.syn_quote);
            quote_style.italics = true;
            append_inline_markdown_tokens(job, after_quote, quote_style, pal);
        }
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    // Unordered / Ordered / Task List markers
    if let Some((marker_len, task_len, checked)) = parse_list_prefix(trimmed) {
        append_plain(job, &clean[..leading_ws_len], InlineStyle::base(pal.text));
        append_plain(job, &trimmed[..marker_len], InlineStyle::base(pal.accent));
        if task_len > 0 {
            let mut box_style = InlineStyle::base(if checked { pal.accent } else { pal.warning });
            box_style.monospace = true;
            box_style.font_size = EDITOR_MONO_SIZE;
            append_plain(job, &trimmed[marker_len..marker_len + task_len], box_style);
            let mut item_base = InlineStyle::base(if checked { pal.muted } else { pal.text });
            if checked {
                item_base.strikethrough = true;
            }
            append_inline_markdown_tokens(job, &trimmed[marker_len + task_len..], item_base, pal);
        } else {
            append_inline_markdown_tokens(
                job,
                &trimmed[marker_len..],
                InlineStyle::base(pal.text),
                pal,
            );
        }
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    // Markdown table line (| col | col |)
    if trimmed.starts_with('|') {
        append_plain(job, &clean[..leading_ws_len], InlineStyle::base(pal.text));
        highlight_table_editor_line(job, trimmed, pal);
        append_plain(job, cr, InlineStyle::base(pal.text));
        return;
    }

    append_inline_markdown_tokens(job, clean, InlineStyle::base(pal.text), pal);
    append_plain(job, cr, InlineStyle::base(pal.text));
}

fn parse_callout_badge_prefix(text: &str) -> Option<(&str, &str, &str)> {
    if !text.starts_with("[!") {
        return None;
    }
    let close = text.find(']')?;
    let kind = &text[2..close];
    if kind.is_empty()
        || !kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let mut token_end = close + 1;
    if text[token_end..].starts_with(['+', '-']) {
        token_end += 1;
    }
    Some((&text[..token_end], kind, &text[token_end..]))
}

fn parse_list_prefix(trimmed: &str) -> Option<(usize, usize, bool)> {
    let marker_len =
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
            2
        } else {
            let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0
                && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") "))
            {
                digits + 2
            } else {
                return None;
            }
        };
    let rest = &trimmed[marker_len..];
    if rest.starts_with("[ ] ") {
        Some((marker_len, 4, false))
    } else if rest.starts_with("[x] ") || rest.starts_with("[X] ") {
        Some((marker_len, 4, true))
    } else {
        Some((marker_len, 0, false))
    }
}

fn highlight_table_editor_line(job: &mut LayoutJob, trimmed: &str, pal: &SurfacePalette) {
    let is_sep = trimmed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'));
    if is_sep {
        let mut s = InlineStyle::base(pal.syn_comment);
        s.monospace = true;
        s.font_size = EDITOR_MONO_SIZE;
        append_plain(job, trimmed, s);
        return;
    }
    let mut start = 0;
    for (idx, ch) in trimmed.char_indices() {
        if ch == '|' {
            if idx > start {
                append_inline_markdown_tokens(
                    job,
                    &trimmed[start..idx],
                    InlineStyle::base(pal.text),
                    pal,
                );
            }
            append_plain(job, "|", InlineStyle::base(pal.accent));
            start = idx + 1;
        }
    }
    if start < trimmed.len() {
        append_inline_markdown_tokens(job, &trimmed[start..], InlineStyle::base(pal.text), pal);
    }
}

fn append_inline_markdown_tokens(
    job: &mut LayoutJob,
    text: &str,
    base: InlineStyle,
    pal: &SurfacePalette,
) {
    let mut idx = 0;
    let mut plain_start = 0;

    while idx < text.len() {
        let rest = &text[idx..];

        // 1. Backslash escape
        if rest.starts_with('\\')
            && let Some(escaped) = rest[1..].chars().next()
            && escaped.is_ascii_punctuation()
        {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            append_plain(job, "\\", InlineStyle::base(pal.syn_comment));
            let esc_end = idx + 1 + escaped.len_utf8();
            append_plain(job, &text[idx + 1..esc_end], base);
            idx = esc_end;
            plain_start = idx;
            continue;
        }

        // 2. Inline code `...`
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|&b| b == b'`').count();
            let needle = &rest[..ticks];
            if let Some(close_rel) = rest[ticks..].find(needle) {
                flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
                let total = ticks + close_rel + ticks;
                let mut marker = base;
                marker.color = pal.syn_comment;
                marker.background = pal.code;
                marker.monospace = true;
                marker.font_size = EDITOR_MONO_SIZE;
                let mut code_style = marker;
                code_style.color = pal.syn_code;

                append_plain(job, &rest[..ticks], marker);
                append_plain(job, &rest[ticks..ticks + close_rel], code_style);
                append_plain(job, &rest[ticks + close_rel..total], marker);
                idx += total;
                plain_start = idx;
                continue;
            }
        }

        // 3. Embedded attachment ![[...]] or Wikilink [[...]]
        if rest.starts_with("![[") || rest.starts_with("[[") {
            let open_len = if rest.starts_with("![[") { 3 } else { 2 };
            if let Some(close_rel) = rest[open_len..].find("]]")
                && close_rel > 0
            {
                flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
                let total = open_len + close_rel + 2;
                let mut bracket = base;
                bracket.color = pal.syn_comment;
                let mut target_style = base;
                target_style.color = if open_len == 3 {
                    pal.warning
                } else {
                    pal.syn_link
                };
                target_style.underline = true;

                append_plain(job, &rest[..open_len], bracket);
                append_plain(job, &rest[open_len..open_len + close_rel], target_style);
                append_plain(job, "]]", bracket);
                idx += total;
                plain_start = idx;
                continue;
            }
        }

        // 4. Standard Markdown link/image [label](url) or ![alt](url)
        if (rest.starts_with("![") && !rest.starts_with("![["))
            || (rest.starts_with('[') && !rest.starts_with("[["))
        {
            let open_len = if rest.starts_with("![") { 2 } else { 1 };
            if let Some((label_end, url_end)) = find_markdown_link_bounds(&rest[open_len..]) {
                flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
                let mut punct = base;
                punct.color = pal.syn_comment;
                let mut label_style = base;
                label_style.color = pal.syn_link;
                label_style.underline = true;
                let mut url_style = base;
                url_style.color = pal.syn_type;
                url_style.monospace = true;
                url_style.font_size = EDITOR_MONO_SIZE;

                let after_open = &rest[open_len..];
                append_plain(job, &rest[..open_len], punct);
                append_plain(job, &after_open[..label_end], label_style);
                append_plain(job, "](", punct);
                append_plain(job, &after_open[label_end + 2..url_end], url_style);
                append_plain(job, ")", punct);

                idx += open_len + url_end + 1;
                plain_start = idx;
                continue;
            }
        }

        // 5. Highlight ==...==
        if let Some(close_rel) = find_delimited_span(rest, "==") {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut marker = base;
            marker.color = pal.warning;
            marker.background = pal.syn_highlight_bg;
            let mut hl = base;
            hl.color = pal.syn_highlight_text;
            hl.background = pal.syn_highlight_bg;

            append_plain(job, "==", marker);
            append_plain(job, &rest[2..2 + close_rel], hl);
            append_plain(job, "==", marker);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 6. Strikethrough ~~...~~
        if let Some(close_rel) = find_delimited_span(rest, "~~") {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut strike = base;
            strike.color = pal.muted;
            strike.strikethrough = true;
            let mut marker = strike;
            marker.color = pal.syn_comment;

            append_plain(job, "~~", marker);
            append_plain(job, &rest[2..2 + close_rel], strike);
            append_plain(job, "~~", marker);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 7. Bold+Italic ***...***
        if let Some(close_rel) = find_delimited_span(rest, "***") {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut marker = base;
            marker.color = pal.syn_comment;
            let mut bi = base;
            bi.color = pal.syn_bold;
            bi.italics = true;

            append_plain(job, "***", marker);
            append_plain(job, &rest[3..3 + close_rel], bi);
            append_plain(job, "***", marker);
            idx += 6 + close_rel;
            plain_start = idx;
            continue;
        }

        // 8. Bold **...** or __...__
        if let Some((delim, close_rel)) = find_delimited_span(rest, "**")
            .map(|c| ("**", c))
            .or_else(|| find_delimited_span(rest, "__").map(|c| ("__", c)))
        {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut marker = base;
            marker.color = pal.syn_comment;
            let mut bold = base;
            bold.color = pal.syn_bold;

            append_plain(job, delim, marker);
            append_plain(job, &rest[2..2 + close_rel], bold);
            append_plain(job, delim, marker);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 9. Italic *...* (require non-whitespace right after opening *)
        if rest.starts_with('*')
            && !rest.starts_with("**")
            && let Some(first_after) = rest[1..].chars().next()
            && !first_after.is_whitespace()
            && let Some(close_rel) = find_single_star_close(&rest[1..])
        {
            flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut marker = base;
            marker.color = pal.syn_comment;
            let mut italic = base;
            italic.color = pal.syn_italic;
            italic.italics = true;

            append_plain(job, "*", marker);
            append_plain(job, &rest[1..1 + close_rel], italic);
            append_plain(job, "*", marker);
            idx += 2 + close_rel;
            plain_start = idx;
            continue;
        }

        // 10. Inline #tag (must follow start of text or whitespace)
        if rest.starts_with('#') && is_tag_boundary_before(text, idx) {
            let tag_len = scan_hashtag_len(rest);
            if tag_len > 1 {
                flush_plain_with_keywords(job, &text[plain_start..idx], base, pal);
                let mut tag_style = base;
                tag_style.color = pal.syn_tag;
                tag_style.background = pal.syn_tag_bg;
                append_plain(job, &rest[..tag_len], tag_style);
                idx += tag_len;
                plain_start = idx;
                continue;
            }
        }

        let ch = rest.chars().next().expect("idx < text.len()");
        idx += ch.len_utf8();
    }

    flush_plain_with_keywords(job, &text[plain_start..], base, pal);
}

fn find_markdown_link_bounds(after_open: &str) -> Option<(usize, usize)> {
    let mid = after_open.find("](")?;
    if after_open[..mid].contains(['[', ']']) {
        return None;
    }
    let url_start = mid + 2;
    let close_rel = after_open[url_start..].find(')')?;
    Some((mid, url_start + close_rel))
}

fn find_delimited_span(rest: &str, delim: &str) -> Option<usize> {
    if !rest.starts_with(delim) {
        return None;
    }
    let inner = &rest[delim.len()..];
    let first = inner.chars().next()?;
    if first.is_whitespace() {
        return None;
    }
    let close = inner.find(delim)?;
    if close == 0 || inner[..close].ends_with(char::is_whitespace) {
        return None;
    }
    Some(close)
}

fn find_single_star_close(inner: &str) -> Option<usize> {
    for (idx, ch) in inner.char_indices() {
        if ch == '*' {
            if inner[idx..].starts_with("**") {
                return None;
            }
            if idx > 0 && !inner[..idx].ends_with(char::is_whitespace) {
                return Some(idx);
            }
        }
    }
    None
}

pub(crate) fn is_tag_boundary_before(text: &str, byte_idx: usize) -> bool {
    if byte_idx == 0 {
        return true;
    }
    text[..byte_idx]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_whitespace() || matches!(ch, '(' | '[' | ','))
}

pub(crate) fn scan_hashtag_len(rest: &str) -> usize {
    if !rest.starts_with('#') {
        return 0;
    }
    let mut len = 1;
    let mut has_letter = false;
    for ch in rest[1..].chars() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/') {
            if ch.is_alphabetic() {
                has_letter = true;
            }
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    if has_letter && len > 1 { len } else { 0 }
}

fn flush_plain_with_keywords(
    job: &mut LayoutJob,
    slice: &str,
    base: InlineStyle,
    pal: &SurfacePalette,
) {
    if slice.is_empty() {
        return;
    }
    // Highlight uppercase status keywords (TODO, FIXME, BUG, NOTE, WARNING, IMPORTANT, DONE)
    // and bare http(s):// URLs inside plain Markdown prose while keeping exact bytes.
    let mut idx = 0;
    let mut start = 0;
    while idx < slice.len() {
        let rest = &slice[idx..];
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && is_word_boundary_before(slice, idx)
        {
            let url_len = rest
                .char_indices()
                .take_while(|(_, ch)| !ch.is_whitespace() && !matches!(ch, ')' | ']' | '>' | '"'))
                .last()
                .map_or(0, |(i, ch)| i + ch.len_utf8());
            if url_len > 8 {
                append_plain(job, &slice[start..idx], base);
                let mut url_style = base;
                url_style.color = pal.syn_link;
                url_style.underline = true;
                append_plain(job, &rest[..url_len], url_style);
                idx += url_len;
                start = idx;
                continue;
            }
        }

        let first = rest.chars().next().expect("idx < slice.len()");
        if first.is_ascii_uppercase() && is_word_boundary_before(slice, idx) {
            let word_len = rest.bytes().take_while(|b| b.is_ascii_uppercase()).count();
            if is_word_boundary_after(rest, word_len)
                && let Some(kw_color) = prose_status_keyword_color(&rest[..word_len], pal)
            {
                append_plain(job, &slice[start..idx], base);
                let mut kw_style = base;
                kw_style.color = kw_color;
                append_plain(job, &rest[..word_len], kw_style);
                idx += word_len;
                start = idx;
                continue;
            }
        }
        idx += first.len_utf8();
    }
    append_plain(job, &slice[start..], base);
}

fn is_word_boundary_before(text: &str, idx: usize) -> bool {
    idx == 0
        || text[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_')
}

fn is_word_boundary_after(rest: &str, len: usize) -> bool {
    len >= rest.len()
        || rest[len..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_')
}

fn prose_status_keyword_color(word: &str, pal: &SurfacePalette) -> Option<Color32> {
    match word {
        "TODO" | "WARNING" | "WIP" => Some(pal.warning),
        "FIXME" | "BUG" | "CRITICAL" | "ERROR" => Some(pal.error),
        "NOTE" | "INFO" => Some(pal.syn_callout_note),
        "IMPORTANT" => Some(pal.syn_callout_important),
        "DONE" | "TIP" => Some(pal.accent),
        _ => None,
    }
}

fn append_code_line_tokens(
    job: &mut LayoutJob,
    line: &str,
    lang: &str,
    font_size: f32,
    bg: Color32,
    pal: &SurfacePalette,
) {
    let mk_style = |color: Color32, italics: bool| InlineStyle {
        font_size,
        color,
        background: bg,
        italics,
        underline: false,
        strikethrough: false,
        monospace: true,
    };

    if line.is_empty() {
        return;
    }

    let hash_comments = matches!(
        lang,
        "py" | "python"
            | "sh"
            | "bash"
            | "zsh"
            | "shell"
            | "yaml"
            | "yml"
            | "toml"
            | "dockerfile"
            | "rb"
            | "ruby"
            | "r"
    );
    let sql_comments = matches!(lang, "sql" | "sqlite" | "postgres" | "postgresql" | "lua");

    let mut idx = 0;
    while idx < line.len() {
        let rest = &line[idx..];

        // Line comments
        if rest.starts_with("//")
            || (hash_comments && rest.starts_with('#'))
            || (sql_comments && rest.starts_with("--"))
        {
            append_plain(job, rest, mk_style(pal.syn_comment, true));
            break;
        }

        // Inline block comment /* ... */
        if rest.starts_with("/*") {
            let len = rest.find("*/").map_or(rest.len(), |close| close + 2);
            append_plain(job, &rest[..len], mk_style(pal.syn_comment, true));
            idx += len;
            continue;
        }

        // Rust attribute #[...] / #![...] or decorator @ident
        if (!hash_comments && (rest.starts_with("#[") || rest.starts_with("#![")))
            || (rest.starts_with('@')
                && rest[1..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_'))
        {
            let len = if rest.starts_with('#') {
                rest.find(']').map_or(rest.len(), |c| c + 1)
            } else {
                1 + rest[1..]
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count()
            };
            append_plain(job, &rest[..len], mk_style(pal.syn_number, false));
            idx += len;
            continue;
        }

        // String literal "...", '...', `...`
        let first = rest.chars().next().expect("idx < line.len()");
        if matches!(first, '"' | '\'' | '`') {
            // Avoid treating Rust lifetime 'a as an unclosed string literal.
            if first == '\'' && is_rust_lifetime(rest, lang) {
                let lt_len = 1 + rest[1..]
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                append_plain(job, &rest[..lt_len], mk_style(pal.syn_number, false));
                idx += lt_len;
                continue;
            }
            let str_len = scan_quoted_literal(rest, first);
            // In JSON/YAML, "key": gets type/key color.
            let after_str = rest[str_len..].trim_start();
            let is_json_key = first == '"' && after_str.starts_with(':');
            let color = if is_json_key {
                pal.syn_type
            } else {
                pal.syn_string
            };
            append_plain(job, &rest[..str_len], mk_style(color, false));
            idx += str_len;
            continue;
        }

        // Number literal
        if first.is_ascii_digit() {
            let num_len = rest
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_'))
                .count();
            append_plain(job, &rest[..num_len], mk_style(pal.syn_number, false));
            idx += num_len;
            continue;
        }

        // Identifier / Keyword / Type / Macro
        if first.is_alphabetic() || first == '_' {
            let ident_len = rest
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '-')
                .last()
                .map_or(first.len_utf8(), |(i, c)| i + c.len_utf8());
            let ident = &rest[..ident_len];
            let after = &rest[ident_len..];

            if after.starts_with('!') && !after.starts_with("!=") {
                append_plain(job, &rest[..ident_len + 1], mk_style(pal.syn_number, false));
                idx += ident_len + 1;
                continue;
            }

            if matches!(lang, "yaml" | "yml" | "toml" | "json")
                && after.trim_start().starts_with(':')
                && !after.trim_start().starts_with("::")
            {
                append_plain(job, ident, mk_style(pal.syn_type, false));
                idx += ident_len;
                continue;
            }

            let color = classify_code_identifier(ident, lang, pal);
            append_plain(job, ident, mk_style(color, false));
            idx += ident_len;
            continue;
        }

        // Operators & punctuation
        let punct_color = if first.is_ascii_punctuation() {
            pal.muted
        } else {
            pal.text
        };
        append_plain(job, &rest[..first.len_utf8()], mk_style(punct_color, false));
        idx += first.len_utf8();
    }
}

fn is_rust_lifetime(rest: &str, lang: &str) -> bool {
    if !matches!(lang, "rs" | "rust" | "") {
        return false;
    }
    let after = &rest[1..];
    let ident_len = after
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    ident_len > 0 && !after[ident_len..].starts_with('\'')
}

fn scan_quoted_literal(rest: &str, quote: char) -> usize {
    let mut escaped = false;
    for (idx, ch) in rest.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return idx + ch.len_utf8();
        }
    }
    rest.len()
}

fn classify_code_identifier(ident: &str, lang: &str, pal: &SurfacePalette) -> Color32 {
    if matches!(
        ident,
        "true" | "false" | "True" | "False" | "null" | "None" | "nil" | "undefined" | "NaN"
    ) {
        return pal.syn_number;
    }

    if is_code_keyword(ident, lang) {
        return pal.syn_keyword;
    }

    if is_builtin_type(ident) || ident.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return pal.syn_type;
    }

    pal.text
}

pub(crate) fn is_code_keyword(ident: &str, lang: &str) -> bool {
    if matches!(lang, "sql" | "sqlite" | "postgres" | "postgresql")
        && matches!(
            ident.to_ascii_uppercase().as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "INNER"
                | "OUTER"
                | "ON"
                | "AS"
                | "AND"
                | "OR"
                | "NOT"
                | "IN"
                | "IS"
                | "NULL"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "ALTER"
                | "DROP"
                | "TABLE"
                | "INDEX"
                | "PRIMARY"
                | "KEY"
                | "FOREIGN"
                | "REFERENCES"
                | "ORDER"
                | "GROUP"
                | "BY"
                | "HAVING"
                | "LIMIT"
                | "OFFSET"
                | "RETURNING"
                | "BEGIN"
                | "COMMIT"
                | "ROLLBACK"
                | "DISTINCT"
                | "WITH"
                | "CASE"
                | "WHEN"
                | "THEN"
                | "ELSE"
                | "END"
        )
    {
        return true;
    }

    matches!(
        ident,
        "fn" | "let"
            | "mut"
            | "pub"
            | "crate"
            | "super"
            | "self"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "type"
            | "where"
            | "use"
            | "mod"
            | "const"
            | "static"
            | "async"
            | "await"
            | "match"
            | "if"
            | "else"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "break"
            | "continue"
            | "return"
            | "move"
            | "ref"
            | "unsafe"
            | "extern"
            | "dyn"
            | "as"
            | "def"
            | "class"
            | "import"
            | "from"
            | "elif"
            | "try"
            | "except"
            | "finally"
            | "with"
            | "yield"
            | "lambda"
            | "pass"
            | "raise"
            | "assert"
            | "function"
            | "var"
            | "val"
            | "fun"
            | "when"
            | "object"
            | "companion"
            | "data"
            | "sealed"
            | "override"
            | "private"
            | "protected"
            | "internal"
            | "export"
            | "default"
            | "interface"
            | "extends"
            | "implements"
            | "new"
            | "typeof"
            | "instanceof"
            | "throw"
            | "catch"
            | "switch"
            | "case"
            | "package"
            | "go"
            | "defer"
            | "chan"
            | "func"
            | "echo"
            | "local"
            | "then"
            | "fi"
            | "do"
            | "done"
            | "esac"
    )
}

fn is_builtin_type(ident: &str) -> bool {
    matches!(
        ident,
        "bool"
            | "char"
            | "str"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "f32"
            | "f64"
            | "string"
            | "number"
            | "boolean"
            | "any"
            | "void"
            | "never"
            | "unknown"
            | "int"
            | "float"
            | "double"
            | "long"
            | "dict"
            | "list"
            | "tuple"
            | "set"
    )
}

fn append_plain(job: &mut LayoutJob, text: &str, style: InlineStyle) {
    if !text.is_empty() {
        job.append(text, 0.0, style.to_format());
    }
}

#[cfg(test)]
mod tests {
    use super::{callout_accent_color, highlight_markdown_editor_job, prose_status_keyword_color};
    use crate::{ThemeMode, app::theme};

    #[test]
    fn warning_and_error_tokens_and_callouts_use_exact_colors_in_both_themes() {
        let source = "> [!WARNING] 주의\n> [!ERROR] 경고\n상태 WARNING 과 ERROR 확인\n";
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let pal = theme::palette(mode);
            assert_eq!(
                callout_accent_color("WARNING", pal),
                pal.warning,
                "{mode:?}"
            );
            assert_eq!(
                callout_accent_color("warning", pal),
                pal.warning,
                "{mode:?}"
            );
            assert_eq!(callout_accent_color("ERROR", pal), pal.error, "{mode:?}");
            assert_eq!(callout_accent_color("error", pal), pal.error, "{mode:?}");
            assert_eq!(
                callout_accent_color("pal.warning", pal),
                pal.syn_callout_note,
                "{mode:?}"
            );

            assert_eq!(
                prose_status_keyword_color("WARNING", pal),
                Some(pal.warning),
                "{mode:?}"
            );
            assert_eq!(
                prose_status_keyword_color("ERROR", pal),
                Some(pal.error),
                "{mode:?}"
            );
            assert_eq!(
                prose_status_keyword_color("pal.warning", pal),
                None,
                "{mode:?}"
            );
            assert_eq!(
                prose_status_keyword_color("pal.error", pal),
                None,
                "{mode:?}"
            );

            let job = highlight_markdown_editor_job(source, 600.0, pal);
            assert_eq!(job.text, source);

            let find_color = |needle: &str| {
                job.sections
                    .iter()
                    .find(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0] == needle)
                    .map(|s| s.format.color)
            };
            assert_eq!(find_color("[!WARNING]"), Some(pal.warning), "{mode:?}");
            assert_eq!(find_color("[!ERROR]"), Some(pal.error), "{mode:?}");
            assert_eq!(find_color("WARNING"), Some(pal.warning), "{mode:?}");
            assert_eq!(find_color("ERROR"), Some(pal.error), "{mode:?}");
        }
    }
}
