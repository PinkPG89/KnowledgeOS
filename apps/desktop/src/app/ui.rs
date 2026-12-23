use eframe::egui::{self, Button, Id, Label, Layout, RichText, TextEdit};
use zeroize::Zeroizing;

use crate::{
    attachments::AttachmentCache,
    drafts::DraftStore,
    workspace::{Job, WorkspaceMode},
};

use super::{
    App, LoginTab, Pending, Workspace,
    theme::{ACCENT, ERROR, LIST, MUTED, SIDEBAR, TEXT, WARNING, login_field, panel_frame},
};

impl App {
    pub(super) fn login(&mut self, ui: &mut egui::Ui) {
        let width = 388.0_f32.min(ui.available_width());
        let left = ((ui.available_width() - width) / 2.0).max(0.0);
        let top = ((ui.available_height() - 404.0) / 2.0).max(12.0);
        let busy = self.pending.is_some();
        ui.add_space(top);
        ui.horizontal_top(|ui| {
            ui.add_space(left);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.label(RichText::new("KnowledgeOS").size(34.0).strong().color(TEXT));
                ui.label(
                    RichText::new("Local-first 지식 작업공간")
                        .size(16.0)
                        .color(MUTED),
                );
                ui.add_space(16.0);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(
                                self.login_tab == LoginTab::LocalVault,
                                "로컬 Vault (독립 실행)",
                            )
                            .clicked()
                        {
                            self.login_tab = LoginTab::LocalVault;
                            self.error = None;
                        }
                        if ui
                            .selectable_label(
                                self.login_tab == LoginTab::Server,
                                "서버 연결",
                            )
                            .clicked()
                        {
                            self.login_tab = LoginTab::Server;
                            self.error = None;
                        }
                    });
                    ui.add_space(12.0);

                    match self.login_tab {
                        LoginTab::LocalVault => {
                            let field = login_field(
                                ui,
                                "로컬 Vault 폴더 경로",
                                &mut self.vault_path,
                                false,
                            );
                            let enter = field.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter));
                            ui.label(
                                RichText::new(
                                    "중앙 서버·인터넷 없이 이 폴더에 Markdown과 검색·Object 상태를 직접 저장합니다.",
                                )
                                .size(12.0)
                                .color(MUTED),
                            );
                            ui.add_space(10.0);
                            let ready = !self.vault_path.trim().is_empty();
                            ui.horizontal(|ui| {
                                let open = ui.add_enabled(
                                    ready,
                                    Button::new("로컬 Vault 열기")
                                        .min_size(egui::vec2(132.0, 34.0)),
                                );
                                if ready && (open.clicked() || enter) {
                                    self.open_local_vault();
                                } else if ui.button("기본 경로").clicked() {
                                    self.reset_default_vault_path();
                                } else if ui.button("예제 열기").clicked() {
                                    self.key = Zeroizing::new(String::new());
                                    self.dispatch(Job::Demo, Pending::Login);
                                }
                            });
                        }
                        LoginTab::Server => {
                            login_field(ui, "서버 주소", &mut self.address, false);
                            login_field(ui, "계정", &mut self.account, false);
                            let key = login_field(ui, "비밀번호 또는 로그인 키", &mut self.key, true);
                            let enter = key.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter));
                            let ready =
                                !self.account.trim().is_empty() && !self.key.trim().is_empty();
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let connect = ui.add_enabled(
                                    ready,
                                    Button::new("연결").min_size(egui::vec2(112.0, 34.0)),
                                );
                                if ready && (connect.clicked() || enter) {
                                    let key = std::mem::take(&mut self.key);
                                    self.dispatch(
                                        Job::Login {
                                            address: self.address.clone(),
                                            account: self.account.trim().into(),
                                            key,
                                        },
                                        Pending::Login,
                                    );
                                } else if ui.button("예제 열기").clicked() {
                                    self.key = Zeroizing::new(String::new());
                                    self.dispatch(Job::Demo, Pending::Login);
                                }
                            });
                        }
                    }
                });
                if busy {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("작업공간을 여는 중…");
                    });
                }
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    ui.colored_label(ERROR, error);
                }
            });
        });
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
            self.creating_note = true;
            self.create_error = None;
            self.focus_new_note = true;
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
                    ui.label(RichText::new("KnowledgeOS").size(20.0).strong());
                    ui.add_space(16.0);
                    ui.add_enabled_ui(!busy, |ui| {
                        let input = ui.add(
                            TextEdit::singleline(&mut self.query)
                                .id(search_id)
                                .desired_width((ui.available_width() * 0.42).clamp(155.0, 330.0))
                                .hint_text("문서 검색"),
                        );
                        let query = self.query.trim();
                        let enter = input.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if ui
                            .add_enabled(!query.is_empty(), Button::new("검색"))
                            .clicked()
                            || (enter && !query.is_empty())
                        {
                            action =
                                Some((Job::Search(query.into()), Pending::Search(query.into())));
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
                            let (badge, tooltip) = match &self.mode {
                                WorkspaceMode::Standalone { vault_path } => {
                                    let folder = vault_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("Vault");
                                    (
                                        format!("로컬 단독 · {folder}"),
                                        Some(format!(
                                            "로컬 독립 실행 Vault: {}",
                                            vault_path.display()
                                        )),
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
                            let response =
                                ui.add(Label::new(RichText::new(badge).color(MUTED)).truncate());
                            if let Some(tip) = tooltip {
                                response.on_hover_text(tip);
                            }
                        }
                    });
                });
            });
        action
    }
}
