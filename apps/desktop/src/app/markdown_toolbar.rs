use eframe::egui::{
    self, Button, CornerRadius, Id, Margin, RichText, Stroke, TextEdit,
    text::{CCursor, CCursorRange},
};

use super::theme::surfaces;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkdownTool {
    Heading1,
    Heading2,
    Heading3,
    Bold,
    Italic,
    Strikethrough,
    Highlight,
    InlineCode,
    BulletList,
    NumberedList,
    TaskList,
    Quote,
    CalloutNote,
    WikiLink,
    ExternalLink,
    AttachmentEmbed,
    CodeBlock,
    Table,
    HorizontalRule,
}

impl MarkdownTool {
    pub(crate) fn badge(self) -> &'static str {
        match self {
            Self::Heading1 => "H1",
            Self::Heading2 => "H2",
            Self::Heading3 => "H3",
            Self::Bold => "B",
            Self::Italic => "I",
            Self::Strikethrough => "S̶",
            Self::Highlight => "==",
            Self::InlineCode => "</>",
            Self::BulletList => "• 목록",
            Self::NumberedList => "1. 번호",
            Self::TaskList => "☑ 할 일",
            Self::Quote => "> 인용",
            Self::CalloutNote => "[!NOTE]",
            Self::WikiLink => "[[노트]]",
            Self::ExternalLink => "↗ 링크",
            Self::AttachmentEmbed => "![[첨부]]",
            Self::CodeBlock => "{ } 코드",
            Self::Table => "⊞ 표",
            Self::HorizontalRule => "― 구분선",
        }
    }

    pub(crate) fn menu_label(self) -> &'static str {
        match self {
            Self::Heading1 => "H1  제목 1 (# )",
            Self::Heading2 => "H2  제목 2 (## )",
            Self::Heading3 => "H3  제목 3 (### )",
            Self::Bold => "B   굵게 (**텍스트**)",
            Self::Italic => "I   기울임 (*텍스트*)",
            Self::Strikethrough => "S̶   취소선 (~~텍스트~~)",
            Self::Highlight => "==  형광펜 강조 (==텍스트==)",
            Self::InlineCode => "</> 인라인 코드 (`코드`)",
            Self::BulletList => "•   글머리 목록 (- )",
            Self::NumberedList => "1.  번호 목록 (1. )",
            Self::TaskList => "☑   할 일 체크리스트 (- [ ] )",
            Self::Quote => ">   인용문 (> )",
            Self::CalloutNote => "[!] 콜아웃 블록 (> [!NOTE])",
            Self::WikiLink => "[[ ]] 내부 노트 위키링크",
            Self::ExternalLink => "↗   외부/상대 링크 ([이름](주소))",
            Self::AttachmentEmbed => "![[ ]] 이미지·PDF 첨부 삽입",
            Self::CodeBlock => "{ } 코드 블록 (```lang)",
            Self::Table => "⊞   표 삽입 (2열 Markdown 표)",
            Self::HorizontalRule => "―   구분선 (---)",
        }
    }

    pub(crate) fn tooltip(self) -> String {
        match self {
            Self::Bold => format!("굵게 ({})", crate::platform::shortcut_label("B")),
            Self::Italic => format!("기울임 ({})", crate::platform::shortcut_label("I")),
            Self::ExternalLink => format!("링크 삽입 ({})", crate::platform::shortcut_label("K")),
            _ => self.menu_label().to_owned(),
        }
    }
}

/// Renders the responsive Markdown formatting toolbar directly attached to the editor frame.
/// Never overflows or clips buttons on narrow windows (`700x520`) or split views.
pub(super) fn render_markdown_toolbar(
    ui: &mut egui::Ui,
    ime_composing: bool,
    find_open: &mut bool,
) -> Option<MarkdownTool> {
    let mut chosen = None;
    let avail = ui.available_width();
    let enabled = !ime_composing;
    let pal = surfaces(ui.ctx());

    egui::Frame::new()
        .fill(pal.toolbar)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        })
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width((avail - 16.0).max(40.0));
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            ui.spacing_mut().button_padding = egui::vec2(7.0, 3.0);

            ui.horizontal(|ui| {
                if avail >= 720.0 {
                    for tool in [
                        MarkdownTool::Heading1,
                        MarkdownTool::Heading2,
                        MarkdownTool::Heading3,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    toolbar_divider(ui);
                    for tool in [
                        MarkdownTool::Bold,
                        MarkdownTool::Italic,
                        MarkdownTool::Strikethrough,
                        MarkdownTool::Highlight,
                        MarkdownTool::InlineCode,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    toolbar_divider(ui);
                    for tool in [
                        MarkdownTool::BulletList,
                        MarkdownTool::TaskList,
                        MarkdownTool::Quote,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    toolbar_divider(ui);
                    for tool in [
                        MarkdownTool::WikiLink,
                        MarkdownTool::CodeBlock,
                        MarkdownTool::Table,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    overflow_menu(
                        ui,
                        "삽입 ▾",
                        enabled,
                        &[
                            MarkdownTool::NumberedList,
                            MarkdownTool::CalloutNote,
                            MarkdownTool::ExternalLink,
                            MarkdownTool::AttachmentEmbed,
                            MarkdownTool::HorizontalRule,
                        ],
                        &mut chosen,
                    );
                    find_toggle_button(ui, find_open, enabled);
                } else if avail >= 470.0 {
                    for tool in [MarkdownTool::Heading1, MarkdownTool::Heading2] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    toolbar_divider(ui);
                    for tool in [
                        MarkdownTool::Bold,
                        MarkdownTool::Italic,
                        MarkdownTool::Strikethrough,
                        MarkdownTool::InlineCode,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    toolbar_divider(ui);
                    for tool in [
                        MarkdownTool::BulletList,
                        MarkdownTool::TaskList,
                        MarkdownTool::WikiLink,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    overflow_menu(
                        ui,
                        "더보기 ▾",
                        enabled,
                        &[
                            MarkdownTool::Heading3,
                            MarkdownTool::Highlight,
                            MarkdownTool::NumberedList,
                            MarkdownTool::Quote,
                            MarkdownTool::CalloutNote,
                            MarkdownTool::ExternalLink,
                            MarkdownTool::AttachmentEmbed,
                            MarkdownTool::CodeBlock,
                            MarkdownTool::Table,
                            MarkdownTool::HorizontalRule,
                        ],
                        &mut chosen,
                    );
                    find_toggle_button(ui, find_open, enabled);
                } else {
                    for tool in [
                        MarkdownTool::Heading1,
                        MarkdownTool::Bold,
                        MarkdownTool::Italic,
                        MarkdownTool::InlineCode,
                        MarkdownTool::TaskList,
                    ] {
                        if tool_button(ui, tool, enabled) {
                            chosen = Some(tool);
                        }
                    }
                    overflow_menu(
                        ui,
                        "서식 ▾",
                        enabled,
                        &[
                            MarkdownTool::Heading2,
                            MarkdownTool::Heading3,
                            MarkdownTool::Strikethrough,
                            MarkdownTool::Highlight,
                            MarkdownTool::BulletList,
                            MarkdownTool::NumberedList,
                            MarkdownTool::Quote,
                            MarkdownTool::CalloutNote,
                            MarkdownTool::WikiLink,
                            MarkdownTool::ExternalLink,
                            MarkdownTool::AttachmentEmbed,
                            MarkdownTool::CodeBlock,
                            MarkdownTool::Table,
                            MarkdownTool::HorizontalRule,
                        ],
                        &mut chosen,
                    );
                    find_toggle_button(ui, find_open, enabled);
                }
            });
        });

    chosen
}

fn find_toggle_button(ui: &mut egui::Ui, find_open: &mut bool, enabled: bool) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui
            .add_enabled(
                enabled,
                Button::selectable(*find_open, RichText::new("찾기").size(12.0))
                    .min_size(egui::vec2(40.0, 26.0)),
            )
            .on_hover_text(format!(
                "본문 내 찾기 · 바꾸기 ({})",
                crate::platform::shortcut_label("H")
            ))
            .clicked()
        {
            *find_open = !*find_open;
        }
    });
}

fn toolbar_divider(ui: &mut egui::Ui) {
    let pal = surfaces(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(5.0, 18.0), egui::Sense::hover());
    let x = rect.center().x;
    ui.painter().line_segment(
        [
            egui::pos2(x, rect.top() + 2.0),
            egui::pos2(x, rect.bottom() - 2.0),
        ],
        Stroke::new(1.0, pal.border),
    );
}

fn tool_button(ui: &mut egui::Ui, tool: MarkdownTool, enabled: bool) -> bool {
    let pal = surfaces(ui.ctx());
    let mut label = RichText::new(tool.badge()).size(12.5);
    label = match tool {
        MarkdownTool::Heading1 | MarkdownTool::Heading2 | MarkdownTool::Heading3 => {
            label.strong().color(pal.accent)
        }
        MarkdownTool::Bold => label.strong().color(pal.text),
        MarkdownTool::Italic => label.italics().color(pal.text),
        MarkdownTool::Highlight => label.monospace().color(pal.syn_highlight_text),
        MarkdownTool::InlineCode | MarkdownTool::CodeBlock => label.monospace().color(pal.syn_code),
        MarkdownTool::WikiLink | MarkdownTool::ExternalLink => label.color(pal.syn_link),
        _ => label.color(pal.text),
    };
    ui.add_enabled(enabled, Button::new(label).min_size(egui::vec2(26.0, 26.0)))
        .on_hover_text(tool.tooltip())
        .clicked()
}

fn overflow_menu(
    ui: &mut egui::Ui,
    title: &str,
    enabled: bool,
    tools: &[MarkdownTool],
    chosen: &mut Option<MarkdownTool>,
) {
    let pal = surfaces(ui.ctx());
    ui.add_enabled_ui(enabled, |ui| {
        egui::containers::menu::MenuButton::from_button(
            Button::new(RichText::new(title).size(12.5).color(pal.muted))
                .min_size(egui::vec2(56.0, 26.0)),
        )
        .ui(ui, |ui| {
            ui.set_min_width(210.0);
            for &tool in tools {
                if ui
                    .button(RichText::new(tool.menu_label()).size(13.0))
                    .clicked()
                {
                    *chosen = Some(tool);
                    ui.close();
                }
            }
        });
    });
}

/// Applies `tool` to `draft` using the current `TextEdit` cursor/selection state,
/// updates `TextEditState` with the resulting selection, and returns `true` when modified.
pub(super) fn apply_tool_with_editor_state(
    ctx: &egui::Context,
    editor_id: Id,
    draft: &mut String,
    tool: MarkdownTool,
) -> bool {
    let char_len = draft.chars().count();
    let char_range = TextEdit::load_state(ctx, editor_id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| {
            let [a, b] = range.sorted_cursors();
            (a.index.0.min(char_len), b.index.0.min(char_len))
        })
        .unwrap_or((char_len, char_len));

    let (new_start, new_end) = apply_markdown_tool(draft, char_range, tool);

    let mut state = TextEdit::load_state(ctx, editor_id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(
        CCursor::new(new_start),
        CCursor::new(new_end),
    )));
    TextEdit::store_state(ctx, editor_id, state);
    ctx.memory_mut(|mem| mem.request_focus(editor_id));
    true
}

/// Pure character-indexed Markdown formatting transformation (unit-testable without a UI frame).
/// Returns the new `(anchor_char_idx, head_char_idx)` selection range.
pub(crate) fn apply_markdown_tool(
    draft: &mut String,
    char_range: (usize, usize),
    tool: MarkdownTool,
) -> (usize, usize) {
    let total_chars = draft.chars().count();
    let start_char = char_range.0.min(char_range.1).min(total_chars);
    let end_char = char_range.0.max(char_range.1).min(total_chars);
    let start_byte = char_to_byte(draft, start_char);
    let end_byte = char_to_byte(draft, end_char);

    match tool {
        MarkdownTool::Bold => wrap_inline(draft, start_byte, end_byte, "**", "**", "굵은 텍스트"),
        MarkdownTool::Italic => wrap_inline(draft, start_byte, end_byte, "*", "*", "기울임"),
        MarkdownTool::Strikethrough => {
            wrap_inline(draft, start_byte, end_byte, "~~", "~~", "취소선")
        }
        MarkdownTool::Highlight => wrap_inline(draft, start_byte, end_byte, "==", "==", "강조"),
        MarkdownTool::InlineCode => wrap_inline(draft, start_byte, end_byte, "`", "`", "코드"),
        MarkdownTool::WikiLink => wrap_inline(draft, start_byte, end_byte, "[[", "]]", "노트 이름"),
        MarkdownTool::AttachmentEmbed => {
            wrap_inline(draft, start_byte, end_byte, "![[", "]]", "첨부파일.png")
        }
        MarkdownTool::ExternalLink => {
            let selected = &draft[start_byte..end_byte];
            let label = if selected.is_empty() {
                "링크 제목".to_owned()
            } else {
                selected.to_owned()
            };
            let url = "https://";
            let replacement = format!("[{label}]({url})");
            draft.replace_range(start_byte..end_byte, &replacement);
            let url_start_byte = start_byte + 1 + label.len() + 2;
            let url_end_byte = url_start_byte + url.len();
            (
                byte_to_char(draft, url_start_byte),
                byte_to_char(draft, url_end_byte),
            )
        }
        MarkdownTool::Heading1 => toggle_heading_line(draft, start_byte, "# "),
        MarkdownTool::Heading2 => toggle_heading_line(draft, start_byte, "## "),
        MarkdownTool::Heading3 => toggle_heading_line(draft, start_byte, "### "),
        MarkdownTool::BulletList => prefix_selected_lines(draft, start_byte, end_byte, "- "),
        MarkdownTool::TaskList => prefix_selected_lines(draft, start_byte, end_byte, "- [ ] "),
        MarkdownTool::Quote => prefix_selected_lines(draft, start_byte, end_byte, "> "),
        MarkdownTool::NumberedList => number_selected_lines(draft, start_byte, end_byte),
        MarkdownTool::CodeBlock => insert_code_block(draft, start_byte, end_byte),
        MarkdownTool::CalloutNote => insert_block_snippet(
            draft,
            start_byte,
            end_byte,
            "> [!NOTE] 핵심 메모\n> 내용을 정리하세요.",
        ),
        MarkdownTool::Table => insert_block_snippet(
            draft,
            start_byte,
            end_byte,
            "| 항목 | 내용 |\n| --- | --- |\n| 핵심 1 | 설명을 입력하세요 |\n| 핵심 2 | 설명을 입력하세요 |",
        ),
        MarkdownTool::HorizontalRule => insert_block_snippet(draft, start_byte, end_byte, "---"),
    }
}

fn wrap_inline(
    draft: &mut String,
    start_byte: usize,
    end_byte: usize,
    before: &str,
    after: &str,
    placeholder: &str,
) -> (usize, usize) {
    // Toggle off if already wrapped right around selection.
    if start_byte >= before.len()
        && draft[..start_byte].ends_with(before)
        && draft[end_byte..].starts_with(after)
    {
        let outer_start = start_byte - before.len();
        let outer_end = end_byte + after.len();
        let inner = draft[start_byte..end_byte].to_owned();
        draft.replace_range(outer_start..outer_end, &inner);
        let new_start = byte_to_char(draft, outer_start);
        let new_end = byte_to_char(draft, outer_start + inner.len());
        return (new_start, new_end);
    }

    let selected = &draft[start_byte..end_byte];
    if selected.starts_with(before)
        && selected.ends_with(after)
        && selected.len() >= before.len() + after.len()
    {
        let inner = selected[before.len()..selected.len() - after.len()].to_owned();
        draft.replace_range(start_byte..end_byte, &inner);
        let new_start = byte_to_char(draft, start_byte);
        let new_end = byte_to_char(draft, start_byte + inner.len());
        return (new_start, new_end);
    }

    let body = if selected.is_empty() {
        placeholder.to_owned()
    } else {
        selected.to_owned()
    };
    let replacement = format!("{before}{body}{after}");
    draft.replace_range(start_byte..end_byte, &replacement);
    let inner_start = start_byte + before.len();
    let inner_end = inner_start + body.len();
    (
        byte_to_char(draft, inner_start),
        byte_to_char(draft, inner_end),
    )
}

fn toggle_heading_line(draft: &mut String, cursor_byte: usize, prefix: &str) -> (usize, usize) {
    let (line_start, line_end) = line_bounds_at(draft, cursor_byte);
    let line = &draft[line_start..line_end];
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let existing_prefix_len = if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        hashes + 1
    } else {
        0
    };

    let rest = line[existing_prefix_len..].to_owned();
    let new_line = if existing_prefix_len > 0 && &line[..existing_prefix_len] == prefix {
        rest
    } else {
        format!("{prefix}{rest}")
    };
    draft.replace_range(line_start..line_end, &new_line);
    let end_pos = byte_to_char(draft, line_start + new_line.len());
    (end_pos, end_pos)
}

fn prefix_selected_lines(
    draft: &mut String,
    start_byte: usize,
    end_byte: usize,
    prefix: &str,
) -> (usize, usize) {
    let (block_start, block_end) = expanded_line_range(draft, start_byte, end_byte);
    let block = &draft[block_start..block_end];
    let lines: Vec<&str> = block.split('\n').collect();
    let all_prefixed = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .all(|l| l.starts_with(prefix))
        && lines.iter().any(|l| l.starts_with(prefix));

    let transformed: Vec<String> = lines
        .into_iter()
        .map(|line| {
            if all_prefixed {
                line.strip_prefix(prefix).unwrap_or(line).to_owned()
            } else if prefix == "- [ ] "
                && let Some(rest) = line.strip_prefix("- ")
            {
                if rest.starts_with("[ ] ") || rest.starts_with("[x] ") || rest.starts_with("[X] ")
                {
                    line.to_owned()
                } else {
                    format!("- [ ] {rest}")
                }
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect();
    let joined = transformed.join("\n");
    draft.replace_range(block_start..block_end, &joined);
    let caret = byte_to_char(draft, block_start + joined.len());
    (caret, caret)
}

fn number_selected_lines(draft: &mut String, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let (block_start, block_end) = expanded_line_range(draft, start_byte, end_byte);
    let block = &draft[block_start..block_end];
    let transformed: Vec<String> = block
        .split('\n')
        .enumerate()
        .map(|(idx, line)| {
            let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
            let stripped = if digits > 0 && line[digits..].starts_with(". ") {
                &line[digits + 2..]
            } else {
                line.strip_prefix("- ").unwrap_or(line)
            };
            format!("{}. {stripped}", idx + 1)
        })
        .collect();
    let joined = transformed.join("\n");
    draft.replace_range(block_start..block_end, &joined);
    let caret = byte_to_char(draft, block_start + joined.len());
    (caret, caret)
}

fn insert_code_block(draft: &mut String, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let selected = &draft[start_byte..end_byte];
    let inner = if selected.is_empty() {
        "코드를 입력하세요"
    } else {
        selected.trim_end_matches('\n')
    };
    let lead = if start_byte > 0 && !draft[..start_byte].ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let trail = if end_byte < draft.len() && !draft[end_byte..].starts_with('\n') {
        "\n"
    } else {
        ""
    };
    let snippet = format!("{lead}```rust\n{inner}\n```{trail}");
    let body_offset = lead.len() + "```rust\n".len();
    let body_len = inner.len();
    draft.replace_range(start_byte..end_byte, &snippet);
    let s = start_byte + body_offset;
    (byte_to_char(draft, s), byte_to_char(draft, s + body_len))
}

fn insert_block_snippet(
    draft: &mut String,
    start_byte: usize,
    end_byte: usize,
    block: &str,
) -> (usize, usize) {
    let lead = if start_byte == 0 || draft[..start_byte].ends_with("\n\n") {
        ""
    } else if draft[..start_byte].ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let trail = if end_byte >= draft.len() {
        "\n\n"
    } else if draft[end_byte..].starts_with("\n\n") {
        ""
    } else if draft[end_byte..].starts_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let replacement = format!("{lead}{block}{trail}");
    draft.replace_range(start_byte..end_byte, &replacement);
    let caret = byte_to_char(draft, start_byte + replacement.len());
    (caret, caret)
}

fn line_bounds_at(text: &str, byte_idx: usize) -> (usize, usize) {
    let clamped = byte_idx.min(text.len());
    let start = text[..clamped].rfind('\n').map_or(0, |pos| pos + 1);
    let end = text[clamped..]
        .find('\n')
        .map_or(text.len(), |rel| clamped + rel);
    (start, end)
}

fn expanded_line_range(text: &str, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let (line_start, _) = line_bounds_at(text, start_byte);
    let adjusted_end = if end_byte > start_byte && text[..end_byte].ends_with('\n') {
        end_byte - 1
    } else {
        end_byte
    };
    let (_, line_end) = line_bounds_at(text, adjusted_end);
    (line_start, line_end)
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(byte_idx, _)| byte_idx)
}

fn byte_to_char(text: &str, byte_idx: usize) -> usize {
    text[..byte_idx.min(text.len())].chars().count()
}
