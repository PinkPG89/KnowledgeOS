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
    theme::{ACCENT, ERROR, LIST, MUTED, SIDEBAR, TEXT, WARNING, login_field, panel_frame},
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
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, 0.0),
                Layout::top_down(egui::Align::Min),
                |ui| self.login_form(ui, width),
            )
            .inner
        })
        .inner
    }

    fn login_form(&mut self, ui: &mut egui::Ui, width: f32) -> bool {
        use super::theme::{CONTROL, field, primary};
        let busy = self.pending.is_some();
        let mut browse = false;
        ui.set_width(width);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 10, ACCENT);
            for x in [10.0, 16.0, 22.0] {
                painter.line_segment(
                    [
                        rect.min + egui::vec2(x, 30.0),
                        rect.min + egui::vec2(x + 8.0, 12.0),
                    ],
                    egui::Stroke::new(2.5, SIDEBAR),
                );
            }
            ui.add_space(6.0);
            ui.label(RichText::new("KnowledgeOS").size(28.0).strong().color(TEXT));
        });
        ui.add_space(18.0);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                let size = egui::vec2((width - ui.spacing().item_spacing.x) / 2.0, CONTROL);
                for (tab, label) in [
                    (LoginTab::LocalVault, "로컬 Vault"),
                    (LoginTab::Server, "서버 연결"),
                ] {
                    if ui
                        .add_sized(size, Button::selectable(self.login_tab == tab, label))
                        .clicked()
                    {
                        self.login_tab = tab;
                        self.error = None;
                    }
                }
            });
            ui.add_space(10.0);
            match self.login_tab {
                LoginTab::LocalVault => {
                    let label = ui.label(RichText::new("Vault 폴더 경로").color(MUTED));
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
                                    field(&mut self.vault_path).hint_text("폴더 경로 입력"),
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
                            .color(MUTED),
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
                    let enter = key.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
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
            ui.colored_label(ERROR, error);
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
        if let Some(toolbar_action) = self.toolbar(ui, busy) {
            action.get_or_insert(toolbar_action);
        }
        if matches!(self.mode, WorkspaceMode::Standalone { .. })
            && self.showing_sync
            && let Some(sync_action) = self.sync_panel(ui, busy)
        {
            action.get_or_insert(sync_action);
        }
        if let Some(error) = error {
            egui::Panel::top("error")
                .frame(panel_frame(LIST, 15))
                .show(ui, |ui| {
                    ui.colored_label(ERROR, error);
                });
        }
        if wide && let Some(folder_action) = self.sidebar(ui, busy) {
            action.get_or_insert(folder_action);
        }
        if let Some(list_action) = self.list(ui, busy, wide) {
            action.get_or_insert(list_action);
        }
        let wide_inspector = ui.available_width() >= 760.0;
        if let Some(inspector_action) = self.inspector_panel(ui, busy, wide_inspector) {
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
        None
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let search_id = Id::unique("workspace-search");
        if !busy && ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
        {
            ui.memory_mut(|memory| memory.request_focus(search_id));
        }
        egui::Panel::top("toolbar")
            .frame(panel_frame(SIDEBAR, 16))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (badge, tooltip) = match &self.mode {
                        WorkspaceMode::Standalone { vault_path } => {
                            let folder = vault_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Vault");
                            (
                                format!("로컬 · {folder}"),
                                Some(format!("로컬 독립 실행 Vault: {}", vault_path.display())),
                            )
                        }
                        WorkspaceMode::Server => {
                            let suffix = if self.can_edit {
                                "편집"
                            } else {
                                "읽기 전용"
                            };
                            (format!("서버 연동 · {} · {suffix}", self.account), None)
                        }
                        WorkspaceMode::Demo => ("예제 Vault".to_owned(), None),
                    };

                    let width = ui.available_width();
                    let badge_width = if width >= 900.0 { 162.0 } else { 132.0 };
                    let reserved_right = if width >= 960.0 { 380.0 } else { 276.0 };
                    let response = super::theme::leading_label(
                        ui,
                        badge_width,
                        RichText::new(&badge).color(ACCENT).strong(),
                    );
                    response.on_hover_text(tooltip.unwrap_or(badge));
                    ui.separator();
                    ui.add_enabled_ui(!busy, |ui| {
                        let input = ui.add(
                            super::theme::field(&mut self.query)
                                .id(search_id)
                                .desired_width(
                                    (width - badge_width - reserved_right).clamp(112.0, 340.0),
                                )
                                .hint_text(format!(
                                    "노트 검색    {}",
                                    crate::platform::shortcut_label("F")
                                )),
                        );
                        let query = self.query.trim().to_owned();
                        let enter = input.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if ui
                            .add_enabled(!query.is_empty(), Button::new("검색"))
                            .clicked()
                            || (enter && !query.is_empty())
                        {
                            action = Some((Job::Search(query.clone()), Pending::Search(query)));
                        }
                        if (!self.query.is_empty() || self.search.is_some())
                            && ui
                                .button(RichText::new("×").color(MUTED))
                                .on_hover_text("검색 지우기")
                                .clicked()
                        {
                            self.query.clear();
                            self.search = None;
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
                        if busy {
                            ui.spinner();
                        } else {
                            if matches!(self.mode, WorkspaceMode::Standalone { .. }) {
                                let (sync_label, sync_color) = if self.sync_status.auth_expired {
                                    ("동기화 인증 만료".to_owned(), ERROR)
                                } else if !self.sync_status.conflicts.is_empty() {
                                    (
                                        format!(
                                            "동기화 충돌 {}건",
                                            self.sync_status.conflicts.len()
                                        ),
                                        WARNING,
                                    )
                                } else if self.sync_status.connected_address.is_some() {
                                    if self.sync_status.pending_outbox > 0 {
                                        (
                                            format!(
                                                "전송 대기 {}",
                                                self.sync_status.pending_outbox
                                            ),
                                            ACCENT,
                                        )
                                    } else {
                                        ("동기화됨".to_owned(), ACCENT)
                                    }
                                } else {
                                    ("동기화".to_owned(), MUTED)
                                };
                                if ui
                                    .button(RichText::new(sync_label).color(sync_color))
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
