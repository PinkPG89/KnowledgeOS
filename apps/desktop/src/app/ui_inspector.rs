use eframe::egui::{
    self, Button, Color32, CornerRadius, Id, Label, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, TextEdit,
};

use crate::{
    api::{InkDocumentView, LinkTargetKind, normalize_new_note_path},
    workspace::Job,
};

use super::{
    InspectorTab, Pending, Workspace, error_message,
    markdown_view::{render_link_chip, summarize_live_markdown},
    session::ViewMode,
    syntax_highlight::highlight_markdown_editor_job,
    theme::{banner_frame, field, panel_frame, primary, surfaces},
};

impl Workspace {
    pub(super) fn inspector_panel(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        wide_inspector: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let tab = self.inspector_tab?;
        let mut action = None;

        if tab == InspectorTab::Objects && !self.objects_loaded_once && !busy {
            self.objects_loaded_once = true;
            action = Some((Job::ListObjects, Pending::Objects));
        }

        let pal = surfaces(ui.ctx());
        if wide_inspector {
            egui::Panel::right("workspace-inspector")
                .resizable(true)
                .default_size(288.0)
                .size_range(244.0..=368.0)
                .frame(panel_frame(pal.sidebar, 14))
                .show(ui, |ui| {
                    if let Some(panel_action) =
                        self.render_inspector_contents(ui, tab, busy, 520.0, ime_composing)
                    {
                        action = Some(panel_action);
                    }
                });
        } else {
            egui::Panel::top("workspace-inspector-compact")
                .frame(panel_frame(pal.sidebar, 14))
                .show(ui, |ui| {
                    if let Some(panel_action) =
                        self.render_inspector_contents(ui, tab, busy, 188.0, ime_composing)
                    {
                        action = Some(panel_action);
                    }
                });
        }

        action
    }

    fn render_inspector_contents(
        &mut self,
        ui: &mut egui::Ui,
        tab: InspectorTab,
        busy: bool,
        max_scroll_height: f32,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut close_panel = false;
        let mut next_tab = tab;

        let pal = surfaces(ui.ctx());
        ui.horizontal(|ui| {
            for (candidate, label) in [
                (InspectorTab::Outline, "목차 · 연결"),
                (InspectorTab::AiDraft, "AI 초안"),
                (InspectorTab::Objects, "필기 객체"),
            ] {
                if ui
                    .add(
                        Button::selectable(tab == candidate, RichText::new(label).size(12.5))
                            .min_size(egui::vec2(0.0, 28.0)),
                    )
                    .clicked()
                {
                    next_tab = candidate;
                }
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(Button::new(
                        RichText::new("닫기").size(12.0).color(pal.muted),
                    ))
                    .on_hover_text("보조 패널 닫기")
                    .clicked()
                {
                    close_panel = true;
                }
            });
        });

        if close_panel {
            self.inspector_tab = None;
            return None;
        }
        if next_tab != tab {
            self.inspector_tab = Some(next_tab);
            if next_tab == InspectorTab::Objects && !self.objects_loaded_once && !busy {
                self.objects_loaded_once = true;
                return Some((Job::ListObjects, Pending::Objects));
            }
        }

        ui.separator();
        ui.add_space(4.0);

        ScrollArea::vertical()
            .id_salt(("inspector-scroll", next_tab as u8))
            .max_height(max_scroll_height)
            .show(ui, |ui| match next_tab {
                InspectorTab::Outline => self.render_outline_tab(ui, busy),
                InspectorTab::AiDraft => self.render_ai_draft_tab(ui, busy, ime_composing),
                InspectorTab::Objects => self.render_objects_tab(ui, busy),
            })
            .inner
    }

    fn render_outline_tab(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let pal = surfaces(ui.ctx());
        let Some(session) = &mut self.document else {
            ui.label(RichText::new("열려 있는 Markdown 문서가 없습니다.").color(pal.muted));
            return None;
        };

        let meta_tags: &[String] = session.metadata.as_ref().map_or(&[], |m| m.tags.as_slice());
        let summary = summarize_live_markdown(&session.draft, meta_tags);

        let mut jump_anchor: Option<String> = None;
        let mut clicked_tag: Option<String> = None;
        let mut clicked_link = None;
        let mut clicked_backlink: Option<String> = None;

        ui.label(
            RichText::new(format!("문서 목차 · {}개 섹션", summary.headings.len()))
                .size(13.0)
                .strong()
                .color(pal.muted),
        );
        ui.add_space(4.0);

        if summary.headings.is_empty() {
            ui.label(
                RichText::new("제목(`# `, `## `)을 작성하면 목차가 실시간으로 표시됩니다.")
                    .size(12.5)
                    .color(pal.muted),
            );
        } else {
            for heading in &summary.headings {
                let indent = f32::from(heading.level.saturating_sub(1).min(4)) * 11.0;
                let is_active = session
                    .active_anchor
                    .as_deref()
                    .is_some_and(|a| super::markdown_view::anchor_matches(&heading.text, a));
                ui.horizontal(|ui| {
                    if indent > 0.0 {
                        ui.add_space(indent);
                    }
                    let prefix = match heading.level {
                        1 => "H1",
                        2 => "H2",
                        3 => "H3",
                        _ => "·",
                    };
                    ui.label(
                        RichText::new(prefix)
                            .monospace()
                            .size(11.0)
                            .color(pal.muted),
                    );
                    let btn_text = RichText::new(&heading.text).size(13.0).color(if is_active {
                        pal.accent
                    } else {
                        pal.text
                    });
                    if ui
                        .add(
                            Button::selectable(is_active, btn_text)
                                .min_size(egui::vec2((ui.available_width() - 2.0).max(40.0), 25.0))
                                .truncate(),
                        )
                        .on_hover_text(format!("{} ({}행)", heading.text, heading.line))
                        .clicked()
                    {
                        jump_anchor = Some(heading.anchor.clone());
                    }
                });
            }
        }

        if !summary.tags.is_empty() {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("태그 · {}개", summary.tags.len()))
                    .size(13.0)
                    .strong()
                    .color(pal.muted),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for tag in &summary.tags {
                    if ui
                        .add_enabled(
                            !busy,
                            Button::new(
                                RichText::new(format!("#{tag}"))
                                    .size(12.0)
                                    .color(pal.syn_tag),
                            )
                            .fill(pal.syn_tag_bg)
                            .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        clicked_tag = Some(tag.clone());
                    }
                }
            });
        }

        if let Some(meta) = &session.metadata {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("연결 및 첨부 · {}건", meta.links.len()))
                    .size(13.0)
                    .strong()
                    .color(pal.muted),
            );
            if meta.links.is_empty() {
                ui.label(
                    RichText::new("연결된 문서나 첨부가 없습니다.")
                        .size(12.0)
                        .color(pal.muted),
                );
            } else {
                ui.horizontal_wrapped(|ui| {
                    for link in &meta.links {
                        if render_link_chip(ui, link, busy) {
                            clicked_link = Some(link.clone());
                        }
                    }
                });
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("백링크 · {}건", meta.backlinks.len()))
                    .size(13.0)
                    .strong()
                    .color(pal.muted),
            );
            if meta.backlinks.is_empty() {
                ui.label(
                    RichText::new("참조하는 노트가 없습니다.")
                        .size(12.0)
                        .color(pal.muted),
                );
            } else {
                for backlink in &meta.backlinks {
                    if ui
                        .add_enabled(
                            !busy,
                            Button::new(
                                RichText::new(format!("{} ({})", backlink.title, backlink.path))
                                    .size(12.5)
                                    .color(pal.accent),
                            )
                            .truncate(),
                        )
                        .clicked()
                    {
                        clicked_backlink = Some(backlink.path.clone());
                    }
                }
            }
        }

        if let Some(anchor) = jump_anchor {
            session.active_anchor = Some(anchor);
            session.scroll_to_anchor = true;
            if session.mode == ViewMode::Edit {
                session.mode = ViewMode::Split;
            }
            return None;
        }
        if let Some(tag) = clicked_tag {
            self.query = tag.clone();
            return Some((Job::Search(tag.clone()), Pending::Search(tag)));
        }
        if let Some(link) = clicked_link {
            return self.activate_link(&link);
        }
        if let Some(path) = clicked_backlink {
            return self.open_target(path, LinkTargetKind::Note, None);
        }
        None
    }

    fn render_ai_draft_tab(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut action = None;
        let pal = surfaces(ui.ctx());
        ui.label(
            RichText::new("허용된 Vault 범위의 노트와 필기를 근거로 인용 초안을 구성합니다.")
                .size(12.5)
                .color(pal.muted),
        );
        ui.add_space(6.0);

        let query_id = Id::unique("desktop-ai-query");
        let resp = ui.add_enabled(
            !busy,
            field(ui.ctx(), &mut self.ai_query)
                .id(query_id)
                .desired_width(ui.available_width())
                .hint_text("근거를 찾을 주제나 키워드"),
        );
        let enter =
            resp.lost_focus() && !ime_composing && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(4.0);
        let can_generate = !busy && !self.ai_query.trim().is_empty();
        if ui
            .add_enabled(
                can_generate,
                primary(ui.ctx(), "근거 초안 만들기", ui.available_width()),
            )
            .clicked()
            || (enter && can_generate)
        {
            self.ai_error = None;
            action = Some((
                Job::GenerateAiDraft {
                    query: self.ai_query.trim().to_owned(),
                },
                Pending::AiDraft,
            ));
        }

        if let Some(err) = &self.ai_error {
            ui.add_space(4.0);
            ui.colored_label(pal.error, RichText::new(err).size(12.5));
        }

        let mut open_cited_note: Option<String> = None;
        let mut open_cited_object: Option<String> = None;

        if let Some(draft) = &self.ai_draft {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("인용 원본 · {}건", draft.citations.len()))
                    .size(13.0)
                    .strong()
                    .color(pal.accent),
            );
            if draft.citations.is_empty() {
                ui.label(
                    RichText::new("일치하는 원본 문서를 찾지 못했습니다.")
                        .size(12.0)
                        .color(pal.muted),
                );
            } else {
                for citation in &draft.citations {
                    banner_frame(pal.banner, pal.border).show(ui, |ui| {
                        if let Some(path) = &citation.path {
                            if ui
                                .add_enabled(
                                    !busy,
                                    Button::new(
                                        RichText::new(format!("↗ {} ({path})", citation.title))
                                            .size(12.5)
                                            .color(pal.syn_link),
                                    )
                                    .truncate(),
                                )
                                .clicked()
                            {
                                open_cited_note = Some(path.clone());
                            }
                        } else if let Some(obj_id) = &citation.object_id
                            && ui
                                .add_enabled(
                                    !busy,
                                    Button::new(
                                        RichText::new(format!("필기: {}", citation.title))
                                            .size(12.5)
                                            .color(pal.accent),
                                    ),
                                )
                                .clicked()
                        {
                            open_cited_object = Some(obj_id.clone());
                        }
                        if !citation.snippet.is_empty() {
                            ui.add(
                                Label::new(
                                    RichText::new(&citation.snippet).size(11.5).color(pal.muted),
                                )
                                .wrap(),
                            );
                        }
                    });
                }
            }

            ui.add_space(8.0);
            ui.label(
                RichText::new("초안 본문 (키워드 강조)")
                    .size(12.5)
                    .color(pal.muted),
            );
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
                let job = highlight_markdown_editor_job(text.as_str(), wrap_width, pal);
                ui.fonts_mut(|f| f.layout_job(job))
            };
            egui::Frame::new()
                .fill(pal.editor)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut self.ai_draft_body)
                            .frame(egui::Frame::NONE)
                            .desired_rows(7)
                            .desired_width(f32::INFINITY)
                            .interactive(self.can_edit && !busy)
                            .layouter(&mut layouter),
                    );
                });

            if self.can_edit {
                ui.add_space(6.0);
                ui.label(RichText::new("채택 저장 경로").size(12.5).color(pal.muted));
                ui.add_enabled(
                    !busy,
                    field(ui.ctx(), &mut self.ai_target_path)
                        .desired_width(ui.available_width())
                        .hint_text("예: 정리 초안.md"),
                );
                ui.add_space(4.0);
                let ready = !busy
                    && !self.ai_target_path.trim().is_empty()
                    && !self.ai_draft_body.trim().is_empty();
                if ui
                    .add_enabled(
                        ready,
                        Button::new(RichText::new("노트로 채택 및 열기").color(pal.accent)),
                    )
                    .clicked()
                {
                    let raw_target = self.ai_target_path.trim();
                    let resolved = if raw_target.contains('/') {
                        if raw_target.ends_with(".md") {
                            Ok(raw_target.to_owned())
                        } else {
                            Ok(format!("{raw_target}.md"))
                        }
                    } else {
                        normalize_new_note_path(&self.directory.path, raw_target)
                    };
                    match resolved {
                        Ok(path) => {
                            let citations: Vec<String> = draft
                                .citations
                                .iter()
                                .filter_map(|c| c.path.clone())
                                .collect();
                            self.ai_error = None;
                            action = Some((
                                Job::AcceptAiDraft {
                                    path,
                                    content: self.ai_draft_body.clone(),
                                    citations,
                                    directory: self.directory.path.clone(),
                                },
                                Pending::AiDraft,
                            ));
                        }
                        Err(err) => {
                            self.ai_error = Some(error_message(&err, true, Some(&Pending::Create)));
                        }
                    }
                }
            }
        }

        if let Some(path) = open_cited_note {
            return Some((Job::Open { path, anchor: None }, Pending::Load));
        }
        if let Some(object_id) = open_cited_object {
            self.inspector_tab = Some(InspectorTab::Objects);
            return Some((Job::GetObject { object_id }, Pending::Objects));
        }
        action
    }

    fn render_objects_tab(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let pal = surfaces(ui.ctx());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("S펜 필기 · 객체 ({}건)", self.objects_list.len()))
                    .size(13.0)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, Button::new("새로고침")).clicked() {
                    self.objects_error = None;
                    self.objects_loaded_once = true;
                    action = Some((Job::ListObjects, Pending::Objects));
                }
            });
        });

        if let Some(err) = &self.objects_error {
            ui.add_space(4.0);
            ui.colored_label(pal.error, RichText::new(err).size(12.5));
        }

        ui.add_space(6.0);
        if self.objects_list.is_empty() {
            ui.label(
                RichText::new("저장된 필기 Knowledge Object가 없습니다. Galaxy 앱에서 게시하거나 동기화하면 이곳에서 원본 스트로크를 열람합니다.")
                    .size(12.5)
                    .color(pal.muted),
            );
        } else {
            let selected_id = self
                .selected_object
                .as_ref()
                .map(|d| d.object.object_id.as_str());
            for item in &self.objects_list {
                let is_sel = selected_id == Some(item.object_id.as_str());
                let label = format!("{}  (rev {})", item.title, item.revision);
                if ui
                    .add_enabled(
                        !busy,
                        Button::selectable(is_sel, RichText::new(&label).size(13.0))
                            .min_size(egui::vec2(ui.available_width(), 28.0))
                            .truncate(),
                    )
                    .on_hover_text(format!(
                        "{} · {} bytes",
                        item.object_id, item.original_size_bytes
                    ))
                    .clicked()
                {
                    action = Some((
                        Job::GetObject {
                            object_id: item.object_id.clone(),
                        },
                        Pending::Objects,
                    ));
                }
            }
        }

        if let Some(detail) = &self.selected_object {
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            banner_frame(pal.list, pal.border).show(ui, |ui| {
                ui.label(
                    RichText::new(&detail.object.title)
                        .size(14.5)
                        .strong()
                        .color(pal.accent),
                );
                let short_manifest: String = detail.object.manifest_hash.chars().take(21).collect();
                ui.label(
                    RichText::new(format!(
                        "rev {} · {} bytes · {short_manifest}…",
                        detail.object.revision, detail.object.original_size_bytes
                    ))
                    .monospace()
                    .size(11.5)
                    .color(pal.muted),
                );
                if !detail.object.tags.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for tag in &detail.object.tags {
                            ui.label(
                                RichText::new(format!("#{tag}"))
                                    .size(11.5)
                                    .color(pal.syn_tag)
                                    .background_color(pal.syn_tag_bg),
                            );
                        }
                    });
                }
                if let Some(ink) = &detail.ink_document {
                    ui.add_space(6.0);
                    paint_ink_canvas(ui, ink);
                }
            });
        }

        action
    }
}

fn paint_ink_canvas(ui: &mut egui::Ui, ink: &InkDocumentView) {
    let pal = surfaces(ui.ctx());
    let canvas_w = ink.canvas.width_um.max(1.0);
    let canvas_h = ink.canvas.height_um.max(1.0);
    let avail_w = ui.available_width().max(120.0);
    let aspect = (canvas_h / canvas_w).clamp(0.35, 1.4);
    let draw_h = (avail_w * aspect).min(210.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(avail_w, draw_h), Sense::hover());

    let bg = parse_hex_color(&ink.canvas.background).unwrap_or(pal.code);
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        CornerRadius::same(6),
        bg,
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );

    let pad = 8.0;
    let inner = rect.shrink(pad);
    let scale = (inner.width() / canvas_w).min(inner.height() / canvas_h);
    let offset_x = inner.left() + (inner.width() - canvas_w * scale) * 0.5;
    let offset_y = inner.top() + (inner.height() - canvas_h * scale) * 0.5;
    let map_pt = |x: f32, y: f32| -> Pos2 { Pos2::new(offset_x + x * scale, offset_y + y * scale) };

    for layer in ink.layers.iter().filter(|l| l.visible) {
        for stroke in &layer.strokes {
            let base_color = parse_hex_color(&stroke.brush.color).unwrap_or(pal.accent);
            let color = if stroke.tool == "highlighter" {
                Color32::from_rgba_unmultiplied(base_color.r(), base_color.g(), base_color.b(), 120)
            } else {
                base_color
            };
            let width = (stroke.brush.size_um * scale).clamp(1.4, 14.0);
            if stroke.samples.len() == 1 {
                let s = &stroke.samples[0];
                painter.circle_filled(map_pt(s.x_um, s.y_um), width * 0.5, color);
            } else if stroke.samples.len() > 1 {
                let pts: Vec<Pos2> = stroke
                    .samples
                    .iter()
                    .map(|s| map_pt(s.x_um, s.y_um))
                    .collect();
                for pair in pts.windows(2) {
                    if Rect::everything_right_of(0.0).contains(pair[0]) {
                        painter.line_segment([pair[0], pair[1]], Stroke::new(width, color));
                    }
                }
            }
        }
    }
}

fn parse_hex_color(raw: &str) -> Option<Color32> {
    let hex = raw.trim().strip_prefix('#')?;
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some(Color32::from_rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some(Color32::from_rgba_unmultiplied(r, g, b, a))
        }
        _ => None,
    }
}
