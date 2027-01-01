use std::collections::HashSet;

use eframe::egui::{
    self, Button, CornerRadius, Id, Layout, Margin, RichText, Stroke, TextEdit,
    text::{CCursor, CCursorRange},
};

use crate::{
    api::{DocumentMetadata, Entry, Kind},
    workspace::name,
};

use super::{
    markdown_view::summarize_live_markdown,
    theme::{field, surfaces},
};

#[derive(Clone, Debug, Default)]
pub(crate) struct EditorFindState {
    pub(crate) open: bool,
    pub(crate) query: String,
    pub(crate) replacement: String,
    pub(crate) active_index: usize,
    pub(crate) focus_query: bool,
}

/// Finds all non-overlapping case-insensitive occurrences of `needle` inside `haystack`,
/// returning character index ranges `(start_char, end_char)`.
pub(crate) fn find_matches_char_ranges(haystack: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    let needle_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if needle_lower.is_empty() {
        return Vec::new();
    }

    // Map each lowered char position back to original char index in `haystack`.
    let mut lowered_chars = Vec::with_capacity(haystack.len());
    let mut orig_start_for_lower = Vec::with_capacity(haystack.len());
    let mut orig_end_for_lower = Vec::with_capacity(haystack.len());

    for (orig_char_idx, ch) in haystack.chars().enumerate() {
        for low in ch.to_lowercase() {
            lowered_chars.push(low);
            orig_start_for_lower.push(orig_char_idx);
            orig_end_for_lower.push(orig_char_idx + 1);
        }
    }

    let n_len = needle_lower.len();
    if lowered_chars.len() < n_len {
        return Vec::new();
    }

    let mut matches = Vec::new();
    let mut i = 0usize;
    while i + n_len <= lowered_chars.len() {
        if lowered_chars[i..i + n_len] == needle_lower[..] {
            let start_char = orig_start_for_lower[i];
            let end_char = orig_end_for_lower[i + n_len - 1];
            matches.push((start_char, end_char));
            i += n_len;
        } else {
            i += 1;
        }
    }
    matches
}

/// Replaces the `match_idx`-th occurrence of `needle` in `draft` with `replacement`.
/// Returns the new `(start_char, end_char)` selection of the inserted replacement.
pub(crate) fn replace_single_match(
    draft: &mut String,
    needle: &str,
    replacement: &str,
    match_idx: usize,
) -> Option<(usize, usize)> {
    let matches = find_matches_char_ranges(draft, needle);
    if matches.is_empty() {
        return None;
    }
    let &(start_char, end_char) = matches.get(match_idx % matches.len())?;
    let start_byte = char_to_byte(draft, start_char);
    let end_byte = char_to_byte(draft, end_char);
    draft.replace_range(start_byte..end_byte, replacement);
    let repl_chars = replacement.chars().count();
    Some((start_char, start_char + repl_chars))
}

/// Replaces all non-overlapping occurrences of `needle` in `draft` with `replacement`.
/// Returns the number of replacements made.
pub(crate) fn replace_all_matches(draft: &mut String, needle: &str, replacement: &str) -> usize {
    let matches = find_matches_char_ranges(draft, needle);
    if matches.is_empty() {
        return 0;
    }
    for &(start_char, end_char) in matches.iter().rev() {
        let start_byte = char_to_byte(draft, start_char);
        let end_byte = char_to_byte(draft, end_char);
        draft.replace_range(start_byte..end_byte, replacement);
    }
    matches.len()
}

/// Detects an unclosed `[[query` immediately preceding `caret_char` on the same line
/// (not inside `![[` attachment embeds if closed, and containing no `]` or newline).
/// Returns `(open_bracket_char_idx, caret_char_idx, query_slice)`.
pub(crate) fn detect_unclosed_wikilink(
    draft: &str,
    caret_char: usize,
) -> Option<(usize, usize, &str)> {
    let total_chars = draft.chars().count();
    let clamped_caret = caret_char.min(total_chars);
    let caret_byte = char_to_byte(draft, clamped_caret);
    let before = &draft[..caret_byte];
    let line_start_byte = before.rfind('\n').map_or(0, |pos| pos + 1);
    let line_prefix = &before[line_start_byte..];

    let open_rel = line_prefix.rfind("[[")?;
    let query = &line_prefix[open_rel + 2..];
    if query.contains(']') || query.contains('[') || query.len() > 80 {
        return None;
    }
    let open_byte = line_start_byte + open_rel;
    let open_char = draft[..open_byte].chars().count();
    Some((open_char, clamped_caret, query))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WikilinkCandidate {
    pub(crate) insert_target: String,
    pub(crate) display_label: String,
}

pub(crate) fn collect_wikilink_candidates(
    current_doc_path: &str,
    draft: &str,
    query: &str,
    directory_entries: &[Entry],
    saved_draft_paths: &[String],
    metadata: Option<&DocumentMetadata>,
) -> Vec<WikilinkCandidate> {
    let needle = query.trim().to_lowercase();
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();

    // 1. Same-document heading anchors (#섹션)
    let summary = summarize_live_markdown(draft, &[]);
    for heading in &summary.headings {
        let target = format!("#{}", heading.anchor);
        if (needle.is_empty()
            || needle.starts_with('#') && target.to_lowercase().contains(&needle)
            || heading.text.to_lowercase().contains(&needle))
            && seen.insert(target.clone())
        {
            candidates.push(WikilinkCandidate {
                insert_target: target.clone(),
                display_label: format!("{target} (현재 문서 섹션)"),
            });
        }
    }

    let mut consider_note_path = |path: &str| {
        if path == current_doc_path || !path.ends_with(".md") {
            return;
        }
        let stem = name(path).trim_end_matches(".md");
        if (needle.is_empty()
            || stem.to_lowercase().contains(&needle)
            || path.to_lowercase().contains(&needle))
            && seen.insert(stem.to_owned())
        {
            let label = if path.contains('/') {
                format!("{stem} ({path})")
            } else {
                stem.to_owned()
            };
            candidates.push(WikilinkCandidate {
                insert_target: stem.to_owned(),
                display_label: label,
            });
        }
    };

    // 2. Current folder files
    for entry in directory_entries {
        if entry.kind == Kind::File {
            consider_note_path(&entry.path);
        }
    }

    // 3. Connected links & backlinks from metadata
    if let Some(meta) = metadata {
        for backlink in &meta.backlinks {
            consider_note_path(&backlink.path);
        }
        for link in &meta.links {
            for cand in &link.candidates {
                consider_note_path(cand);
            }
        }
    }

    // 4. Local saved draft paths
    for path in saved_draft_paths {
        consider_note_path(path);
    }

    candidates.truncate(8);
    candidates
}

/// Completes `[[query` at `(open_char..caret_char)` into `[[target]]` (avoiding duplicate `]]` if already present).
pub(crate) fn apply_wikilink_completion(
    draft: &mut String,
    open_char: usize,
    caret_char: usize,
    target: &str,
) -> usize {
    let open_byte = char_to_byte(draft, open_char);
    let mut end_byte = char_to_byte(draft, caret_char);
    if draft[end_byte..].starts_with("]]") {
        end_byte += 2;
    }
    let replacement = format!("[[{target}]]");
    draft.replace_range(open_byte..end_byte, &replacement);
    draft[..open_byte + replacement.len()].chars().count()
}

pub(super) fn render_find_replace_bar(
    ui: &mut egui::Ui,
    editor_id: Id,
    draft: &mut String,
    state: &mut EditorFindState,
    ime_composing: bool,
) -> bool {
    if !state.open {
        return false;
    }

    let mut draft_modified = false;
    let mut close_bar = false;
    let matches = find_matches_char_ranges(draft, &state.query);
    if !matches.is_empty() && state.active_index >= matches.len() {
        state.active_index = 0;
    }

    let find_input_id = Id::unique(("doc-find-query", editor_id));
    let pal = surfaces(ui.ctx());

    egui::Frame::new()
        .fill(pal.banner)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("본문 찾기").size(12.0).color(pal.muted));
                let find_resp = ui.add(
                    field(ui.ctx(), &mut state.query)
                        .id(find_input_id)
                        .desired_width(148.0)
                        .hint_text("찾을 단어"),
                );
                if state.focus_query {
                    state.focus_query = false;
                    ui.memory_mut(|mem| mem.request_focus(find_input_id));
                }
                if find_resp.changed() {
                    state.active_index = 0;
                    if let Some(&(s, e)) = find_matches_char_ranges(draft, &state.query).first() {
                        select_editor_range(ui.ctx(), editor_id, s, e, false);
                    }
                }
                let enter = find_resp.lost_focus()
                    && !ime_composing
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));

                let count_label = if state.query.is_empty() {
                    "0건".to_owned()
                } else if matches.is_empty() {
                    "일치 없음".to_owned()
                } else {
                    format!("{}/{}건", state.active_index + 1, matches.len())
                };
                let count_color = if !state.query.is_empty() && matches.is_empty() {
                    pal.warning
                } else {
                    pal.accent
                };
                ui.label(
                    RichText::new(count_label)
                        .monospace()
                        .size(12.0)
                        .color(count_color),
                );

                let has_matches = !matches.is_empty();
                if ui.add_enabled(has_matches, Button::new("이전")).clicked() {
                    state.active_index = if state.active_index == 0 {
                        matches.len() - 1
                    } else {
                        state.active_index - 1
                    };
                    let (s, e) = matches[state.active_index];
                    select_editor_range(ui.ctx(), editor_id, s, e, true);
                }
                if ui.add_enabled(has_matches, Button::new("다음")).clicked()
                    || (enter && has_matches)
                {
                    state.active_index = (state.active_index + 1) % matches.len();
                    let (s, e) = matches[state.active_index];
                    select_editor_range(ui.ctx(), editor_id, s, e, true);
                }

                ui.separator();
                ui.label(RichText::new("바꾸기").size(12.0).color(pal.muted));
                ui.add(
                    field(ui.ctx(), &mut state.replacement)
                        .desired_width(136.0)
                        .hint_text("바꿀 내용"),
                );
                if ui
                    .add_enabled(has_matches && !ime_composing, Button::new("바꾸기"))
                    .clicked()
                    && let Some((s, e)) = replace_single_match(
                        draft,
                        &state.query,
                        &state.replacement,
                        state.active_index,
                    )
                {
                    draft_modified = true;
                    select_editor_range(ui.ctx(), editor_id, s, e, true);
                }
                if ui
                    .add_enabled(has_matches && !ime_composing, Button::new("모두 바꾸기"))
                    .clicked()
                    && replace_all_matches(draft, &state.query, &state.replacement) > 0
                {
                    draft_modified = true;
                    state.active_index = 0;
                }

                ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(RichText::new("닫기").size(12.0).color(pal.muted))
                        .clicked()
                        || (!ime_composing && ui.input(|i| i.key_pressed(egui::Key::Escape)))
                    {
                        close_bar = true;
                    }
                });
            });
        });

    if close_bar {
        state.open = false;
        ui.memory_mut(|mem| mem.request_focus(editor_id));
    }
    draft_modified
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_wikilink_autocomplete_bar(
    ui: &mut egui::Ui,
    editor_id: Id,
    doc_path: &str,
    draft: &mut String,
    ime_composing: bool,
    directory_entries: &[Entry],
    saved_draft_paths: &[String],
    metadata: Option<&DocumentMetadata>,
) -> bool {
    if ime_composing {
        return false;
    }
    let Some(caret_char) = TextEdit::load_state(ui.ctx(), editor_id)
        .and_then(|state| state.cursor.char_range())
        .map(|r| r.primary.index.0)
    else {
        return false;
    };

    let Some((open_char, end_char, query)) = detect_unclosed_wikilink(draft, caret_char) else {
        return false;
    };
    let candidates = collect_wikilink_candidates(
        doc_path,
        draft,
        query,
        directory_entries,
        saved_draft_paths,
        metadata,
    );
    if candidates.is_empty() {
        return false;
    }

    let mut chosen_target: Option<String> = None;
    let pal = surfaces(ui.ctx());
    ui.add_space(3.0);
    egui::Frame::new()
        .fill(pal.banner)
        .stroke(Stroke::new(1.0, pal.syn_link))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
                ui.spacing_mut().interact_size.y = 23.0;
                ui.label(
                    RichText::new("[[ 위키링크 자동완성:")
                        .monospace()
                        .size(12.0)
                        .color(pal.syn_link),
                );
                for cand in &candidates {
                    if ui
                        .add(
                            Button::new(
                                RichText::new(&cand.display_label)
                                    .size(12.5)
                                    .color(pal.text),
                            )
                            .min_size(egui::vec2(0.0, 23.0)),
                        )
                        .clicked()
                    {
                        chosen_target = Some(cand.insert_target.clone());
                    }
                }
            });
        });

    if let Some(target) = chosen_target {
        let new_caret = apply_wikilink_completion(draft, open_char, end_char, &target);
        select_editor_range(ui.ctx(), editor_id, new_caret, new_caret, true);
        return true;
    }
    false
}

fn select_editor_range(
    ctx: &egui::Context,
    editor_id: Id,
    start_char: usize,
    end_char: usize,
    focus_editor: bool,
) {
    let mut state = TextEdit::load_state(ctx, editor_id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(start_char),
        CCursor::new(end_char),
    )));
    TextEdit::store_state(ctx, editor_id, state);
    if focus_editor {
        ctx.memory_mut(|mem| mem.request_focus(editor_id));
    }
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte_idx, _)| byte_idx)
}
