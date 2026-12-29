use std::collections::HashSet;

use eframe::egui::{
    self, Button, Color32, CornerRadius, FontFamily, FontId, Hyperlink, Label, Layout, Margin,
    RichText, ScrollArea, Stroke,
    text::{LayoutJob, TextFormat},
};

use crate::api::{Heading, LinkKind, LinkStatus, LinkTargetKind, ResolvedLink};

use super::{
    syntax_highlight::{
        callout_accent_color, highlight_code_block_job, is_tag_boundary_before, scan_hashtag_len,
    },
    theme::{SurfacePalette, banner_frame, surfaces},
};

#[derive(Default)]
pub(super) struct MarkdownInteractions {
    pub(super) scrolled: bool,
    pub(super) clicked_link: Option<ResolvedLink>,
    pub(super) clicked_tag: Option<String>,
    pub(super) toggled_task_line: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct MarkdownRenderContext<'a> {
    pub(super) source_path: &'a str,
    pub(super) body_line_offset: usize,
    pub(super) links: &'a [ResolvedLink],
    pub(super) active_anchor: Option<&'a str>,
    pub(super) scroll_to_anchor: bool,
    pub(super) can_toggle_tasks: bool,
    pub(super) busy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnAlign {
    Left,
    Center,
    Right,
}

pub(super) fn render_markdown_body(
    ui: &mut egui::Ui,
    body: &str,
    ctx: MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let lines: Vec<&str> = body.lines().collect();
    let mut idx = 0usize;
    let mut code_block_seq = 0usize;

    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim_start();

        // 1. Fenced code block (```lang or ~~~lang)
        if let Some((fence_ch, fence_len, lang)) = parse_fence_open(line) {
            idx += 1;
            let start = idx;
            while idx < lines.len() && !is_fence_close(lines[idx], fence_ch, fence_len) {
                idx += 1;
            }
            let code_content = lines[start..idx].join("\n");
            if idx < lines.len() {
                idx += 1;
            }
            render_code_block_card(ui, &code_content, lang, code_block_seq);
            code_block_seq += 1;
            ui.add_space(6.0);
            continue;
        }

        // 2. Blank line
        if trimmed.is_empty() {
            ui.add_space(6.0);
            idx += 1;
            continue;
        }

        // 3. Horizontal rule (---, ***, ___)
        if is_horizontal_rule(trimmed) {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
            idx += 1;
            continue;
        }

        // 4. ATX Heading (# .. ######)
        if let Some((level, heading_text)) = parse_heading_line(trimmed) {
            render_heading_block(ui, level, heading_text, &ctx, out);
            idx += 1;
            continue;
        }

        // 5. Blockquote / Obsidian Callout (> or > [!NOTE])
        if trimmed.starts_with('>') {
            let start = idx;
            while idx < lines.len() && lines[idx].trim_start().starts_with('>') {
                idx += 1;
            }
            render_quote_or_callout(ui, &lines[start..idx], &ctx, out);
            ui.add_space(6.0);
            continue;
        }

        // 6. GFM Table (header row + separator row + body rows)
        if idx + 1 < lines.len()
            && looks_like_table_row(trimmed)
            && let Some(alignments) = parse_table_separator(lines[idx + 1].trim())
        {
            let header = split_table_cells(trimmed);
            idx += 2;
            let mut rows = Vec::new();
            while idx < lines.len() && looks_like_table_row(lines[idx].trim()) {
                rows.push(split_table_cells(lines[idx].trim()));
                idx += 1;
            }
            render_table_card(ui, idx, &header, &alignments, &rows, &ctx, out);
            ui.add_space(6.0);
            continue;
        }

        // 7. Task list / Bullet list / Ordered list item
        if let Some(item) = parse_list_item(line) {
            let abs_line = ctx.body_line_offset + idx;
            render_list_item(ui, abs_line, item, &ctx, out);
            idx += 1;
            continue;
        }

        // 8. Standard paragraph line with inline Markdown formatting, links, and tags
        render_inline_rich_flow(ui, line, 16.0, pal.text, false, &ctx, out);
        idx += 1;
    }
}

fn render_heading_block(
    ui: &mut egui::Ui,
    level: u8,
    heading_text: &str,
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let size = match level {
        1 => 24.0,
        2 => 20.5,
        3 => 18.0,
        4 => 16.5,
        _ => 15.5,
    };
    let plain_heading = strip_inline_markdown_markers(heading_text);
    let matched = ctx.active_anchor.is_some_and(|anchor| {
        anchor_matches(&plain_heading, anchor) || anchor_matches(heading_text, anchor)
    });

    ui.add_space(match level {
        1 => 10.0,
        2 => 8.0,
        _ => 6.0,
    });

    let color = if matched { pal.accent } else { pal.text };
    let response = if matched {
        banner_frame(pal.selection, pal.accent)
            .show(ui, |ui| {
                render_inline_rich_flow(ui, heading_text, size, pal.accent, true, ctx, out);
            })
            .response
    } else {
        ui.vertical(|ui| {
            render_inline_rich_flow(ui, heading_text, size, color, true, ctx, out);
            if level <= 2 {
                ui.add_space(2.0);
                ui.separator();
            }
        })
        .response
    };

    if matched && ctx.scroll_to_anchor && !out.scrolled {
        response.scroll_to_me(Some(egui::Align::TOP));
        out.scrolled = true;
    }
    ui.add_space(3.0);
}

fn render_code_block_card(ui: &mut egui::Ui, code: &str, language: &str, seq: usize) {
    let pal = surfaces(ui.ctx());
    let lang_badge = if language.is_empty() {
        "code"
    } else {
        language
    };
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(pal.code)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(7))
        .show(ui, |ui| {
            egui::Frame::new()
                .fill(pal.toolbar)
                .corner_radius(CornerRadius {
                    nw: 7,
                    ne: 7,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(lang_badge)
                                .monospace()
                                .size(12.0)
                                .strong()
                                .color(pal.syn_type),
                        );
                        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    Button::new(RichText::new("복사").size(12.0).color(pal.muted))
                                        .min_size(egui::vec2(44.0, 22.0)),
                                )
                                .on_hover_text("코드 블록 복사")
                                .clicked()
                            {
                                ui.ctx().copy_text(code.to_owned());
                            }
                        });
                    });
                });

            egui::Frame::new()
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ScrollArea::horizontal()
                        .id_salt(("md-code-scroll", seq))
                        .show(ui, |ui| {
                            let job =
                                highlight_code_block_job(code, language, 14.0, f32::INFINITY, pal);
                            ui.add(Label::new(job).selectable(true));
                        });
                });
        });
}

fn render_quote_or_callout(
    ui: &mut egui::Ui,
    raw_lines: &[&str],
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let stripped: Vec<&str> = raw_lines
        .iter()
        .map(|l| strip_blockquote_prefix(l.trim_start()))
        .collect();

    if let Some((kind, title)) = stripped
        .first()
        .and_then(|first| parse_callout_header(first))
    {
        let accent = callout_accent_color(kind, pal);
        let fill =
            Color32::from_rgba_unmultiplied(accent.r() / 7, accent.g() / 6, accent.b() / 6, 255)
                .gamma_multiply(1.0);
        let card_bg = blend_colors(pal.banner, fill, 0.25);
        let badge = callout_korean_label(kind);
        let header_text = if title.is_empty() {
            badge.to_owned()
        } else {
            format!("{badge} · {title}")
        };

        egui::Frame::new()
            .fill(card_bg)
            .stroke(Stroke::new(1.0, accent))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.label(RichText::new(header_text).size(14.5).strong().color(accent));
                if stripped.len() > 1 {
                    ui.add_space(4.0);
                    for body_line in &stripped[1..] {
                        if body_line.trim().is_empty() {
                            ui.add_space(4.0);
                        } else {
                            render_inline_rich_flow(ui, body_line, 15.0, pal.text, false, ctx, out);
                        }
                    }
                }
            });
        return;
    }

    // Standard blockquote with left accent bar
    egui::Frame::new()
        .fill(pal.toolbar)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            let start_rect = ui.min_rect();
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    for line in &stripped {
                        if line.trim().is_empty() {
                            ui.add_space(4.0);
                        } else {
                            render_inline_rich_flow(ui, line, 15.5, pal.syn_quote, false, ctx, out);
                        }
                    }
                });
            });
            let end_rect = ui.min_rect();
            ui.painter().line_segment(
                [
                    egui::pos2(start_rect.left() + 2.0, end_rect.top()),
                    egui::pos2(start_rect.left() + 2.0, end_rect.bottom()),
                ],
                Stroke::new(3.0, pal.accent),
            );
        });
}

enum ListMarker<'a> {
    Bullet,
    Ordered(&'a str),
    Task(bool),
}

struct ParsedListItem<'a> {
    indent_level: usize,
    marker: ListMarker<'a>,
    content: &'a str,
}

fn parse_list_item(line: &str) -> Option<ParsedListItem<'_>> {
    let mut spaces = 0usize;
    let mut byte_offset = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => {
                spaces += 1;
                byte_offset += 1;
            }
            '\t' => {
                spaces += 2;
                byte_offset += 1;
            }
            _ => break,
        }
    }
    let indent_level = (spaces / 2).min(6);
    let trimmed = &line[byte_offset..];

    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        if let Some(task_body) = rest.strip_prefix("[ ] ") {
            return Some(ParsedListItem {
                indent_level,
                marker: ListMarker::Task(false),
                content: task_body,
            });
        }
        if let Some(task_body) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            return Some(ParsedListItem {
                indent_level,
                marker: ListMarker::Task(true),
                content: task_body,
            });
        }
        return Some(ParsedListItem {
            indent_level,
            marker: ListMarker::Bullet,
            content: rest,
        });
    }

    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") ")) {
        return Some(ParsedListItem {
            indent_level,
            marker: ListMarker::Ordered(&trimmed[..digits + 1]),
            content: &trimmed[digits + 2..],
        });
    }

    None
}

fn render_list_item(
    ui: &mut egui::Ui,
    abs_line: usize,
    item: ParsedListItem<'_>,
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    ui.horizontal_top(|ui| {
        if item.indent_level > 0 {
            ui.add_space(item.indent_level as f32 * 18.0);
        }
        match item.marker {
            ListMarker::Bullet => {
                let bullet = match item.indent_level {
                    0 => "•",
                    1 => "◦",
                    _ => "▪",
                };
                ui.label(RichText::new(bullet).size(16.0).strong().color(pal.accent));
                ui.vertical(|ui| {
                    render_inline_rich_flow(ui, item.content, 16.0, pal.text, false, ctx, out);
                });
            }
            ListMarker::Ordered(num) => {
                ui.label(
                    RichText::new(num)
                        .size(15.0)
                        .monospace()
                        .strong()
                        .color(pal.accent),
                );
                ui.vertical(|ui| {
                    render_inline_rich_flow(ui, item.content, 16.0, pal.text, false, ctx, out);
                });
            }
            ListMarker::Task(mut checked) => {
                let before = checked;
                let resp = ui
                    .scope(|ui| {
                        ui.spacing_mut().interact_size = egui::vec2(18.0, 21.0);
                        ui.add_enabled(
                            ctx.can_toggle_tasks && !ctx.busy,
                            egui::Checkbox::without_text(&mut checked),
                        )
                    })
                    .inner;
                if ctx.can_toggle_tasks
                    && resp
                        .on_hover_text("클릭하여 할 일 완료 상태 전환")
                        .changed()
                    && checked != before
                {
                    out.toggled_task_line = Some(abs_line);
                }
                let text_color = if before { pal.muted } else { pal.text };
                ui.vertical(|ui| {
                    if before {
                        let wrapped = format!("~~{}~~", item.content);
                        render_inline_rich_flow(ui, &wrapped, 16.0, text_color, false, ctx, out);
                    } else {
                        render_inline_rich_flow(
                            ui,
                            item.content,
                            16.0,
                            text_color,
                            false,
                            ctx,
                            out,
                        );
                    }
                });
            }
        }
    });
}

fn render_table_card(
    ui: &mut egui::Ui,
    table_id: usize,
    header: &[String],
    alignments: &[ColumnAlign],
    rows: &[Vec<String>],
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let cols = header
        .len()
        .max(alignments.len())
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return;
    }

    ui.add_space(4.0);
    egui::Frame::new()
        .fill(pal.list)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ScrollArea::horizontal()
                .id_salt(("md-table", table_id))
                .show(ui, |ui| {
                    egui::Grid::new(("md-table-grid", table_id))
                        .striped(true)
                        .spacing(egui::vec2(0.0, 0.0))
                        .min_col_width(84.0)
                        .show(ui, |ui| {
                            for col in 0..cols {
                                let cell = header.get(col).map_or("", String::as_str);
                                let align =
                                    alignments.get(col).copied().unwrap_or(ColumnAlign::Left);
                                egui::Frame::new()
                                    .fill(pal.toolbar)
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        render_aligned_cell(ui, cell, align, true, ctx, out);
                                    });
                            }
                            ui.end_row();

                            for (row_idx, row) in rows.iter().enumerate() {
                                let row_bg = if row_idx % 2 == 0 {
                                    pal.canvas
                                } else {
                                    pal.editor
                                };
                                for col in 0..cols {
                                    let cell = row.get(col).map_or("", String::as_str);
                                    let align =
                                        alignments.get(col).copied().unwrap_or(ColumnAlign::Left);
                                    egui::Frame::new()
                                        .fill(row_bg)
                                        .inner_margin(Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            render_aligned_cell(ui, cell, align, false, ctx, out);
                                        });
                                }
                                ui.end_row();
                            }
                        });
                });
        });
}

fn render_aligned_cell(
    ui: &mut egui::Ui,
    cell: &str,
    align: ColumnAlign,
    is_header: bool,
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let color = if is_header { pal.accent } else { pal.text };
    let h_align = match align {
        ColumnAlign::Left => egui::Align::Min,
        ColumnAlign::Center => egui::Align::Center,
        ColumnAlign::Right => egui::Align::Max,
    };
    ui.with_layout(Layout::top_down(h_align), |ui| {
        ui.set_max_width(300.0);
        render_inline_rich_flow_with_wrap(ui, cell, 14.5, color, is_header, 300.0, ctx, out);
    });
}

enum InlineAtom<'a> {
    RichRun(&'a str),
    VaultLink(ResolvedLink),
    ExternalLink { label: &'a str, url: &'a str },
    Tag(&'a str),
}

fn render_inline_rich_flow(
    ui: &mut egui::Ui,
    text: &str,
    font_size: f32,
    base_color: Color32,
    force_bold: bool,
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let wrap_w = ui.available_width().max(120.0);
    render_inline_rich_flow_with_wrap(
        ui, text, font_size, base_color, force_bold, wrap_w, ctx, out,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_inline_rich_flow_with_wrap(
    ui: &mut egui::Ui,
    text: &str,
    font_size: f32,
    base_color: Color32,
    force_bold: bool,
    wrap_width: f32,
    ctx: &MarkdownRenderContext<'_>,
    out: &mut MarkdownInteractions,
) {
    let pal = surfaces(ui.ctx());
    let atoms = split_interactive_atoms(text, ctx.source_path, ctx.links);

    if atoms.len() == 1
        && let InlineAtom::RichRun(only) = &atoms[0]
    {
        let job = build_inline_styled_job(only, font_size, base_color, force_bold, wrap_width, pal);
        ui.add(Label::new(job).wrap().selectable(true));
        return;
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
        for atom in atoms {
            match atom {
                InlineAtom::RichRun(segment) => {
                    if !segment.is_empty() {
                        let job = build_inline_styled_job(
                            segment, font_size, base_color, force_bold, wrap_width, pal,
                        );
                        ui.add(Label::new(job).wrap().selectable(true));
                    }
                }
                InlineAtom::VaultLink(link) => {
                    if render_link_chip(ui, &link, ctx.busy) {
                        out.clicked_link = Some(link);
                    }
                }
                InlineAtom::ExternalLink { label, url } => {
                    ui.add(
                        Hyperlink::from_label_and_url(
                            RichText::new(format!("↗ {label}"))
                                .size((font_size - 1.0).max(13.0))
                                .color(pal.syn_link)
                                .underline(),
                            url,
                        )
                        .open_in_new_tab(true),
                    )
                    .on_hover_text(url);
                }
                InlineAtom::Tag(tag_raw) => {
                    let clean = tag_raw.trim_start_matches('#');
                    if ui
                        .add_enabled(
                            !ctx.busy,
                            Button::new(
                                RichText::new(tag_raw)
                                    .size((font_size - 2.5).max(12.0))
                                    .color(pal.syn_tag),
                            )
                            .fill(pal.syn_tag_bg)
                            .corner_radius(CornerRadius::same(10))
                            .min_size(egui::vec2(0.0, 21.0)),
                        )
                        .on_hover_text(format!("'#{clean}' 태그 검색"))
                        .clicked()
                    {
                        out.clicked_tag = Some(clean.to_owned());
                    }
                }
            }
        }
    });
}

fn split_interactive_atoms<'a>(
    line: &'a str,
    source_path: &str,
    links: &[ResolvedLink],
) -> Vec<InlineAtom<'a>> {
    let mut atoms = Vec::new();
    let mut cursor = 0usize;
    let mut run_start = 0usize;

    while cursor < line.len() {
        let rest = &line[cursor..];

        // Skip inline code spans so links/tags inside backticks stay literal code!
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|&b| b == b'`').count();
            let needle = &rest[..ticks];
            if let Some(close_rel) = rest[ticks..].find(needle) {
                cursor += ticks + close_rel + ticks;
                continue;
            }
        }

        // 1. Metadata-resolved link exact match at current cursor
        if let Some(resolved) = links
            .iter()
            .filter(|l| !l.raw.is_empty() && rest.starts_with(&l.raw))
            .max_by_key(|l| l.raw.len())
        {
            if cursor > run_start {
                atoms.push(InlineAtom::RichRun(&line[run_start..cursor]));
            }
            let len = resolved.raw.len();
            atoms.push(InlineAtom::VaultLink(resolved.clone()));
            cursor += len;
            run_start = cursor;
            continue;
        }

        // 2. Live unsaved wikilink [[...]] or embed ![[...]]
        if rest.starts_with("![[") || rest.starts_with("[[") {
            let embedded = rest.starts_with("![[");
            let open_len = if embedded { 3 } else { 2 };
            if let Some(close_rel) = rest[open_len..].find("]]")
                && close_rel > 0
            {
                if cursor > run_start {
                    atoms.push(InlineAtom::RichRun(&line[run_start..cursor]));
                }
                let total = open_len + close_rel + 2;
                let inner = &rest[open_len..open_len + close_rel];
                let raw = &rest[..total];
                atoms.push(InlineAtom::VaultLink(synthesize_live_wikilink(
                    source_path,
                    raw,
                    inner,
                    embedded,
                )));
                cursor += total;
                run_start = cursor;
                continue;
            }
        }

        // 3. Markdown link [label](dest) or ![alt](dest)
        if (rest.starts_with("![") && !rest.starts_with("![["))
            || (rest.starts_with('[') && !rest.starts_with("[["))
        {
            let is_img = rest.starts_with("![");
            let open_len = if is_img { 2 } else { 1 };
            let after_open = &rest[open_len..];
            if let Some(mid) = after_open.find("](")
                && !after_open[..mid].contains(['[', ']'])
                && let Some(close_rel) = after_open[mid + 2..].find(')')
            {
                let label = after_open[..mid].trim();
                let dest = after_open[mid + 2..mid + 2 + close_rel].trim();
                let total = open_len + mid + 2 + close_rel + 1;
                if !dest.is_empty() {
                    if cursor > run_start {
                        atoms.push(InlineAtom::RichRun(&line[run_start..cursor]));
                    }
                    if dest.starts_with("https://")
                        || dest.starts_with("http://")
                        || dest.starts_with("mailto:")
                    {
                        let shown = if label.is_empty() { dest } else { label };
                        atoms.push(InlineAtom::ExternalLink {
                            label: shown,
                            url: dest,
                        });
                    } else {
                        atoms.push(InlineAtom::VaultLink(synthesize_live_markdown_link(
                            source_path,
                            &rest[..total],
                            label,
                            dest,
                            is_img,
                        )));
                    }
                    cursor += total;
                    run_start = cursor;
                    continue;
                }
            }
        }

        // 4. Bare external URL https://... or http://...
        if (rest.starts_with("https://") || rest.starts_with("http://"))
            && (cursor == 0
                || line[..cursor]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            let url_len = rest
                .char_indices()
                .take_while(|(_, ch)| !ch.is_whitespace() && !matches!(ch, ')' | ']' | '>' | '"'))
                .last()
                .map_or(0, |(i, ch)| i + ch.len_utf8());
            if url_len > 8 {
                if cursor > run_start {
                    atoms.push(InlineAtom::RichRun(&line[run_start..cursor]));
                }
                let url = &rest[..url_len];
                atoms.push(InlineAtom::ExternalLink { label: url, url });
                cursor += url_len;
                run_start = cursor;
                continue;
            }
        }

        // 5. Inline #tag pill
        if rest.starts_with('#') && is_tag_boundary_before(line, cursor) {
            let tag_len = scan_hashtag_len(rest);
            if tag_len > 1 {
                if cursor > run_start {
                    atoms.push(InlineAtom::RichRun(&line[run_start..cursor]));
                }
                atoms.push(InlineAtom::Tag(&rest[..tag_len]));
                cursor += tag_len;
                run_start = cursor;
                continue;
            }
        }

        let ch = rest.chars().next().expect("cursor < line.len()");
        cursor += ch.len_utf8();
    }

    if run_start < line.len() {
        atoms.push(InlineAtom::RichRun(&line[run_start..]));
    }
    if atoms.is_empty() {
        atoms.push(InlineAtom::RichRun(line));
    }
    atoms
}

fn synthesize_live_wikilink(
    source_path: &str,
    raw: &str,
    inner: &str,
    embedded: bool,
) -> ResolvedLink {
    let (dest_part, label_part) = inner
        .split_once('|')
        .map_or((inner.trim(), inner.trim()), |(d, l)| (d.trim(), l.trim()));
    let (target_raw, anchor_raw) = dest_part
        .split_once('#')
        .map_or((dest_part, None), |(t, a)| (t.trim(), Some(a.trim())));
    let anchor = anchor_raw.filter(|a| !a.is_empty()).map(str::to_owned);

    if target_raw.is_empty() {
        return ResolvedLink {
            kind: if embedded {
                LinkKind::WikiEmbed
            } else {
                LinkKind::Wiki
            },
            raw: raw.to_owned(),
            target: String::new(),
            anchor,
            label: label_part.to_owned(),
            target_kind: LinkTargetKind::Note,
            status: LinkStatus::Resolved,
            candidates: vec![source_path.to_owned()],
        };
    }

    let is_attachment = has_attachment_ext(target_raw);
    let target_kind = if is_attachment {
        LinkTargetKind::Attachment
    } else {
        LinkTargetKind::Note
    };
    let candidate = if target_raw.contains('/') {
        if target_kind == LinkTargetKind::Note && !target_raw.ends_with(".md") {
            Some(format!("{target_raw}.md"))
        } else {
            Some(target_raw.to_owned())
        }
    } else {
        let dir = source_path.rsplit_once('/').map_or("", |(p, _)| p);
        let file = if target_kind == LinkTargetKind::Note && !target_raw.ends_with(".md") {
            format!("{target_raw}.md")
        } else {
            target_raw.to_owned()
        };
        Some(if dir.is_empty() {
            file
        } else {
            format!("{dir}/{file}")
        })
    };

    ResolvedLink {
        kind: if embedded {
            LinkKind::WikiEmbed
        } else {
            LinkKind::Wiki
        },
        raw: raw.to_owned(),
        target: target_raw.to_owned(),
        anchor,
        label: label_part.to_owned(),
        target_kind,
        status: if candidate.is_some() {
            LinkStatus::Resolved
        } else {
            LinkStatus::Unresolved
        },
        candidates: candidate.into_iter().collect(),
    }
}

fn synthesize_live_markdown_link(
    source_path: &str,
    raw: &str,
    label: &str,
    dest: &str,
    is_img: bool,
) -> ResolvedLink {
    let (target_part, anchor_part) = dest
        .split_once('#')
        .map_or((dest.trim(), None), |(t, a)| (t.trim(), Some(a.trim())));
    let anchor = anchor_part.filter(|a| !a.is_empty()).map(str::to_owned);
    let target_kind = if is_img || has_attachment_ext(target_part) {
        LinkTargetKind::Attachment
    } else {
        LinkTargetKind::Note
    };
    let resolved_path = if target_part.is_empty() {
        Some(source_path.to_owned())
    } else {
        resolve_relative_path(source_path, target_part).map(|p| {
            if target_kind == LinkTargetKind::Note && !p.ends_with(".md") {
                format!("{p}.md")
            } else {
                p
            }
        })
    };
    let shown = if label.is_empty() { dest } else { label };

    ResolvedLink {
        kind: if is_img {
            LinkKind::MarkdownImage
        } else {
            LinkKind::Markdown
        },
        raw: raw.to_owned(),
        target: target_part.to_owned(),
        anchor,
        label: shown.to_owned(),
        target_kind,
        status: if resolved_path.is_some() {
            LinkStatus::Resolved
        } else {
            LinkStatus::Unresolved
        },
        candidates: resolved_path.into_iter().collect(),
    }
}

fn resolve_relative_path(source_path: &str, rel: &str) -> Option<String> {
    let mut stack: Vec<&str> = source_path
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            part => stack.push(part),
        }
    }
    (!stack.is_empty()).then(|| stack.join("/"))
}

fn has_attachment_ext(target: &str) -> bool {
    target.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf"
        )
    })
}

/// Converts inline Markdown (`**bold**`, `*italic*`, `***both***`, `~~strike~~`,
/// `` `code` ``, `==highlight==`, `\*` escapes, and status keywords) into a styled
/// `LayoutJob` with syntax markers stripped cleanly!
pub(super) fn build_inline_styled_job(
    text: &str,
    font_size: f32,
    base_color: Color32,
    force_bold: bool,
    wrap_width: f32,
    pal: &SurfacePalette,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    let base = SpanStyle {
        size: font_size,
        color: if force_bold && base_color == pal.text {
            pal.syn_bold
        } else {
            base_color
        },
        bg: Color32::TRANSPARENT,
        bold: force_bold,
        italic: false,
        strike: false,
        mono: false,
    };

    append_rendered_inline_spans(&mut job, text, base, pal);
    job
}

#[derive(Clone, Copy)]
struct SpanStyle {
    size: f32,
    color: Color32,
    bg: Color32,
    bold: bool,
    italic: bool,
    strike: bool,
    mono: bool,
}

impl SpanStyle {
    fn to_format(self) -> TextFormat {
        let family = if self.mono {
            FontFamily::Monospace
        } else {
            FontFamily::Proportional
        };
        let size = if self.bold && !self.mono {
            self.size + 0.3
        } else {
            self.size
        };
        let mut fmt = TextFormat::simple(FontId::new(size, family), self.color);
        fmt.background = self.bg;
        fmt.italics = self.italic;
        if self.strike {
            fmt.strikethrough = Stroke::new(1.0, self.color);
        }
        fmt
    }
}

fn append_rendered_inline_spans(
    job: &mut LayoutJob,
    text: &str,
    base: SpanStyle,
    pal: &SurfacePalette,
) {
    let mut idx = 0usize;
    let mut plain_start = 0usize;

    while idx < text.len() {
        let rest = &text[idx..];

        // 1. Escaped punctuation \* \_ \~ \` etc.
        if rest.starts_with('\\')
            && let Some(ch) = rest[1..].chars().next()
            && ch.is_ascii_punctuation()
        {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let esc_end = idx + 1 + ch.len_utf8();
            job.append(&text[idx + 1..esc_end], 0.0, base.to_format());
            idx = esc_end;
            plain_start = idx;
            continue;
        }

        // 2. Inline code `...`
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|&b| b == b'`').count();
            let needle = &rest[..ticks];
            if let Some(close_rel) = rest[ticks..].find(needle) {
                append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
                let inner = &rest[ticks..ticks + close_rel];
                let code_text = format!(" {inner} ");
                let mut code_style = base;
                code_style.mono = true;
                code_style.size = (base.size - 1.5).max(12.5);
                code_style.color = pal.syn_code;
                code_style.bg = pal.code;
                job.append(&code_text, 0.0, code_style.to_format());
                idx += ticks + close_rel + ticks;
                plain_start = idx;
                continue;
            }
        }

        // 3. Highlight ==...==
        if let Some(close_rel) = match_delimited(rest, "==") {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut hl = base;
            hl.color = pal.syn_highlight_text;
            hl.bg = pal.syn_highlight_bg;
            append_rendered_inline_spans(job, &rest[2..2 + close_rel], hl, pal);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 4. Strikethrough ~~...~~
        if let Some(close_rel) = match_delimited(rest, "~~") {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut st = base;
            st.color = pal.muted;
            st.strike = true;
            append_rendered_inline_spans(job, &rest[2..2 + close_rel], st, pal);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 5. Bold + Italic ***...***
        if let Some(close_rel) = match_delimited(rest, "***") {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut bi = base;
            bi.bold = true;
            bi.italic = true;
            bi.color = pal.syn_bold;
            append_rendered_inline_spans(job, &rest[3..3 + close_rel], bi, pal);
            idx += 6 + close_rel;
            plain_start = idx;
            continue;
        }

        // 6. Bold **...** or __...__
        if let Some(close_rel) = match_delimited(rest, "**").or_else(|| match_delimited(rest, "__"))
        {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut b = base;
            b.bold = true;
            if b.color == pal.text {
                b.color = pal.syn_bold;
            }
            append_rendered_inline_spans(job, &rest[2..2 + close_rel], b, pal);
            idx += 4 + close_rel;
            plain_start = idx;
            continue;
        }

        // 7. Italic *...* or _..._
        if let Some((delim_len, close_rel)) = match_single_emphasis(text, idx) {
            append_prose_with_keywords(job, &text[plain_start..idx], base, pal);
            let mut it = base;
            it.italic = true;
            if it.color == pal.text {
                it.color = pal.syn_italic;
            }
            append_rendered_inline_spans(job, &rest[delim_len..delim_len + close_rel], it, pal);
            idx += delim_len + close_rel + delim_len;
            plain_start = idx;
            continue;
        }

        let ch = rest.chars().next().expect("idx < text.len()");
        idx += ch.len_utf8();
    }

    append_prose_with_keywords(job, &text[plain_start..], base, pal);
}

fn append_prose_with_keywords(
    job: &mut LayoutJob,
    slice: &str,
    base: SpanStyle,
    pal: &SurfacePalette,
) {
    if slice.is_empty() {
        return;
    }
    let mut idx = 0usize;
    let mut start = 0usize;
    while idx < slice.len() {
        let rest = &slice[idx..];
        let first = rest.chars().next().expect("idx < slice.len()");
        let prev_ok = idx == 0
            || slice[..idx]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if first.is_ascii_uppercase() && prev_ok {
            let len = rest.bytes().take_while(|b| b.is_ascii_uppercase()).count();
            let next_ok = len >= rest.len()
                || rest[len..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_');
            if next_ok && let Some((fg, bg)) = status_keyword_badge(&rest[..len], pal) {
                if idx > start {
                    job.append(&slice[start..idx], 0.0, base.to_format());
                }
                let mut kw = base;
                kw.color = fg;
                kw.bg = bg;
                kw.bold = true;
                job.append(&rest[..len], 0.0, kw.to_format());
                idx += len;
                start = idx;
                continue;
            }
        }
        idx += first.len_utf8();
    }
    if start < slice.len() {
        job.append(&slice[start..], 0.0, base.to_format());
    }
}

fn status_keyword_badge(word: &str, pal: &SurfacePalette) -> Option<(Color32, Color32)> {
    match word {
        "TODO" | "WARNING" | "WIP" => Some((pal.warning, pal.syn_highlight_bg)),
        "FIXME" | "BUG" | "ERROR" => Some((pal.error, pal.conflict_bg)),
        "NOTE" | "INFO" => Some((pal.syn_callout_note, Color32::from_rgb(28, 49, 62))),
        "IMPORTANT" => Some((pal.syn_callout_important, pal.syn_tag_bg)),
        "DONE" => Some((pal.accent, pal.selection)),
        _ => None,
    }
}

fn match_delimited(rest: &str, delim: &str) -> Option<usize> {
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

fn match_single_emphasis(full: &str, idx: usize) -> Option<(usize, usize)> {
    let rest = &full[idx..];
    let ch = rest.chars().next()?;
    if ch != '*' && ch != '_' {
        return None;
    }
    if rest.starts_with("**") || rest.starts_with("__") {
        return None;
    }
    // Avoid matching mid-word snake_case underscores like foo_bar_baz!
    if ch == '_'
        && idx > 0
        && full[..idx]
            .chars()
            .next_back()
            .is_some_and(|prev| prev.is_alphanumeric())
    {
        return None;
    }
    let inner = &rest[1..];
    let first = inner.chars().next()?;
    if first.is_whitespace() {
        return None;
    }
    for (rel_idx, c) in inner.char_indices() {
        if c == ch {
            if inner[rel_idx..].starts_with("**") || inner[rel_idx..].starts_with("__") {
                return None;
            }
            if rel_idx == 0 || inner[..rel_idx].ends_with(char::is_whitespace) {
                continue;
            }
            if ch == '_'
                && inner[rel_idx + 1..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
            {
                continue;
            }
            return Some((1, rel_idx));
        }
    }
    None
}

fn strip_inline_markdown_markers(text: &str) -> String {
    let pal = super::theme::palette(crate::ThemeMode::Dark);
    let job = build_inline_styled_job(text, 16.0, pal.text, false, f32::INFINITY, pal);
    job.text.trim().to_owned()
}

pub(super) fn render_link_chip(ui: &mut egui::Ui, link: &ResolvedLink, busy: bool) -> bool {
    let pal = surfaces(ui.ctx());
    let prefix = match link.target_kind {
        LinkTargetKind::Note => "↗ ",
        LinkTargetKind::Attachment => "첨부: ",
    };
    let (color, suffix) = match link.status {
        LinkStatus::Resolved => (pal.accent, String::new()),
        LinkStatus::Ambiguous => (pal.warning, format!(" · 동명 {}개", link.candidates.len())),
        LinkStatus::Unresolved => (pal.muted, " · 없음".into()),
    };
    let text = format!("{prefix}{}{suffix}", link.label);
    let hover = match link.status {
        LinkStatus::Resolved => link
            .candidates
            .first()
            .cloned()
            .unwrap_or_else(|| link.raw.clone()),
        LinkStatus::Ambiguous => format!("후보 선택: {}", link.candidates.join(", ")),
        LinkStatus::Unresolved => format!("찾을 수 없음: {}", link.raw),
    };
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 23.0;
        ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
        ui.add_enabled(
            !busy,
            Button::new(RichText::new(text).color(color).size(13.5))
                .min_size(egui::vec2(0.0, 23.0)),
        )
        .on_hover_text(hover)
        .clicked()
    })
    .inner
}

pub(super) fn render_properties_card(ui: &mut egui::Ui, raw: &str) {
    let pal = surfaces(ui.ctx());
    egui::Frame::new()
        .fill(pal.toolbar)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.collapsing(
                RichText::new("문서 속성 (YAML)")
                    .size(13.0)
                    .color(pal.muted),
                |ui| {
                    for line in raw.lines() {
                        if let Some((key, val)) = line.split_once(':')
                            && !key.trim_start().starts_with('-')
                        {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("{}:", key.trim()))
                                        .monospace()
                                        .size(12.5)
                                        .strong()
                                        .color(pal.syn_type),
                                );
                                ui.label(
                                    RichText::new(val.trim())
                                        .monospace()
                                        .size(12.5)
                                        .color(pal.text),
                                );
                            });
                        } else {
                            ui.label(RichText::new(line).monospace().size(12.5).color(pal.muted));
                        }
                    }
                },
            );
        });
}

fn parse_fence_open(line: &str) -> Option<(char, usize, &str)> {
    let clean = line.trim_end_matches('\r');
    let indent = clean.bytes().take_while(|&b| b == b' ').count();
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
    let info = rest[count..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    let lang = info.split_whitespace().next().unwrap_or("");
    Some((ch, count, lang))
}

fn is_fence_close(line: &str, fence_ch: char, min_len: usize) -> bool {
    let clean = line.trim_end_matches('\r');
    let indent = clean.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &clean[indent..];
    let count = rest.bytes().take_while(|&b| b == fence_ch as u8).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn is_horizontal_rule(trimmed: &str) -> bool {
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

fn strip_blockquote_prefix(trimmed: &str) -> &str {
    let after = trimmed.strip_prefix('>').unwrap_or(trimmed);
    after.strip_prefix(' ').unwrap_or(after)
}

fn parse_callout_header(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if !trimmed.starts_with("[!") {
        return None;
    }
    let close = trimmed.find(']')?;
    let kind = &trimmed[2..close];
    if kind.is_empty()
        || !kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let mut after = &trimmed[close + 1..];
    if after.starts_with(['+', '-']) {
        after = &after[1..];
    }
    Some((kind, after.trim()))
}

fn callout_korean_label(kind: &str) -> &'static str {
    match kind.to_ascii_uppercase().as_str() {
        "NOTE" | "INFO" => "참고",
        "TIP" | "HINT" => "팁",
        "IMPORTANT" => "중요",
        "WARNING" | "ATTENTION" => "주의",
        "CAUTION" | "DANGER" | "ERROR" => "경고",
        "SUCCESS" | "CHECK" | "DONE" => "완료",
        "EXAMPLE" => "예시",
        _ => "콜아웃",
    }
}

fn blend_colors(a: Color32, b: Color32, t: f32) -> Color32 {
    let inv = 1.0 - t;
    Color32::from_rgb(
        (a.r() as f32 * inv + b.r() as f32 * t) as u8,
        (a.g() as f32 * inv + b.g() as f32 * t) as u8,
        (a.b() as f32 * inv + b.b() as f32 * t) as u8,
    )
}

fn looks_like_table_row(trimmed: &str) -> bool {
    trimmed.contains('|') && !trimmed.starts_with("```") && !trimmed.starts_with("~~~")
}

fn parse_table_separator(trimmed: &str) -> Option<Vec<ColumnAlign>> {
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return None;
    }
    let cells = split_table_cells(trimmed);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let core = c.trim_start_matches(':').trim_end_matches(':');
        if core.len() < 3 || !core.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => ColumnAlign::Center,
            (false, true) => ColumnAlign::Right,
            _ => ColumnAlign::Left,
        });
    }
    Some(aligns)
}

fn split_table_cells(trimmed: &str) -> Vec<String> {
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed.strip_prefix('|').unwrap_or(trimmed));
    inner.split('|').map(|s| s.trim().to_owned()).collect()
}

pub(crate) fn parse_heading_line(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim();
    (!text.is_empty()).then_some((hashes as u8, text))
}

pub(crate) fn anchor_matches(heading: &str, anchor: &str) -> bool {
    normalize_anchor(heading) == normalize_anchor(anchor)
}

fn normalize_anchor(value: &str) -> String {
    value
        .trim()
        .trim_start_matches('#')
        .to_lowercase()
        .split(|ch: char| ch.is_whitespace() || ch == '-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keep the raw document intact for editing and copying.
#[cfg(test)]
pub(super) fn reader_parts<'a>(source: &'a str, title: &str) -> (Option<&'a str>, &'a str) {
    let (properties, body, _) = reader_parts_with_offset(source, title);
    (properties, body)
}

/// Same as `reader_parts`, plus the 0-based line index where `body` begins inside `source`
/// so interactive task checkboxes toggle the exact line in `session.draft`.
pub(super) fn reader_parts_with_offset<'a>(
    source: &'a str,
    title: &str,
) -> (Option<&'a str>, &'a str, usize) {
    let mut body = source;
    let mut properties = None;
    if let Some(rest) = source
        .strip_prefix("---\n")
        .or_else(|| source.strip_prefix("---\r\n"))
    {
        let mut offset = 0;
        for line in rest.split_inclusive('\n') {
            if line.trim_end() == "---" {
                let raw = &rest[..offset];
                if raw.lines().any(|line| line.contains(':')) {
                    properties = Some(raw.trim_end());
                    body = &rest[offset + line.len()..];
                }
                break;
            }
            offset += line.len();
        }
    }
    let start = body.trim_start_matches(['\r', '\n']);
    if let Some(heading) = start.lines().next()
        && heading.strip_prefix("# ") == Some(title)
    {
        body = start[heading.len()..].trim_start_matches(['\r', '\n']);
    }
    let consumed_bytes = source.len().saturating_sub(body.len());
    let line_offset = source[..consumed_bytes]
        .bytes()
        .filter(|&b| b == b'\n')
        .count();
    (properties, body, line_offset)
}

/// Toggles `- [ ] ` <-> `- [x] ` at `target_line` (0-indexed) in `draft`, preserving `\r\n` vs `\n`.
pub(crate) fn toggle_task_line_in_draft(draft: &mut String, target_line: usize) -> bool {
    let mut offset = 0usize;
    for (idx, raw_line) in draft.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let clean = raw_line.trim_end_matches(['\r', '\n']);
            let ws_len = clean.len() - clean.trim_start_matches([' ', '\t']).len();
            let trimmed = &clean[ws_len..];
            let marker_len = if trimmed.starts_with("- ")
                || trimmed.starts_with("* ")
                || trimmed.starts_with("+ ")
            {
                2
            } else {
                return false;
            };
            let box_start = offset + ws_len + marker_len;
            if draft[box_start..].starts_with("[ ] ") {
                draft.replace_range(box_start..box_start + 3, "[x]");
                return true;
            }
            if draft[box_start..].starts_with("[x] ") || draft[box_start..].starts_with("[X] ") {
                draft.replace_range(box_start..box_start + 3, "[ ]");
                return true;
            }
            return false;
        }
        offset += raw_line.len();
    }
    false
}

/// Extracts live document statistics, headings (for live Outline), tags (YAML + inline `#tag`),
/// and task completion counts directly from the current draft.
pub(crate) struct LiveDocumentSummary {
    pub(crate) headings: Vec<Heading>,
    pub(crate) tags: Vec<String>,
    pub(crate) tasks_done: usize,
    pub(crate) tasks_total: usize,
    pub(crate) words: usize,
    pub(crate) chars: usize,
    pub(crate) lines: usize,
}

pub(crate) fn summarize_live_markdown(
    draft: &str,
    metadata_tags: &[String],
) -> LiveDocumentSummary {
    let mut headings = Vec::new();
    let mut tag_set = HashSet::new();
    let mut tags = Vec::new();
    for t in metadata_tags {
        let clean = t.trim().trim_start_matches('#').to_owned();
        if !clean.is_empty() && tag_set.insert(clean.clone()) {
            tags.push(clean);
        }
    }

    let (props, _, _) = reader_parts_with_offset(draft, "");
    if let Some(yaml) = props {
        extract_yaml_tags(yaml, &mut tag_set, &mut tags);
    }

    let mut in_fence: Option<(char, usize)> = None;
    let mut in_frontmatter = props.is_some();
    let mut fm_delims = 0usize;
    let mut tasks_done = 0usize;
    let mut tasks_total = 0usize;

    for (line_idx, line) in draft.lines().enumerate() {
        if in_frontmatter {
            if line.trim_end() == "---" {
                fm_delims += 1;
                if fm_delims >= 2 {
                    in_frontmatter = false;
                }
            }
            continue;
        }

        if let Some((ch, min_len)) = in_fence {
            if is_fence_close(line, ch, min_len) {
                in_fence = None;
            }
            continue;
        }
        if let Some((ch, len, _)) = parse_fence_open(line) {
            in_fence = Some((ch, len));
            continue;
        }

        let trimmed = line.trim_start();
        if let Some((level, raw_heading)) = parse_heading_line(trimmed) {
            let clean_text = strip_inline_markdown_markers(raw_heading);
            if !clean_text.is_empty() {
                headings.push(Heading {
                    level,
                    anchor: clean_text.clone(),
                    text: clean_text,
                    line: line_idx + 1,
                });
            }
        }

        if let Some(item) = parse_list_item(line)
            && let ListMarker::Task(done) = item.marker
        {
            tasks_total += 1;
            if done {
                tasks_done += 1;
            }
        }

        scan_inline_tags(line, &mut tag_set, &mut tags);
    }

    let words = draft.split_whitespace().count();
    let chars = draft.chars().count();
    let lines = draft.lines().count().max(usize::from(!draft.is_empty()));

    LiveDocumentSummary {
        headings,
        tags,
        tasks_done,
        tasks_total,
        words,
        chars,
        lines,
    }
}

fn extract_yaml_tags(yaml: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let mut in_tags_list = false;
    for line in yaml.lines() {
        let trimmed = line.trim();
        if let Some((key, val)) = trimmed.split_once(':')
            && !key.starts_with('-')
        {
            if key.trim() == "tags" || key.trim() == "tag" {
                let v = val.trim();
                if v.is_empty() {
                    in_tags_list = true;
                } else {
                    in_tags_list = false;
                    let inner = v.trim_start_matches('[').trim_end_matches(']');
                    for part in inner.split([',', ' ']) {
                        let clean = part
                            .trim()
                            .trim_matches(['"', '\''])
                            .trim_start_matches('#');
                        if !clean.is_empty() && seen.insert(clean.to_owned()) {
                            out.push(clean.to_owned());
                        }
                    }
                }
            } else {
                in_tags_list = false;
            }
        } else if in_tags_list && let Some(item) = trimmed.strip_prefix('-') {
            let clean = item
                .trim()
                .trim_matches(['"', '\''])
                .trim_start_matches('#');
            if !clean.is_empty() && seen.insert(clean.to_owned()) {
                out.push(clean.to_owned());
            }
        }
    }
}

fn scan_inline_tags(line: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let mut idx = 0usize;
    while idx < line.len() {
        let rest = &line[idx..];
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|&b| b == b'`').count();
            let needle = &rest[..ticks];
            if let Some(close_rel) = rest[ticks..].find(needle) {
                idx += ticks + close_rel + ticks;
                continue;
            }
        }
        if rest.starts_with('#') && is_tag_boundary_before(line, idx) {
            let len = scan_hashtag_len(rest);
            if len > 1 {
                let clean = &rest[1..len];
                if seen.insert(clean.to_owned()) {
                    out.push(clean.to_owned());
                }
                idx += len;
                continue;
            }
        }
        let ch = rest.chars().next().expect("idx < line.len()");
        idx += ch.len_utf8();
    }
}

#[cfg(test)]
mod tests {
    use super::{callout_korean_label, status_keyword_badge};
    use crate::{ThemeMode, app::theme};

    #[test]
    fn warning_and_error_keywords_and_callouts_match_exact_palette_in_both_themes() {
        assert_eq!(callout_korean_label("WARNING"), "주의");
        assert_eq!(callout_korean_label("warning"), "주의");
        assert_eq!(callout_korean_label("ERROR"), "경고");
        assert_eq!(callout_korean_label("error"), "경고");
        assert_eq!(callout_korean_label("pal.warning"), "콜아웃");
        assert_eq!(callout_korean_label("pal.error"), "콜아웃");

        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let pal = theme::palette(mode);
            assert_eq!(
                status_keyword_badge("WARNING", pal),
                Some((pal.warning, pal.syn_highlight_bg)),
                "{mode:?}"
            );
            assert_eq!(
                status_keyword_badge("ERROR", pal),
                Some((pal.error, pal.conflict_bg)),
                "{mode:?}"
            );
            assert_eq!(status_keyword_badge("pal.warning", pal), None, "{mode:?}");
            assert_eq!(status_keyword_badge("pal.error", pal), None, "{mode:?}");
        }
    }
}
