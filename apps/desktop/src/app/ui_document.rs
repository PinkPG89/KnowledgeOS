use eframe::egui::{
    self, Button, CornerRadius, Id, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit,
};

use crate::{
    api::{LinkTargetKind, ResolvedLink, normalize_new_note_path},
    attachments::AttachmentCache,
    drafts::DraftStore,
    workspace::{Job, name},
};

use super::{
    InspectorTab, Pending, Workspace,
    attachment_viewer::render_attachment_preview,
    editor_assist::{EditorFindState, render_find_replace_bar, render_wikilink_autocomplete_bar},
    error_message,
    markdown_toolbar::{MarkdownTool, apply_tool_with_editor_state, render_markdown_toolbar},
    markdown_view::{
        MarkdownInteractions, MarkdownRenderContext, reader_parts_with_offset, render_link_chip,
        render_markdown_body, render_properties_card, summarize_live_markdown,
        toggle_task_line_in_draft,
    },
    session::{DraftBackupState, SaveState, ViewMode},
    syntax_highlight::highlight_markdown_editor_job,
    theme::{CONTROL, READ_MAX_WIDTH, banner_frame, panel_frame, segmented_frame, surfaces},
};

impl Workspace {
    pub(super) fn document_pane(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
        drafts: Option<&DraftStore>,
        attachments: Option<&AttachmentCache>,
    ) -> Option<(Job, Pending)> {
        let mut action = None;
        let can_edit = self.can_edit;
        let mut should_save = false;
        let mut should_discard_recovered = false;
        let mut should_discard_and_reload = false;
        let mut draft_changed = false;
        let mut chosen_candidate: Option<(String, LinkTargetKind, Option<String>)> = None;
        let mut close_disambiguation = false;
        let mut close_attachment = false;
        let mut open_attachment_external = false;
        let mut clicked_backlink: Option<(String, Option<String>)> = None;
        let mut move_action: Option<(String, String)> = None;
        let mut duplicate_action: Option<(String, String)> = None;
        let mut trash_action: Option<String> = None;
        let mut md_interactions = MarkdownInteractions::default();

        let pal = surfaces(ui.ctx());
        egui::CentralPanel::default()
            .frame(panel_frame(pal.canvas, 22))
            .show(ui, |ui| {
                let Some(session) = &mut self.document else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.28);
                        ui.label(RichText::new("문서 열기").size(24.0).strong());
                        let hint = if can_edit {
                            "목록에서 Markdown 문서를 선택하거나 `+ 새 노트`로 새 문서를 만드세요."
                        } else {
                            "목록에서 Markdown 문서를 선택하세요."
                        };
                        ui.label(RichText::new(hint).color(pal.muted));
                    });
                    return;
                };

                // Header bar: path caption on the left, mode switches + Outline + Save + More on the right.
                ui.horizontal(|ui| {
                    let path = &session.document.path;
                    let allowed = session.can_save(can_edit, busy, ime_composing);
                    let caption = match &session.active_anchor {
                        Some(anchor) => format!("{path}  #{anchor}"),
                        None => path.clone(),
                    };
                    let reserved = if can_edit { 338.0 } else { 98.0 };
                    super::theme::leading_label(
                        ui,
                        (ui.available_width() - reserved).max(36.0),
                        RichText::new(&caption).color(pal.muted),
                    )
                    .on_hover_text(&caption);

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("•••", |ui| {
                            if ui.button("Markdown 복사").clicked() {
                                ui.ctx().copy_text(session.draft.clone());
                                ui.close();
                            }
                            if can_edit
                                && session.recovered_draft.is_none()
                                && ui
                                    .button(format!(
                                        "본문 찾기 · 바꾸기 ({})",
                                        crate::platform::shortcut_label("H")
                                    ))
                                    .clicked()
                            {
                                if session.mode == ViewMode::Read {
                                    session.mode = ViewMode::Edit;
                                }
                                self.find_replace.open = true;
                                self.find_replace.focus_query = true;
                                ui.close();
                            }
                            if can_edit {
                                if ui
                                    .add_enabled(!busy, Button::new("사본 만들기…"))
                                    .clicked()
                                {
                                    let stem = name(&session.document.path).trim_end_matches(".md");
                                    self.duplicating_note = true;
                                    self.moving_note = false;
                                    self.create_error = None;
                                    self.duplicate_target_path = format!("{stem} 사본");
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(!busy, Button::new("이동 및 이름 변경…"))
                                    .clicked()
                                {
                                    self.moving_note = true;
                                    self.duplicating_note = false;
                                    self.move_target_path = session.document.path.clone();
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(
                                        !busy,
                                        Button::new(RichText::new("휴지통으로 이동").color(pal.error)),
                                    )
                                    .clicked()
                                {
                                    trash_action = Some(session.document.path.clone());
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text("노트 작업");

                        if can_edit {
                            let saving = session.save_state == SaveState::Saving;
                            if ui
                                .add_enabled(
                                    allowed,
                                    Button::new(if saving { "저장 중" } else { "저장" })
                                        .min_size(egui::vec2(54.0, CONTROL)),
                                )
                                .on_hover_text(crate::platform::shortcut_label("S"))
                                .clicked()
                            {
                                should_save = true;
                            }
                        }

                        let outline_open = self.inspector_tab == Some(InspectorTab::Outline);
                        if ui
                            .add(Button::selectable(outline_open, "목차"))
                            .on_hover_text("문서 제목 목차 및 연결·백링크 패널")
                            .clicked()
                        {
                            self.inspector_tab = if outline_open {
                                None
                            } else {
                                Some(InspectorTab::Outline)
                            };
                        }

                        if can_edit {
                            ui.separator();
                            let can_switch = session.recovered_draft.is_none();
                            let toggle_tip = format!(
                                "보기 방식 전환 ({})",
                                crate::platform::shortcut_label("E")
                            );
                            segmented_frame(ui.ctx()).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                ui.spacing_mut().interact_size.y = 24.0;
                                if ui
                                    .add_enabled(
                                        can_switch,
                                        Button::selectable(
                                            session.mode == ViewMode::Split,
                                            RichText::new("분할").size(12.5),
                                        )
                                        .min_size(egui::vec2(40.0, 24.0)),
                                    )
                                    .on_hover_text(format!(
                                        "편집 + 실시간 미리보기 · {toggle_tip}"
                                    ))
                                    .clicked()
                                {
                                    session.mode = ViewMode::Split;
                                    self.focus_editor = true;
                                }
                                if ui
                                    .add_enabled(
                                        can_switch,
                                        Button::selectable(
                                            session.mode == ViewMode::Edit,
                                            RichText::new("편집").size(12.5),
                                        )
                                        .min_size(egui::vec2(40.0, 24.0)),
                                    )
                                    .on_hover_text(&toggle_tip)
                                    .clicked()
                                {
                                    session.mode = ViewMode::Edit;
                                    self.focus_editor = true;
                                }
                                if ui
                                    .add(
                                        Button::selectable(
                                            session.mode == ViewMode::Read,
                                            RichText::new("열람").size(12.5),
                                        )
                                        .min_size(egui::vec2(40.0, 24.0)),
                                    )
                                    .on_hover_text(&toggle_tip)
                                    .clicked()
                                {
                                    session.mode = ViewMode::Read;
                                }
                            });
                        }
                    });
                });

                if self.duplicating_note && can_edit {
                    ui.add_space(6.0);
                    banner_frame(pal.banner, pal.border).show(ui, |ui| {
                        ui.label(
                            RichText::new("현재 폴더에 노트 사본 만들기 (현재 편집 초안 포함)")
                                .size(12.5)
                                .color(pal.muted),
                        );
                        ui.horizontal(|ui| {
                            ui.add_enabled(
                                !busy,
                                super::theme::field(ui.ctx(), &mut self.duplicate_target_path)
                                    .desired_width((ui.available_width() - 154.0).max(80.0))
                                    .hint_text("사본 이름"),
                            );
                            if ui
                                .add_enabled(
                                    !busy && !self.duplicate_target_path.trim().is_empty(),
                                    Button::new("사본 생성"),
                                )
                                .clicked()
                            {
                                match normalize_new_note_path(
                                    &self.directory.path,
                                    &self.duplicate_target_path,
                                ) {
                                    Ok(new_path) => {
                                        duplicate_action =
                                            Some((new_path, session.draft.clone()));
                                    }
                                    Err(err) => {
                                        self.create_error = Some(error_message(
                                            &err,
                                            true,
                                            Some(&Pending::Create),
                                        ));
                                    }
                                }
                            }
                            if ui.button("취소").clicked() {
                                self.duplicating_note = false;
                                self.create_error = None;
                            }
                        });
                        if let Some(err) = &self.create_error {
                            ui.colored_label(pal.error, RichText::new(err).size(12.0));
                        }
                    });
                }

                if self.moving_note && can_edit {
                    ui.add_space(6.0);
                    banner_frame(pal.banner, pal.border).show(ui, |ui| {
                        ui.label(
                            RichText::new("노트 이동·이름 변경 (허용 범위 내 링크 자동 갱신)")
                                .size(12.5)
                                .color(pal.muted),
                        );
                        ui.horizontal(|ui| {
                            ui.add_enabled(
                                !busy,
                                super::theme::field(ui.ctx(), &mut self.move_target_path)
                                    .desired_width((ui.available_width() - 154.0).max(80.0)),
                            );
                            if ui
                                .add_enabled(
                                    !busy && !self.move_target_path.trim().is_empty(),
                                    Button::new("이동 실행"),
                                )
                                .clicked()
                            {
                                move_action = Some((
                                    session.document.path.clone(),
                                    self.move_target_path.trim().to_owned(),
                                ));
                            }
                            if ui.button("취소").clicked() {
                                self.moving_note = false;
                            }
                        });
                    });
                }

                let metadata_tags: &[String] = session
                    .metadata
                    .as_ref()
                    .map_or(&[], |meta| meta.tags.as_slice());
                let live_summary = summarize_live_markdown(&session.draft, metadata_tags);

                if can_edit {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        let (status_text, status_color) = match session.save_state {
                            SaveState::Clean => ("● 저장됨", pal.accent),
                            SaveState::Dirty => ("● 저장되지 않은 변경", pal.warning),
                            SaveState::Saving => ("● 저장 중…", pal.muted),
                            SaveState::Conflict => ("● 외부 변경 충돌", pal.error),
                            SaveState::Error => ("● 저장 실패", pal.error),
                        };
                        ui.label(RichText::new(status_text).size(12.5).color(status_color))
                            .on_hover_text(&session.document.hash);
                        if ime_composing {
                            ui.label(
                                RichText::new("· 한글 입력 조합 중")
                                    .size(12.5)
                                    .color(pal.muted),
                            );
                        } else {
                            let backup_text = match session.backup_state {
                                DraftBackupState::Idle => None,
                                DraftBackupState::Pending => Some("· 로컬 초안 저장 대기"),
                                DraftBackupState::Saved => Some("· 로컬 초안 보관됨"),
                                DraftBackupState::Error => Some("· 로컬 초안 저장 실패"),
                            };
                            if let Some(backup_text) = backup_text {
                                ui.label(RichText::new(backup_text).size(12.5).color(pal.muted));
                            }
                        }
                        if live_summary.tasks_total > 0 {
                            let all_done = live_summary.tasks_done == live_summary.tasks_total;
                            ui.label(
                                RichText::new(format!(
                                    "· ☑ 할 일 {}/{}",
                                    live_summary.tasks_done, live_summary.tasks_total
                                ))
                                .size(12.5)
                                .color(if all_done { pal.accent } else { pal.warning }),
                            );
                        }
                    });
                }

                if let Some(notice) = &self.link_notice {
                    ui.add_space(6.0);
                    banner_frame(pal.banner, pal.warning).show(ui, |ui| {
                        ui.label(RichText::new(notice).size(13.0).color(pal.warning));
                    });
                }

                if let Some(disambiguation) = &self.disambiguation {
                    ui.add_space(8.0);
                    banner_frame(pal.banner, pal.warning).show(ui, |ui| {
                        let kind_label = match disambiguation.target_kind {
                            LinkTargetKind::Note => "노트",
                            LinkTargetKind::Attachment => "첨부파일",
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "동명 {kind_label} 선택 · '{}' ({}개)",
                                    disambiguation.label,
                                    disambiguation.candidates.len()
                                ))
                                .strong()
                                .color(pal.warning),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("닫기").clicked() {
                                    close_disambiguation = true;
                                }
                            });
                        });
                        if let Some(anchor) = &disambiguation.anchor {
                            ui.label(
                                RichText::new(format!("열고 이동할 제목 앵커: #{anchor}"))
                                    .size(12.5)
                                    .color(pal.muted),
                            );
                        }
                        ui.add_space(4.0);
                        for candidate in &disambiguation.candidates {
                            if ui
                                .add_enabled(
                                    !busy,
                                    Button::new(RichText::new(candidate).color(pal.accent))
                                        .min_size(egui::vec2(ui.available_width(), 26.0)),
                                )
                                .clicked()
                            {
                                chosen_candidate = Some((
                                    candidate.clone(),
                                    disambiguation.target_kind,
                                    disambiguation.anchor.clone(),
                                ));
                            }
                        }
                    });
                }

                if let Some(preview) = &self.active_attachment {
                    let viewer_action = render_attachment_preview(ui, preview);
                    close_attachment = viewer_action.close;
                    open_attachment_external = viewer_action.open_external;
                }

                if session.recovered_draft.is_some() {
                    ui.add_space(8.0);
                    let conflict = session.recovery_conflict;
                    banner_frame(
                        if conflict {
                            pal.conflict_bg
                        } else {
                            pal.banner
                        },
                        if conflict { pal.error } else { pal.warning },
                    )
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(if conflict {
                                "서버 변경과 충돌하는 로컬 초안이 있습니다."
                            } else {
                                "저장하지 않은 로컬 초안이 있습니다."
                            })
                            .strong()
                            .color(if conflict { pal.error } else { pal.warning }),
                        );
                        ui.label(
                            RichText::new(if conflict {
                                "디스크 원본을 보존했습니다. 초안을 자동 적용하지 않았습니다. 내용을 확인한 뒤 열거나 폐기하세요."
                            } else {
                                "앱을 다시 열어 이전 초안을 찾았습니다. 이어서 작성하거나 폐기할 수 있습니다."
                            })
                            .size(13.0)
                            .color(pal.text),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let resume_label = if conflict {
                                "충돌 초안 열기"
                            } else {
                                "초안 이어쓰기"
                            };
                            if ui.button(resume_label).clicked() {
                                session.resume_recovered_draft();
                                self.focus_editor = true;
                            }
                            if ui.button("초안 폐기").clicked() {
                                should_discard_recovered = true;
                            }
                        });
                    });
                } else if session.save_state == SaveState::Conflict {
                    ui.add_space(8.0);
                    banner_frame(pal.conflict_bg, pal.error).show(ui, |ui| {
                        ui.label(
                            RichText::new("서버의 문서가 먼저 변경되었습니다.")
                                .strong()
                                .color(pal.error),
                        );
                        ui.label(
                            RichText::new(
                                "현재 초안은 화면과 로컬 저장소에 보존됩니다. 자동으로 덮어쓰지 않습니다.",
                            )
                            .size(13.0)
                            .color(pal.text),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("초안 복사").clicked() {
                                ui.ctx().copy_text(session.draft.clone());
                            }
                            if ui
                                .add_enabled(!busy, Button::new("초안 버리고 다시 불러오기"))
                                .clicked()
                            {
                                should_discard_and_reload = true;
                            }
                        });
                    });
                } else if session.save_state == SaveState::Error
                    && let Some(save_error) = &session.save_error
                {
                    ui.add_space(8.0);
                    banner_frame(pal.conflict_bg, pal.error).show(ui, |ui| {
                        ui.label(RichText::new("저장하지 못했습니다.").strong().color(pal.error));
                        ui.label(RichText::new(save_error).size(13.0).color(pal.text));
                        ui.add_space(4.0);
                        if ui
                            .add_enabled(!busy, Button::new("저장 다시 시도"))
                            .clicked()
                        {
                            should_save = true;
                        }
                    });
                }

                ui.add_space(8.0);
                let title = name(&session.document.path)
                    .trim_end_matches(".md")
                    .to_owned();
                ui.label(RichText::new(&title).size(26.0).strong());

                if !live_summary.tags.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
                        ui.spacing_mut().interact_size.y = 22.0;
                        ui.spacing_mut().button_padding = egui::vec2(8.0, 2.0);
                        for tag in &live_summary.tags {
                            if ui
                                .add_enabled(
                                    !busy,
                                    Button::new(
                                        RichText::new(format!("#{tag}"))
                                            .size(12.0)
                                            .color(pal.syn_tag),
                                    )
                                    .fill(pal.syn_tag_bg)
                                    .corner_radius(CornerRadius::same(10))
                                    .min_size(egui::vec2(0.0, 22.0)),
                                )
                                .on_hover_text(format!("'#{tag}' 태그 검색"))
                                .clicked()
                            {
                                md_interactions.clicked_tag = Some(tag.clone());
                            }
                        }
                    });
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                let effective_mode = if !can_edit || session.recovered_draft.is_some() {
                    ViewMode::Read
                } else {
                    session.mode
                };

                let editor_id = Id::unique(("markdown-editor", &session.document.path));
                let footer_h = if effective_mode == ViewMode::Read {
                    0.0
                } else {
                    34.0
                };
                let body_height = (ui.available_height() - footer_h).max(160.0);

                // In-document Find & Replace shortcut (Cmd/Ctrl + H).
                if can_edit
                    && session.recovered_draft.is_none()
                    && !ime_composing
                    && !busy
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H))
                {
                    if session.mode == ViewMode::Read {
                        session.mode = ViewMode::Edit;
                    }
                    self.find_replace.open = !self.find_replace.open;
                    if self.find_replace.open {
                        self.find_replace.focus_query = true;
                    } else {
                        self.focus_editor = true;
                    }
                }

                // Formatting keyboard shortcuts (Cmd/Ctrl + B, I, K) when editing.
                if matches!(effective_mode, ViewMode::Edit | ViewMode::Split)
                    && !ime_composing
                    && !busy
                {
                    let shortcut_tool = if ui.input_mut(|i| {
                        i.consume_key(egui::Modifiers::COMMAND, egui::Key::B)
                    }) {
                        Some(MarkdownTool::Bold)
                    } else if ui
                        .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::I))
                    {
                        Some(MarkdownTool::Italic)
                    } else if ui
                        .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K))
                    {
                        Some(MarkdownTool::ExternalLink)
                    } else {
                        None
                    };
                    if let Some(tool) = shortcut_tool
                        && apply_tool_with_editor_state(
                            ui.ctx(),
                            editor_id,
                            &mut session.draft,
                            tool,
                        )
                    {
                        draft_changed = true;
                    }
                }

                match effective_mode {
                    ViewMode::Edit => {
                        let doc_path = session.document.path.clone();
                        let meta_clone = session.metadata.clone();
                        render_editor_card(
                            ui,
                            editor_id,
                            &doc_path,
                            &mut session.draft,
                            &mut self.focus_editor,
                            &mut self.find_replace,
                            &self.directory.entries,
                            &self.saved_draft_paths,
                            meta_clone.as_ref(),
                            ime_composing,
                            body_height,
                            &mut draft_changed,
                        );
                        render_editor_status_footer(ui, &live_summary);
                    }
                    ViewMode::Split => {
                        let avail_w = ui.available_width();
                        let doc_path = session.document.path.clone();
                        let meta_clone = session.metadata.clone();
                        if avail_w >= 540.0 {
                            let gap = 10.0;
                            let col_w = ((avail_w - gap) * 0.5).max(200.0);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col_w, body_height),
                                    Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        render_editor_card(
                                            ui,
                                            editor_id,
                                            &doc_path,
                                            &mut session.draft,
                                            &mut self.focus_editor,
                                            &mut self.find_replace,
                                            &self.directory.entries,
                                            &self.saved_draft_paths,
                                            meta_clone.as_ref(),
                                            ime_composing,
                                            body_height,
                                            &mut draft_changed,
                                        );
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    egui::vec2(col_w, body_height),
                                    Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        render_split_preview_card(
                                            ui,
                                            session,
                                            &title,
                                            can_edit,
                                            busy,
                                            body_height,
                                            &mut md_interactions,
                                            &mut clicked_backlink,
                                        );
                                    },
                                );
                            });
                        } else {
                            let half_h = ((body_height - 8.0) * 0.5).max(120.0);
                            render_editor_card(
                                ui,
                                editor_id,
                                &doc_path,
                                &mut session.draft,
                                &mut self.focus_editor,
                                &mut self.find_replace,
                                &self.directory.entries,
                                &self.saved_draft_paths,
                                meta_clone.as_ref(),
                                ime_composing,
                                half_h,
                                &mut draft_changed,
                            );
                            ui.add_space(8.0);
                            render_split_preview_card(
                                ui,
                                session,
                                &title,
                                can_edit,
                                busy,
                                half_h,
                                &mut md_interactions,
                                &mut clicked_backlink,
                            );
                        }
                        render_editor_status_footer(ui, &live_summary);
                    }
                    ViewMode::Read => {
                        render_reader_scroll_area(
                            ui,
                            "reader-scroll",
                            session,
                            &title,
                            can_edit && session.recovered_draft.is_none(),
                            busy,
                            body_height,
                            true,
                            &mut md_interactions,
                            &mut clicked_backlink,
                        );
                    }
                }

                if md_interactions.scrolled {
                    session.scroll_to_anchor = false;
                }
                if let Some(task_line) = md_interactions.toggled_task_line
                    && toggle_task_line_in_draft(&mut session.draft, task_line)
                {
                    draft_changed = true;
                }
            });

        if close_disambiguation {
            self.disambiguation = None;
        }
        if close_attachment {
            self.active_attachment = None;
        }
        if open_attachment_external && let Some(mut preview) = self.active_attachment.take() {
            self.open_attachment_externally(&mut preview, attachments);
            self.active_attachment = Some(preview);
        }

        if draft_changed {
            self.handle_draft_edited(ui.ctx(), drafts);
        }

        if should_discard_recovered {
            self.discard_recovered_draft(drafts);
        }

        if should_discard_and_reload {
            action = self.discard_and_reload(drafts);
        } else if should_save {
            action = self.start_save(drafts);
        } else if let Some((new_path, content)) = duplicate_action {
            action = Some((
                Job::Create {
                    path: new_path,
                    content,
                    directory: self.directory.path.clone(),
                },
                Pending::Create,
            ));
        } else if let Some((path, kind, anchor)) = chosen_candidate {
            action = self.open_target(path, kind, anchor);
        } else if let Some(link) = md_interactions.clicked_link {
            action = self.activate_link(&link);
        } else if let Some(tag) = md_interactions.clicked_tag {
            self.query = tag.clone();
            action = Some((Job::Search(tag.clone()), Pending::Search(tag)));
        } else if let Some((path, anchor)) = clicked_backlink {
            action = self.open_target(path, LinkTargetKind::Note, anchor);
        } else if let Some((from, to)) = move_action {
            action = Some((
                Job::Move {
                    from,
                    to,
                    directory: self.directory.path.clone(),
                },
                Pending::Load,
            ));
        } else if let Some(path) = trash_action {
            action = Some((
                Job::Trash {
                    path,
                    directory: self.directory.path.clone(),
                },
                Pending::Load,
            ));
        }

        action
    }
}

#[allow(clippy::too_many_arguments)]
fn render_editor_card(
    ui: &mut egui::Ui,
    editor_id: Id,
    doc_path: &str,
    draft: &mut String,
    focus_editor: &mut bool,
    find_state: &mut EditorFindState,
    directory_entries: &[crate::api::Entry],
    saved_draft_paths: &[String],
    metadata: Option<&crate::api::DocumentMetadata>,
    ime_composing: bool,
    total_height: f32,
    draft_changed: &mut bool,
) {
    let before_top = ui.cursor().top();
    if let Some(tool) = render_markdown_toolbar(ui, ime_composing, &mut find_state.open)
        && apply_tool_with_editor_state(ui.ctx(), editor_id, draft, tool)
    {
        *draft_changed = true;
    }

    if render_find_replace_bar(ui, editor_id, draft, find_state, ime_composing) {
        *draft_changed = true;
    }
    if render_wikilink_autocomplete_bar(
        ui,
        editor_id,
        doc_path,
        draft,
        ime_composing,
        directory_entries,
        saved_draft_paths,
        metadata,
    ) {
        *draft_changed = true;
    }

    let used_top = (ui.cursor().top() - before_top).max(38.0);
    let editor_box_h = (total_height - used_top - 4.0).max(88.0);
    let pal = surfaces(ui.ctx());
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap_width: f32| {
        let job = highlight_markdown_editor_job(text.as_str(), wrap_width, pal);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };

    egui::Frame::new()
        .fill(pal.editor)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius {
            nw: 0,
            ne: 0,
            sw: 6,
            se: 6,
        })
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_height((editor_box_h - 24.0).max(72.0));
            ScrollArea::vertical()
                .id_salt(("editor-scroll", doc_path))
                .max_height((editor_box_h - 24.0).max(72.0))
                .show(ui, |ui| {
                    let response = ui.add_sized(
                        [ui.available_width(), (editor_box_h - 28.0).max(68.0)],
                        TextEdit::multiline(draft)
                            .id(editor_id)
                            .frame(egui::Frame::NONE)
                            .align(egui::Align2::LEFT_TOP)
                            .font(egui::FontId::proportional(15.5))
                            .desired_width(f32::INFINITY)
                            .lock_focus(true)
                            .layouter(&mut layouter),
                    );
                    if *focus_editor {
                        *focus_editor = false;
                        ui.memory_mut(|memory| memory.request_focus(editor_id));
                    }
                    if response.changed() {
                        *draft_changed = true;
                    }
                });
        });
}

#[allow(clippy::too_many_arguments)]
fn render_split_preview_card(
    ui: &mut egui::Ui,
    session: &super::session::DocumentSession,
    title: &str,
    can_toggle_tasks: bool,
    busy: bool,
    total_height: f32,
    md_interactions: &mut MarkdownInteractions,
    clicked_backlink: &mut Option<(String, Option<String>)>,
) {
    let pal = surfaces(ui.ctx());
    let header_w = (ui.available_width() - 20.0).max(40.0);
    egui::Frame::new()
        .fill(pal.toolbar)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius {
            nw: 6,
            ne: 6,
            sw: 0,
            se: 0,
        })
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(header_w);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("실시간 Markdown 미리보기")
                        .size(12.5)
                        .strong()
                        .color(pal.accent),
                );
            });
        });

    let preview_h = (total_height - 46.0).max(96.0);
    egui::Frame::new()
        .fill(pal.list)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius {
            nw: 0,
            ne: 0,
            sw: 6,
            se: 6,
        })
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_height((preview_h - 24.0).max(72.0));
            render_reader_scroll_area(
                ui,
                "split-preview-scroll",
                session,
                title,
                can_toggle_tasks,
                busy,
                (preview_h - 24.0).max(72.0),
                false,
                md_interactions,
                clicked_backlink,
            );
        });
}

#[allow(clippy::too_many_arguments)]
fn render_reader_scroll_area(
    ui: &mut egui::Ui,
    scroll_salt: &str,
    session: &super::session::DocumentSession,
    title: &str,
    can_toggle_tasks: bool,
    busy: bool,
    max_height: f32,
    show_footer_relations: bool,
    md_interactions: &mut MarkdownInteractions,
    clicked_backlink: &mut Option<(String, Option<String>)>,
) {
    let display = session.draft.as_str();
    let (properties, body, body_line_offset) = reader_parts_with_offset(display, title);
    let links_slice: &[ResolvedLink] = session
        .metadata
        .as_ref()
        .map_or(&[], |meta| meta.links.as_slice());

    ScrollArea::vertical()
        .id_salt((scroll_salt, &session.document.path))
        .max_height(max_height)
        .show(ui, |ui| {
            let measure = if show_footer_relations {
                ui.available_width().min(READ_MAX_WIDTH)
            } else {
                ui.available_width()
            };
            let side_pad = ((ui.available_width() - measure) * 0.5).max(0.0);
            ui.horizontal(|ui| {
                if side_pad > 0.0 {
                    ui.add_space(side_pad);
                }
                ui.allocate_ui_with_layout(
                    egui::vec2(measure, 0.0),
                    Layout::top_down(egui::Align::Min),
                    |ui| {
                        if let Some(raw) = properties {
                            render_properties_card(ui, raw);
                            ui.add_space(8.0);
                        }
                        let ctx = MarkdownRenderContext {
                            source_path: &session.document.path,
                            body_line_offset,
                            links: links_slice,
                            active_anchor: session.active_anchor.as_deref(),
                            scroll_to_anchor: session.scroll_to_anchor,
                            can_toggle_tasks,
                            busy,
                        };
                        render_markdown_body(ui, body, ctx, md_interactions);

                        if show_footer_relations && let Some(meta) = &session.metadata {
                            let pal = surfaces(ui.ctx());
                            if !meta.links.is_empty() {
                                ui.add_space(16.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(format!("연결 및 첨부 · {}건", meta.links.len()))
                                        .size(14.0)
                                        .strong()
                                        .color(pal.muted),
                                );
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    for link in &meta.links {
                                        if render_link_chip(ui, link, busy) {
                                            md_interactions.clicked_link = Some(link.clone());
                                        }
                                    }
                                });
                            }

                            ui.add_space(16.0);
                            ui.separator();
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(format!("백링크 · {}건", meta.backlinks.len()))
                                    .size(14.0)
                                    .strong()
                                    .color(pal.muted),
                            );
                            ui.add_space(6.0);
                            if meta.backlinks.is_empty() {
                                ui.label(
                                    RichText::new("이 문서를 참조하는 노트가 없습니다.")
                                        .size(13.0)
                                        .color(pal.muted),
                                );
                            } else {
                                for backlink in &meta.backlinks {
                                    let suffix = if backlink.ambiguous {
                                        " · 동명 후보"
                                    } else {
                                        ""
                                    };
                                    let anchor_text = backlink
                                        .anchor
                                        .as_deref()
                                        .map(|a| format!(" → #{a}"))
                                        .unwrap_or_default();
                                    let label = format!(
                                        "{} ({}){anchor_text}{suffix}",
                                        backlink.title, backlink.path
                                    );
                                    if ui
                                        .add_enabled(
                                            !busy,
                                            Button::new(RichText::new(label).color(pal.accent))
                                                .min_size(egui::vec2(0.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        *clicked_backlink = Some((backlink.path.clone(), None));
                                    }
                                }
                            }
                        }
                    },
                );
            });
        });
}

fn render_editor_status_footer(
    ui: &mut egui::Ui,
    summary: &super::markdown_view::LiveDocumentSummary,
) {
    let pal = surfaces(ui.ctx());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{}줄 · {}단어 · {}자",
                summary.lines, summary.words, summary.chars
            ))
            .monospace()
            .size(11.5)
            .color(pal.muted),
        );
        if ui.available_width() >= 260.0 {
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} 굵게 · {} 기울임 · {} 찾기/바꾸기 · {} 보기 전환",
                        crate::platform::shortcut_label("B"),
                        crate::platform::shortcut_label("I"),
                        crate::platform::shortcut_label("H"),
                        crate::platform::shortcut_label("E"),
                    ))
                    .size(11.5)
                    .color(pal.muted),
                );
            });
        }
    });
}
