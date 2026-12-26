use eframe::egui::{self, Button, Label, RichText};

use crate::api::{LinkStatus, LinkTargetKind, ResolvedLink};

use super::theme::{ACCENT, MUTED, SELECTION, WARNING, banner_frame};

#[allow(clippy::too_many_arguments)]
pub(super) fn render_markdown_body(
    ui: &mut egui::Ui,
    body: &str,
    links: &[ResolvedLink],
    active_anchor: Option<&str>,
    scroll_to_anchor: bool,
    busy: bool,
    scrolled: &mut bool,
    clicked_link: &mut Option<ResolvedLink>,
) {
    let mut in_code_block = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_block = !in_code_block;
            ui.add(Label::new(RichText::new(line).monospace().size(14.5).color(MUTED)).wrap());
            continue;
        }
        if in_code_block {
            ui.add(Label::new(RichText::new(line).monospace().size(14.5).color(MUTED)).wrap());
            continue;
        }
        if let Some((level, heading_text)) = parse_heading_line(trimmed) {
            let size = match level {
                1 => 24.0,
                2 => 20.5,
                3 => 18.0,
                _ => 16.5,
            };
            let matched = active_anchor.is_some_and(|anchor| anchor_matches(heading_text, anchor));
            ui.add_space(6.0);
            let response = if matched {
                banner_frame(SELECTION, ACCENT)
                    .show(ui, |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(heading_text)
                                    .size(size)
                                    .strong()
                                    .color(ACCENT),
                            )
                            .wrap()
                            .selectable(true),
                        )
                    })
                    .response
            } else {
                ui.add(
                    Label::new(RichText::new(heading_text).size(size).strong())
                        .wrap()
                        .selectable(true),
                )
            };
            if matched && scroll_to_anchor && !*scrolled {
                response.scroll_to_me(Some(egui::Align::TOP));
                *scrolled = true;
            }
            ui.add_space(2.0);
            continue;
        }

        if line.is_empty() {
            ui.add_space(6.0);
            continue;
        }

        let segments = split_line_with_links(line, links);
        if segments.len() == 1 && matches!(segments[0], LineSegment::Text(_)) {
            ui.add(
                Label::new(RichText::new(line).size(16.0))
                    .wrap()
                    .selectable(true),
            );
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for segment in segments {
                    match segment {
                        LineSegment::Text(text) => {
                            if !text.is_empty() {
                                ui.add(Label::new(RichText::new(text).size(16.0)).selectable(true));
                            }
                        }
                        LineSegment::Link(link) => {
                            if render_link_chip(ui, link, busy) {
                                *clicked_link = Some(link.clone());
                            }
                        }
                    }
                }
            });
        }
    }
}

enum LineSegment<'a> {
    Text(&'a str),
    Link(&'a ResolvedLink),
}

fn split_line_with_links<'a>(line: &'a str, links: &'a [ResolvedLink]) -> Vec<LineSegment<'a>> {
    let mut segments = Vec::new();
    let mut cursor = 0;
    while cursor < line.len() {
        let rest = &line[cursor..];
        let mut best: Option<(usize, &'a ResolvedLink)> = None;
        for link in links {
            if link.raw.is_empty() {
                continue;
            }
            if let Some(pos) = rest.find(&link.raw) {
                let replace = match best {
                    None => true,
                    Some((best_pos, best_link)) => {
                        pos < best_pos || (pos == best_pos && link.raw.len() > best_link.raw.len())
                    }
                };
                if replace {
                    best = Some((pos, link));
                }
            }
        }
        let Some((pos, link)) = best else {
            segments.push(LineSegment::Text(rest));
            break;
        };
        if pos > 0 {
            segments.push(LineSegment::Text(&rest[..pos]));
        }
        segments.push(LineSegment::Link(link));
        cursor += pos + link.raw.len();
    }
    if segments.is_empty() {
        segments.push(LineSegment::Text(line));
    }
    segments
}

pub(super) fn render_link_chip(ui: &mut egui::Ui, link: &ResolvedLink, busy: bool) -> bool {
    let prefix = match link.target_kind {
        LinkTargetKind::Note => "",
        LinkTargetKind::Attachment => "첨부: ",
    };
    let (color, suffix) = match link.status {
        LinkStatus::Resolved => (ACCENT, String::new()),
        LinkStatus::Ambiguous => (WARNING, format!(" · 동명 {}개", link.candidates.len())),
        LinkStatus::Unresolved => (MUTED, " · 없음".into()),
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
    ui.add_enabled(
        !busy,
        Button::new(RichText::new(text).color(color).size(14.5)),
    )
    .on_hover_text(hover)
    .clicked()
}

fn parse_heading_line(trimmed: &str) -> Option<(u8, &str)> {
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
pub(super) fn reader_parts<'a>(source: &'a str, title: &str) -> (Option<&'a str>, &'a str) {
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
    (properties, body)
}
