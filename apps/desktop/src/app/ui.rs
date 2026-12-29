use eframe::egui::{self, Button, Id, Layout, RichText};
use zeroize::Zeroizing;

use crate::{
    attachments::AttachmentCache,
    drafts::DraftStore,
    workspace::{Job, WorkspaceMode},
};

use super::{
    App, InspectorTab, LoginTab, Pending, Workspace,
    session::ViewMode,
    theme::{
        apply_theme_mode, card_frame, login_field, panel_frame, segmented_frame, status_pill,
        surfaces, toolbar_frame,
    },
};

impl App {
    pub(super) fn login(&mut self, ui: &mut egui::Ui) -> bool {
        let width = 472.0_f32.min(ui.available_width());

        ui.add_space(
            ((ui.available_height()
                - if self.login_tab == LoginTab::LocalVault {
                    292.0
                } else {
                    380.0
                })
                / 2.0)
                .max(4.0),
        );
        let pal = surfaces(ui.ctx());
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    card_frame(ui.ctx(), pal.sidebar)
                        .show(ui, |ui| self.login_form(ui, (width - 48.0).max(240.0)))
                        .inner
                },
            )
            .inner
        })
        .inner
    }

    fn login_form(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        use super::theme::{CONTROL, field, primary};
        let pal = surfaces(ui.ctx());
        let busy = self.pending.is_some();
        let mut browse = false;
        ui.set_width(width);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 10, pal.accent);
            for x in [10.0, 16.0, 22.0] {
                painter.line_segment(
                    [
                        rect.min + egui::vec2(x, 30.0),
                        rect.min + egui::vec2(x + 8.0, 12.0),
                    ],
                    egui::Stroke::new(2.5, pal.accent_ink),
                );
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("KnowledgeOS")
                        .size(24.0)
                        .strong()
                        .color(pal.text),
                );
                ui.label(
                    RichText::new("Local-first 지식창고 · 원본 보존")
                        .size(12.0)
                        .color(pal.muted),
                );
            });
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                let next_label = match self.theme_mode {
                    crate::ThemeMode::Dark => "라이트",
                    crate::ThemeMode::Light => "다크",
                };
                if ui
                    .button(next_label)
                    .on_hover_text("라이트/다크 테마 전환")
                    .clicked()
                {
                    self.theme_mode = match self.theme_mode {
                        crate::ThemeMode::Dark => crate::ThemeMode::Light,
                        crate::ThemeMode::Light => crate::ThemeMode::Dark,
                    };
                    apply_theme_mode(ui.ctx(), self.theme_mode);
                }
            });
        });
        ui.add_space(14.0);
        ui.add_enabled_ui(!busy, |ui| {
            segmented_frame(ui.ctx()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let inner_w = (width - 10.0).max(160.0);
                    let size = egui::vec2((inner_w - ui.spacing().item_spacing.x) / 2.0, CONTROL);
                    for (tab, label) in [
                        (LoginTab::LocalVault, "로컬 Vault"),
                        (LoginTab::Server, "서버 연결"),
                    ] {
                        let active = self.login_tab == tab;
                        let btn = Button::selectable(
                            active,
                            RichText::new(label)
                                .color(if active { pal.accent } else { pal.muted })
                                .strong(),
                        )
                        .min_size(size);
                        if ui.add(btn).clicked() {
                            self.login_tab = tab;
                            self.error = None;
                        }
                    }
                });
            });
            ui.add_space(10.0);
            match self.login_tab {
                LoginTab::LocalVault => {
                    let label = ui.label(RichText::new("Vault 폴더 경로").color(pal.muted));
                    let input = ui
                        .horizontal(|ui| {
                            let native = cfg!(any(target_os = "macos", target_os = "windows"));
                            let input_width = if native {
                                width - 96.0 - ui.spacing().item_spacing.x
                            } else {
                                width
                            };
                            let response = ui
                                .add_sized(
                                    [input_width, CONTROL],
                                    field(&mut self.vault_path)
                                        .background_color(pal.editor)
                                        .hint_text("폴더 경로 입력"),
                                )
                                .labelled_by(label.id);
                            if native {
                                browse = ui
                                    .add_sized([96.0, CONTROL], Button::new("폴더 선택…"))
                                    .clicked();
                            }
                            response
                        })
                        .inner;
                    let enter = input.lost_focus()
                        && !self.ime_composing
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.label(
                        RichText::new("인터넷 없이 이 폴더에서 노트를 읽고 저장합니다.")
                            .size(12.5)
                            .color(pal.muted),
                    );
                    ui.add_space(12.0);
                    let ready = !self.vault_path.trim().is_empty();
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            ui.add_sized([width, CONTROL], primary("Vault 열기", width))
                        })
                        .inner
                        .clicked()
                        || (ready && enter)
                    {
                        self.open_local_vault();
                    }
                }
                LoginTab::Server => {
                    login_field(ui, "서버 주소", &mut self.address, false);
                    login_field(ui, "계정", &mut self.account, false);
                    let key = login_field(ui, "비밀번호 또는 로그인 키", &mut self.key, true);
                    let enter = key.lost_focus()
                        && !self.ime_composing
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = !self.account.trim().is_empty() && !self.key.trim().is_empty();
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            ui.add_sized([width, CONTROL], primary("서버 연결", width))
                        })
                        .inner
                        .clicked()
                        || (ready && enter)
                    {
                        let key = std::mem::take(&mut self.key);
                        self.dispatch(
                            Job::Login {
                                address: self.address.clone(),
                                account: self.account.trim().into(),
                                key,
                            },
                            Pending::Login,
                        );
                    }
                }
            }
            ui.horizontal(|ui| {
                let size = egui::vec2((width - ui.spacing().item_spacing.x) / 2.0, CONTROL);
                if self.login_tab == LoginTab::LocalVault
                    && ui.add_sized(size, Button::new("기본 경로 복원")).clicked()
                {
                    self.reset_default_vault_path();
                    self.error = None;
                }
                let size = if self.login_tab == LoginTab::Server {
                    egui::vec2(width, CONTROL)
                } else {
                    size
                };
                if ui.add_sized(size, Button::new("예제 열기")).clicked() {
                    self.key = Zeroizing::new(String::new());
                    self.dispatch(Job::Demo, Pending::Login);
                }
            });
        });
        if busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("작업공간을 여는 중…");
            });
        }
        if let Some(error) = &self.error {
            ui.colored_label(pal.error, error);
        }
        browse
    }
}

impl Workspace {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
        error: Option<&str>,
        drafts: Option<&DraftStore>,
        attachments: Option<&AttachmentCache>,
    ) -> Option<(Job, Pending)> {
        let wide = ui.available_width() >= 940.0;
        let mut action = self.handle_shortcuts(ui, busy, ime_composing, drafts);
        if let Some(toolbar_action) = self.toolbar(ui, busy, ime_composing) {
            action.get_or_insert(toolbar_action);
        }
        if matches!(self.mode, WorkspaceMode::Standalone { .. })
            && self.showing_sync
            && let Some(sync_action) = self.sync_panel(ui, busy)
        {
            action.get_or_insert(sync_action);
        }
        let pal = surfaces(ui.ctx());
        if let Some(error) = error {
            egui::Panel::top("error")
                .frame(panel_frame(pal.list, 15))
                .show(ui, |ui| {
                    ui.colored_label(pal.error, error);
                });
        }
        if wide && let Some(folder_action) = self.sidebar(ui, busy) {
            action.get_or_insert(folder_action);
        }
        if let Some(list_action) = self.list(ui, busy, wide, ime_composing) {
            action.get_or_insert(list_action);
        }
        let wide_inspector = ui.available_width() >= 760.0;
        if let Some(inspector_action) =
            self.inspector_panel(ui, busy, wide_inspector, ime_composing)
        {
            action.get_or_insert(inspector_action);
        }
        if let Some(doc_action) = self.document_pane(ui, busy, ime_composing, drafts, attachments) {
            action.get_or_insert(doc_action);
        }
        action
    }

    fn handle_shortcuts(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
        drafts: Option<&DraftStore>,
    ) -> Option<(Job, Pending)> {
        if !self.can_edit || busy {
            return None;
        }
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::S))
            && let Some(session) = &self.document
            && session.can_save(self.can_edit, busy, ime_composing)
        {
            return self.start_save(drafts);
        }
        if self.search.is_none()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::N))
        {
            self.creating_folder = false;
            self.showing_trash = false;
            self.moving_folder = false;
            self.creating_note = true;
            self.create_error = None;
            self.focus_new_note = true;
        }
        if !ime_composing
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::E))
            && let Some(session) = &mut self.document
            && session.recovered_draft.is_none()
        {
            session.mode = match session.mode {
                ViewMode::Read => ViewMode::Edit,
                ViewMode::Edit => ViewMode::Split,
                ViewMode::Split => ViewMode::Read,
            };
            if matches!(session.mode, ViewMode::Edit | ViewMode::Split) {
                self.focus_editor = true;
            }
        }
        if !ime_composing
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.disambiguation.is_some() {
                self.disambiguation = None;
            } else if self.showing_sync {
                self.showing_sync = false;
            } else if self.creating_note
                || self.creating_folder
                || self.moving_folder
                || self.moving_note
                || self.duplicating_note
            {
                self.creating_note = false;
                self.creating_folder = false;
                self.moving_folder = false;
                self.moving_note = false;
                self.duplicating_note = false;
                self.create_error = None;
            } else if self.search.is_some() {
                self.exit_search_to_folder();
            }
        }
        None
    }

    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        busy: bool,
        ime_composing: bool,
    ) -> Option<(Job, Pending)> {
        let mut action = None;
        let search_id = Id::unique("workspace-search");
        if !busy
            && !ime_composing
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        {
            ui.memory_mut(|memory| memory.request_focus(search_id));
        }
        let pal = surfaces(ui.ctx());
        egui::Panel::top("toolbar")
            .frame(toolbar_frame(ui.ctx()))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (badge, tooltip) = match &self.mode {
                        WorkspaceMode::Standalone { vault_path } => {
                            let folder = vault_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Vault");
                            (
                                format!("● 로컬 · {folder}"),
                                Some(format!("로컬 독립 실행 Vault: {}", vault_path.display())),
                            )
                        }
                        WorkspaceMode::Server => {
                            let suffix = if self.can_edit {
                                "편집"
                            } else {
                                "읽기 전용"
                            };
                            (format!("● 서버 · {} · {suffix}", self.account), None)
                        }
                        WorkspaceMode::Demo => ("● 예제 Vault".to_owned(), None),
                    };

                    let width = ui.available_width();
                    let badge_width = if width >= 900.0 { 164.0 } else { 128.0 };
                    let reserved_right = if width >= 960.0 { 456.0 } else { 338.0 };
                    let response = super::theme::leading_label(
                        ui,
                        badge_width,
                        RichText::new(&badge).color(pal.accent).strong(),
                    );
                    response.on_hover_text(tooltip.unwrap_or(badge));
                    ui.separator();
                    ui.add_enabled_ui(!busy, |ui| {
                        let input = ui.add(
                            super::theme::field(&mut self.query)
                                .background_color(pal.editor)
                                .id(search_id)
                                .desired_width(
                                    (width - badge_width - reserved_right).clamp(100.0, 340.0),
                                )
                                .hint_text(format!(
                                    "노트 검색    {}",
                                    crate::platform::shortcut_label("F")
                                )),
                        );
                        let query = self.query.trim().to_owned();
                        let enter = input.lost_focus()
                            && !ime_composing
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if ui
                            .add_enabled(!query.is_empty(), Button::new("검색"))
                            .clicked()
                            || (enter && !query.is_empty())
                        {
                            action = Some((Job::Search(query.clone()), Pending::Search(query)));
                        }
                        if (!self.query.is_empty()
                            || self.search.is_some()
                            || self.last_search.is_some())
                            && ui
                                .button(RichText::new("×").color(pal.muted))
                                .on_hover_text("검색 기록 및 결과 지우기")
                                .clicked()
                        {
                            self.clear_search();
                        }
                    });
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        let close_label = match &self.mode {
                            WorkspaceMode::Standalone { .. } => "Vault 닫기",
                            WorkspaceMode::Server => "로그아웃",
                            WorkspaceMode::Demo => "예제 닫기",
                        };
                        if ui.add_enabled(!busy, Button::new(close_label)).clicked() {
                            action = Some((Job::Logout, Pending::Logout));
                        }
                        let is_light = ui.ctx().theme() == egui::Theme::Light;
                        if ui
                            .button(if is_light { "다크" } else { "라이트" })
                            .on_hover_text("라이트/다크 테마 전환")
                            .clicked()
                        {
                            apply_theme_mode(
                                ui.ctx(),
                                if is_light {
                                    crate::ThemeMode::Dark
                                } else {
                                    crate::ThemeMode::Light
                                },
                            );
                        }
                        if busy {
                            ui.spinner();
                        } else {
                            if matches!(self.mode, WorkspaceMode::Standalone { .. }) {
                                let (sync_label, sync_color, sync_fill) = if self
                                    .sync_status
                                    .auth_expired
                                {
                                    ("● 인증 만료".to_owned(), pal.error, pal.conflict_bg)
                                } else if !self.sync_status.conflicts.is_empty() {
                                    (
                                        format!("● 충돌 {}건", self.sync_status.conflicts.len()),
                                        pal.warning,
                                        pal.warning_bg,
                                    )
                                } else if self.sync_status.connected_address.is_some() {
                                    if self.sync_status.pending_outbox > 0 {
                                        (
                                            format!("● 대기 {}", self.sync_status.pending_outbox),
                                            pal.warning,
                                            pal.warning_bg,
                                        )
                                    } else {
                                        ("● 동기화됨".to_owned(), pal.accent, pal.selection)
                                    }
                                } else {
                                    ("○ 로컬 독립".to_owned(), pal.muted, pal.elevated)
                                };
                                if ui
                                    .add(status_pill(&sync_label, sync_color, sync_fill))
                                    .on_hover_text("오프라인 상태 및 중앙 서버 동기화 설정 열기")
                                    .clicked()
                                {
                                    self.showing_sync = !self.showing_sync;
                                }
                            }

                            if width >= 960.0 {
                                let obj_open = self.inspector_tab == Some(InspectorTab::Objects);
                                if ui
                                    .add(Button::selectable(obj_open, "필기 객체"))
                                    .on_hover_text("Galaxy S펜 필기 및 Knowledge Object 열람")
                                    .clicked()
                                {
                                    self.inspector_tab = if obj_open {
                                        None
                                    } else {
                                        Some(InspectorTab::Objects)
                                    };
                                }
                                let ai_open = self.inspector_tab == Some(InspectorTab::AiDraft);
                                if ui
                                    .add(Button::selectable(ai_open, "AI 초안"))
                                    .on_hover_text("Vault 원본 근거 인용 AI 초안 작성")
                                    .clicked()
                                {
                                    self.inspector_tab = if ai_open {
                                        None
                                    } else {
                                        Some(InspectorTab::AiDraft)
                                    };
                                }
                            } else {
                                let active_any = self.inspector_tab.is_some();
                                egui::containers::menu::MenuButton::from_button(
                                    Button::selectable(active_any, "도구 ▾"),
                                )
                                .ui(ui, |ui| {
                                    for (tab, label) in [
                                        (InspectorTab::Outline, "목차 · 연결 열기"),
                                        (InspectorTab::AiDraft, "AI 근거 초안"),
                                        (InspectorTab::Objects, "S펜 필기 객체"),
                                    ] {
                                        let is_on = self.inspector_tab == Some(tab);
                                        if ui.selectable_label(is_on, label).clicked() {
                                            self.inspector_tab =
                                                if is_on { None } else { Some(tab) };
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        }
                    });
                });
            });
        action
    }
}
