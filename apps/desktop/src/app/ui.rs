use eframe::egui::{
    self, Button, CornerRadius, Id, Label, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit,
};
use zeroize::Zeroizing;

use crate::{
    api::{
        Kind, LinkTargetKind, ResolvedLink, normalize_new_directory_path, normalize_new_note_path,
    },
    attachments::AttachmentCache,
    drafts::DraftStore,
    workspace::{Job, WorkspaceMode, name, parent},
};

use super::{
    App, LoginTab, Pending, Workspace,
    attachment_viewer::render_attachment_preview,
    error_message,
    markdown_view::{render_link_chip, render_markdown_body},
    session::{DraftBackupState, SaveState, ViewMode},
    theme::{
        ACCENT, BANNER_BG, BORDER, CANVAS, CONFLICT_BG, EDITOR_BG, ERROR, LIST, MUTED, SIDEBAR,
        TEXT, WARNING, banner_frame, login_field, panel_frame, row,
    },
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
                            let key = login_field(ui, "로그인 키", &mut self.key, true);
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

    fn sync_panel(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let open_doc = self.document.as_ref().map(|s| s.document.path.clone());
        egui::Panel::top("sync-panel")
            .frame(panel_frame(BANNER_BG, 14))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Portable Vault 양방향 동기화").strong());
                    if let Some(addr) = &self.sync_status.connected_address {
                        let seq = self.sync_status.last_seq.unwrap_or(0);
                        ui.label(
                            RichText::new(format!("연결됨: {addr} (cursor #{seq})"))
                                .size(12.0)
                                .color(MUTED),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("닫기").clicked() {
                            self.showing_sync = false;
                        }
                    });
                });
                if let Some(summary) = &self.sync_status.last_summary {
                    ui.label(RichText::new(summary).size(12.0).color(MUTED));
                }
                if let Some(err) = &self.sync_error {
                    ui.colored_label(ERROR, err);
                }
                ui.add_space(6.0);
                ui.add_enabled_ui(!busy, |ui| {
                    if self.sync_status.connected_address.is_none() || self.sync_status.auth_expired
                    {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("서버:");
                            ui.add(
                                TextEdit::singleline(&mut self.sync_address).desired_width(140.0),
                            );
                            ui.label("계정:");
                            ui.add(
                                TextEdit::singleline(&mut self.sync_account).desired_width(90.0),
                            );
                            ui.label("키:");
                            ui.add(
                                TextEdit::singleline(&mut *self.sync_key)
                                    .password(true)
                                    .desired_width(130.0),
                            );
                            ui.label("기기:");
                            ui.add(
                                TextEdit::singleline(&mut self.sync_device_name)
                                    .desired_width(120.0),
                            );
                            let ready = !self.sync_address.trim().is_empty()
                                && !self.sync_account.trim().is_empty()
                                && !self.sync_key.trim().is_empty();
                            if ui
                                .add_enabled(ready, Button::new("중앙 서버 연결 및 동기화"))
                                .clicked()
                            {
                                let key = std::mem::take(&mut self.sync_key);
                                action = Some((
                                    Job::ConnectSync {
                                        address: self.sync_address.trim().to_owned(),
                                        account: self.sync_account.trim().to_owned(),
                                        key,
                                        device_name: self.sync_device_name.trim().to_owned(),
                                        directory: self.directory.path.clone(),
                                        open_document: open_doc.clone(),
                                    },
                                    Pending::Sync,
                                ));
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            if ui.button("지금 동기화").clicked() {
                                action = Some((
                                    Job::RunSync {
                                        directory: self.directory.path.clone(),
                                        open_document: open_doc.clone(),
                                    },
                                    Pending::Sync,
                                ));
                            }
                        });
                    }
                    if !self.sync_status.conflicts.is_empty() {
                        ui.add_space(8.0);
                        ui.colored_label(
                            WARNING,
                            format!(
                                "해결이 필요한 동기화 충돌 {}건 (원본과 로컬 편집 모두 보존됨)",
                                self.sync_status.conflicts.len()
                            ),
                        );
                        for conflict in self.sync_status.conflicts.clone() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(&conflict.path).strong());
                                ui.label(
                                    RichText::new(format!("({})", conflict.reason))
                                        .size(12.0)
                                        .color(MUTED),
                                );
                                if ui.button("로컬 유지 후 재전송").clicked() {
                                    action = Some((
                                        Job::ResolveSyncConflict {
                                            entity_id: conflict.entity_id.clone(),
                                            keep_local: true,
                                            directory: self.directory.path.clone(),
                                            open_document: open_doc.clone(),
                                        },
                                        Pending::Sync,
                                    ));
                                }
                                if ui.button("서버 버전 적용").clicked() {
                                    action = Some((
                                        Job::ResolveSyncConflict {
                                            entity_id: conflict.entity_id.clone(),
                                            keep_local: false,
                                            directory: self.directory.path.clone(),
                                            open_document: open_doc.clone(),
                                        },
                                        Pending::Sync,
                                    ));
                                }
                            });
                        }
                    }
                });
            });
        action
    }

    fn sidebar(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        egui::Panel::left("folders")
            .exact_size(192.0)
            .frame(panel_frame(SIDEBAR, 15))
            .show(ui, |ui| {
                ui.label(RichText::new("폴더").size(14.0).color(MUTED));
                ui.add_space(10.0);
                ScrollArea::vertical()
                    .id_salt("folders-scroll")
                    .show(ui, |ui| {
                        let root_label = if self.root.is_empty() {
                            "작업공간"
                        } else {
                            name(&self.root)
                        };
                        if row(ui, root_label, self.at(&self.root), !busy) {
                            return Some((Job::Directory(self.root.clone()), Pending::Load));
                        }
                        for folder in &self.root_folders {
                            let selected = self.at(&folder.path)
                                || self
                                    .directory
                                    .path
                                    .strip_prefix(&folder.path)
                                    .is_some_and(|tail| tail.starts_with('/'));
                            if row(ui, &format!("›  {}", folder.name), selected, !busy) {
                                return Some((Job::Directory(folder.path.clone()), Pending::Load));
                            }
                        }
                        None
                    })
                    .inner
            })
            .inner
    }

    fn at(&self, path: &str) -> bool {
        self.search.is_none() && self.directory.path == path
    }

    fn list(&mut self, ui: &mut egui::Ui, busy: bool, wide: bool) -> Option<(Job, Pending)> {
        egui::Panel::left("documents")
            .resizable(true)
            .default_size(278.0)
            .size_range(218.0..=340.0)
            .frame(panel_frame(LIST, 15))
            .show(ui, |ui| {
                if self.search.is_some() {
                    if ui
                        .add_enabled(!busy, Button::new("‹  폴더로 돌아가기"))
                        .clicked()
                    {
                        self.search = None;
                    }
                } else if self.directory.path != self.root
                    && let Some(parent) = parent(&self.directory.path)
                    && ui.add_enabled(!busy, Button::new("‹  상위 폴더")).clicked()
                {
                    return Some((Job::Directory(parent.into()), Pending::Load));
                }

                let title = self.search.as_ref().map_or_else(
                    || {
                        if self.directory.path.is_empty() {
                            "작업공간"
                        } else {
                            name(&self.directory.path)
                        }
                    },
                    |_| "검색 결과",
                );
                ui.horizontal(|ui| {
                    let button_space = if self.can_edit && self.search.is_none() {
                        84.0
                    } else {
                        0.0
                    };
                    ui.add_sized(
                        [(ui.available_width() - button_space).max(80.0), 28.0],
                        Label::new(RichText::new(title).size(20.0).strong())
                            .truncate()
                            .halign(egui::Align::Min),
                    );
                    if self.can_edit
                        && self.search.is_none()
                        && ui
                            .add_enabled(!busy, Button::new("+ 새 노트"))
                            .on_hover_text(format!(
                                "새 Markdown 문서 만들기 ({})",
                                crate::platform::shortcut_label("N")
                            ))
                            .clicked()
                    {
                        self.creating_note = !self.creating_note;
                        self.creating_folder = false;
                        self.create_error = None;
                        self.focus_new_note = self.creating_note;
                    }
                });

                if self.can_edit && self.search.is_none() {
                    ui.add_space(4.0);
                    let mut list_tool_action = None;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy, Button::new("+ 폴더")).clicked() {
                            self.creating_folder = !self.creating_folder;
                            self.creating_note = false;
                            self.create_error = None;
                        }
                        if ui
                            .add_enabled(!busy, Button::selectable(self.showing_trash, "휴지통"))
                            .clicked()
                        {
                            self.showing_trash = !self.showing_trash;
                            if self.showing_trash {
                                list_tool_action = Some((Job::ListTrash, Pending::Load));
                            }
                        }
                    });
                    if let Some(act) = list_tool_action {
                        return Some(act);
                    }
                }

                if self.creating_folder && self.can_edit && self.search.is_none() {
                    ui.add_space(6.0);
                    if let Some(act) = self.new_folder_form(ui, busy) {
                        return Some(act);
                    }
                }

                if self.showing_trash && self.can_edit && self.search.is_none() {
                    ui.add_space(6.0);
                    if let Some(act) = self.trash_box(ui, busy) {
                        return Some(act);
                    }
                }

                if self.creating_note && self.can_edit && self.search.is_none() {
                    ui.add_space(8.0);
                    if let Some(create_action) = self.new_note_form(ui, busy) {
                        return Some(create_action);
                    }
                }

                if self.can_edit && !self.saved_draft_paths.is_empty() {
                    ui.add_space(8.0);
                    if let Some(draft_action) = self.saved_drafts_box(ui, busy) {
                        return Some(draft_action);
                    }
                }

                ui.add_space(10.0);
                let selected = self
                    .document
                    .as_ref()
                    .map(|session| session.document.path.as_str());
                ScrollArea::vertical()
                    .id_salt((
                        "docs-scroll",
                        &self.directory.path,
                        self.search.as_ref().map(|s| &s.query),
                    ))
                    .show(ui, |ui| {
                        if let Some(search) = &self.search {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}건",
                                    search.query,
                                    search.results.len()
                                ))
                                .color(MUTED),
                            );
                            if search.results.is_empty() {
                                ui.label("일치하는 문서가 없습니다.");
                            }
                            for hit in &search.results {
                                if row(ui, &hit.title, selected == Some(hit.path.as_str()), !busy) {
                                    return Some((
                                        Job::Open {
                                            path: hit.path.clone(),
                                            anchor: None,
                                        },
                                        Pending::Load,
                                    ));
                                }
                                let caption = if hit.snippet.is_empty() {
                                    &hit.path
                                } else {
                                    &hit.snippet
                                };
                                ui.add(
                                    Label::new(RichText::new(caption).color(MUTED).size(12.0))
                                        .truncate(),
                                );
                                ui.add_space(6.0);
                            }
                        } else {
                            let entries = self.directory.entries.iter().filter(|entry| {
                                !wide
                                    || self.directory.path != self.root
                                    || entry.kind == Kind::File
                            });
                            if entries.clone().next().is_none() {
                                ui.label("이 폴더에 문서가 없습니다.");
                            }
                            for entry in entries {
                                let is_folder = entry.kind == Kind::Directory;
                                let label = if is_folder {
                                    format!("›  {}", entry.name)
                                } else if self.has_draft_for(&entry.path) {
                                    format!("{} · 초안", entry.name)
                                } else {
                                    entry.name.clone()
                                };
                                if row(ui, &label, selected == Some(entry.path.as_str()), !busy) {
                                    let job = if is_folder {
                                        Job::Directory(entry.path.clone())
                                    } else {
                                        Job::Open {
                                            path: entry.path.clone(),
                                            anchor: None,
                                        }
                                    };
                                    return Some((job, Pending::Load));
                                }
                            }
                        }
                        None
                    })
                    .inner
            })
            .inner
    }

    fn new_folder_form(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut folder_action = None;
        banner_frame(BANNER_BG, BORDER).show(ui, |ui| {
            ui.label(RichText::new("새 폴더").size(12.0).color(MUTED));
            ui.add_enabled(
                !busy,
                TextEdit::singleline(&mut self.new_folder_name)
                    .desired_width(ui.available_width())
                    .hint_text("폴더 이름"),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !busy && !self.new_folder_name.trim().is_empty(),
                        Button::new("만들기"),
                    )
                    .clicked()
                {
                    match normalize_new_directory_path(&self.directory.path, &self.new_folder_name)
                    {
                        Ok(path) => {
                            folder_action = Some((
                                Job::CreateDirectory {
                                    path,
                                    directory: self.directory.path.clone(),
                                },
                                Pending::Create,
                            ));
                        }
                        Err(err) => {
                            self.create_error =
                                Some(error_message(&err, true, Some(&Pending::Create)));
                        }
                    }
                }
                if ui.add_enabled(!busy, Button::new("취소")).clicked() {
                    self.creating_folder = false;
                    self.create_error = None;
                }
            });
        });
        folder_action
    }

    fn trash_box(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut restore_action = None;
        banner_frame(BANNER_BG, BORDER).show(ui, |ui| {
            ui.label(
                RichText::new(format!("휴지통 · {}건", self.trash_entries.len()))
                    .size(12.0)
                    .color(WARNING),
            );
            if self.trash_entries.is_empty() {
                ui.label(
                    RichText::new("휴지통이 비어 있습니다.")
                        .size(12.0)
                        .color(MUTED),
                );
            }
            for entry in &self.trash_entries {
                ui.horizontal(|ui| {
                    ui.add(
                        Label::new(RichText::new(&entry.original_path).size(12.0).color(TEXT))
                            .truncate(),
                    );
                    if ui.add_enabled(!busy, Button::new("복원")).clicked() {
                        restore_action = Some((
                            Job::RestoreTrash {
                                trashed_path: entry.trashed_path.clone(),
                                directory: self.directory.path.clone(),
                            },
                            Pending::Load,
                        ));
                    }
                });
            }
        });
        restore_action
    }

    fn new_note_form(&mut self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        let input_id = Id::unique("new-note-name");
        banner_frame(BANNER_BG, BORDER).show(ui, |ui| {
            ui.label(RichText::new("새 Markdown 노트").size(12.0).color(MUTED));
            let response = ui.add_enabled(
                !busy,
                TextEdit::singleline(&mut self.new_note_name)
                    .id(input_id)
                    .desired_width(ui.available_width())
                    .hint_text("이름 (예: 회의 메모)"),
            );
            if self.focus_new_note {
                self.focus_new_note = false;
                ui.memory_mut(|memory| memory.request_focus(input_id));
            }
            let enter =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
            if escape {
                self.creating_note = false;
                self.create_error = None;
                return;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let submit = ui
                    .add_enabled(
                        !busy && !self.new_note_name.trim().is_empty(),
                        Button::new("만들기"),
                    )
                    .clicked();
                if (submit || enter) && !busy {
                    match normalize_new_note_path(&self.directory.path, &self.new_note_name) {
                        Ok(path) => {
                            let title = name(&path).trim_end_matches(".md");
                            let content = format!("# {title}\n\n");
                            action = Some((
                                Job::Create {
                                    path,
                                    content,
                                    directory: self.directory.path.clone(),
                                },
                                Pending::Create,
                            ));
                        }
                        Err(error) => {
                            self.create_error =
                                Some(error_message(&error, true, Some(&Pending::Create)));
                        }
                    }
                }
                if ui.add_enabled(!busy, Button::new("취소")).clicked() {
                    self.creating_note = false;
                    self.create_error = None;
                }
            });
            if let Some(error) = &self.create_error {
                ui.colored_label(ERROR, RichText::new(error).size(12.0));
            }
        });
        action
    }

    fn saved_drafts_box(&self, ui: &mut egui::Ui, busy: bool) -> Option<(Job, Pending)> {
        let mut action = None;
        banner_frame(BANNER_BG, BORDER).show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "보관된 로컬 초안 · {}건",
                    self.saved_draft_paths.len()
                ))
                .size(12.0)
                .color(WARNING),
            );
            for path in &self.saved_draft_paths {
                let selected = self
                    .document
                    .as_ref()
                    .is_some_and(|session| session.document.path == *path);
                if ui
                    .add_enabled(
                        !busy,
                        Button::selectable(selected, RichText::new(path).size(12.0))
                            .min_size(egui::vec2(ui.available_width(), 24.0))
                            .truncate(),
                    )
                    .on_hover_text(path)
                    .clicked()
                {
                    action = Some((
                        Job::Open {
                            path: path.clone(),
                            anchor: None,
                        },
                        Pending::Load,
                    ));
                }
            }
        });
        action
    }

    fn document_pane(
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
        let mut clicked_link: Option<ResolvedLink> = None;
        let mut chosen_candidate: Option<(String, LinkTargetKind, Option<String>)> = None;
        let mut close_disambiguation = false;
        let mut close_attachment = false;
        let mut open_attachment_external = false;
        let mut clicked_backlink: Option<(String, Option<String>)> = None;
        let mut move_action: Option<(String, String)> = None;
        let mut trash_action: Option<String> = None;

        egui::CentralPanel::default()
            .frame(panel_frame(CANVAS, 25))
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
                        ui.label(RichText::new(hint).color(MUTED));
                    });
                    return;
                };

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&session.document.path).color(ACCENT));
                    if let Some(anchor) = &session.active_anchor {
                        ui.label(RichText::new(format!("#{anchor}")).color(WARNING));
                    }
                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Markdown 복사").clicked() {
                            ui.ctx().copy_text(session.draft.clone());
                        }
                        if can_edit {
                            let can_save = session.can_save(can_edit, busy, ime_composing);
                            let save_label = if session.save_state == SaveState::Saving {
                                "저장 중…".to_owned()
                            } else {
                                format!("저장 ({})", crate::platform::shortcut_label("S"))
                            };
                            if ui.add_enabled(can_save, Button::new(save_label)).clicked() {
                                should_save = true;
                            }
                            let edit_allowed = session.recovered_draft.is_none();
                            if ui
                                .add_enabled(
                                    edit_allowed,
                                    Button::selectable(session.mode == ViewMode::Edit, "편집"),
                                )
                                .clicked()
                            {
                                session.mode = ViewMode::Edit;
                                self.focus_editor = true;
                            }
                            if ui
                                .add(Button::selectable(session.mode == ViewMode::Read, "열람"))
                                .clicked()
                            {
                                session.mode = ViewMode::Read;
                            }
                            if ui.add_enabled(!busy, Button::new("휴지통")).clicked() {
                                trash_action = Some(session.document.path.clone());
                            }
                            if ui
                                .add_enabled(!busy, Button::selectable(self.moving_note, "이동"))
                                .clicked()
                            {
                                self.moving_note = !self.moving_note;
                                if self.moving_note {
                                    self.move_target_path = session.document.path.clone();
                                }
                            }
                        }
                    });
                });

                if self.moving_note && can_edit {
                    ui.add_space(6.0);
                    banner_frame(BANNER_BG, BORDER).show(ui, |ui| {
                        ui.label(
                            RichText::new("노트 이동·이름 변경 (허용 범위 내 링크 자동 갱신)")
                                .size(12.5)
                                .color(MUTED),
                        );
                        ui.horizontal(|ui| {
                            ui.add_enabled(
                                !busy,
                                TextEdit::singleline(&mut self.move_target_path)
                                    .desired_width((ui.available_width() - 140.0).max(160.0)),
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

                if can_edit {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        let (status_text, status_color) = match session.save_state {
                            SaveState::Clean => ("저장됨", ACCENT),
                            SaveState::Dirty => ("저장되지 않은 변경", WARNING),
                            SaveState::Saving => ("저장 중…", MUTED),
                            SaveState::Conflict => ("외부 변경 충돌", ERROR),
                            SaveState::Error => ("저장 실패", ERROR),
                        };
                        ui.label(RichText::new(status_text).size(12.5).color(status_color));
                        if ime_composing {
                            ui.label(RichText::new("· 한글 입력 조합 중").size(12.5).color(MUTED));
                        } else {
                            let backup_text = match session.backup_state {
                                DraftBackupState::Idle => None,
                                DraftBackupState::Pending => Some("· 로컬 초안 저장 대기"),
                                DraftBackupState::Saved => Some("· 로컬 초안 보관됨"),
                                DraftBackupState::Error => Some("· 로컬 초안 저장 실패"),
                            };
                            if let Some(backup_text) = backup_text {
                                ui.label(RichText::new(backup_text).size(12.5).color(MUTED));
                            }
                        }
                        let short_hash: String = session.document.hash.chars().take(19).collect();
                        ui.label(RichText::new(format!("· {short_hash}…")).size(12.0).color(MUTED));
                    });
                }

                if let Some(notice) = &self.link_notice {
                    ui.add_space(6.0);
                    banner_frame(BANNER_BG, WARNING).show(ui, |ui| {
                        ui.label(RichText::new(notice).size(13.0).color(WARNING));
                    });
                }

                if let Some(disambiguation) = &self.disambiguation {
                    ui.add_space(8.0);
                    banner_frame(BANNER_BG, WARNING).show(ui, |ui| {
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
                                .color(WARNING),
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
                                    .color(MUTED),
                            );
                        }
                        ui.add_space(4.0);
                        for candidate in &disambiguation.candidates {
                            if ui
                                .add_enabled(
                                    !busy,
                                    Button::new(RichText::new(candidate).color(ACCENT))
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
                        if conflict { CONFLICT_BG } else { BANNER_BG },
                        if conflict { ERROR } else { WARNING },
                    )
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(if conflict {
                                "서버 변경과 충돌하는 로컬 초안이 있습니다."
                            } else {
                                "저장하지 않은 로컬 초안이 있습니다."
                            })
                            .strong()
                            .color(if conflict { ERROR } else { WARNING }),
                        );
                        ui.label(
                            RichText::new(if conflict {
                                "디스크 원본을 보존했습니다. 초안을 자동 적용하지 않았습니다. 내용을 확인한 뒤 열거나 폐기하세요."
                            } else {
                                "앱을 다시 열어 이전 초안을 찾았습니다. 이어서 작성하거나 폐기할 수 있습니다."
                            })
                            .size(13.0)
                            .color(TEXT),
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
                    banner_frame(CONFLICT_BG, ERROR).show(ui, |ui| {
                        ui.label(
                            RichText::new("서버의 문서가 먼저 변경되었습니다.")
                                .strong()
                                .color(ERROR),
                        );
                        ui.label(
                            RichText::new(
                                "현재 초안은 화면과 로컬 저장소에 보존됩니다. 자동으로 덮어쓰지 않습니다.",
                            )
                            .size(13.0)
                            .color(TEXT),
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
                    banner_frame(CONFLICT_BG, ERROR).show(ui, |ui| {
                        ui.label(RichText::new("저장하지 못했습니다.").strong().color(ERROR));
                        ui.label(RichText::new(save_error).size(13.0).color(TEXT));
                        ui.add_space(4.0);
                        if ui
                            .add_enabled(!busy, Button::new("저장 다시 시도"))
                            .clicked()
                        {
                            should_save = true;
                        }
                    });
                }

                ui.add_space(10.0);
                let title = name(&session.document.path).trim_end_matches(".md");
                ui.label(RichText::new(title).size(28.0).strong());
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(10.0);

                let editing = can_edit
                    && session.mode == ViewMode::Edit
                    && session.recovered_draft.is_none();

                if editing {
                    let editor_id = Id::unique(("markdown-editor", &session.document.path));
                    let min_height = (ui.available_height() - 8.0).max(200.0);
                    egui::Frame::new()
                        .fill(EDITOR_BG)
                        .stroke(Stroke::new(1.0, BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ScrollArea::vertical()
                                .id_salt(("editor-scroll", &session.document.path))
                                .show(ui, |ui| {
                                    let response = ui.add_sized(
                                        [ui.available_width(), min_height - 24.0],
                                        TextEdit::multiline(&mut session.draft)
                                            .id(editor_id)
                                            .frame(egui::Frame::NONE)
                                            .font(egui::FontId::proportional(15.5))
                                            .desired_width(f32::INFINITY)
                                            .lock_focus(true),
                                    );
                                    if self.focus_editor {
                                        self.focus_editor = false;
                                        ui.memory_mut(|memory| memory.request_focus(editor_id));
                                    }
                                    if response.changed() {
                                        draft_changed = true;
                                    }
                                });
                        });
                } else {
                    let display = session.draft.as_str();
                    let body = if display.starts_with("---\n") || display.starts_with("---\r\n") {
                        display
                    } else {
                        display
                            .strip_prefix(&format!("# {title}\n"))
                            .map_or(display, |rest| rest.trim_start_matches('\n'))
                    };
                    let links_slice: &[ResolvedLink] = session
                        .metadata
                        .as_ref()
                        .map_or(&[], |meta| meta.links.as_slice());
                    let active_anchor = session.active_anchor.clone();
                    let mut scrolled = false;

                    ScrollArea::vertical()
                        .id_salt(("reader-scroll", &session.document.path))
                        .show(ui, |ui| {
                            render_markdown_body(
                                ui,
                                body,
                                links_slice,
                                active_anchor.as_deref(),
                                session.scroll_to_anchor,
                                busy,
                                &mut scrolled,
                                &mut clicked_link,
                            );

                            if let Some(meta) = &session.metadata {
                                if !meta.links.is_empty() {
                                    ui.add_space(16.0);
                                    ui.separator();
                                    ui.add_space(8.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "연결 및 첨부 · {}건",
                                            meta.links.len()
                                        ))
                                        .size(14.0)
                                        .strong()
                                        .color(MUTED),
                                    );
                                    ui.add_space(6.0);
                                    ui.horizontal_wrapped(|ui| {
                                        for link in &meta.links {
                                            if render_link_chip(ui, link, busy) {
                                                clicked_link = Some(link.clone());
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
                                        .color(MUTED),
                                );
                                ui.add_space(6.0);
                                if meta.backlinks.is_empty() {
                                    ui.label(
                                        RichText::new("이 문서를 참조하는 노트가 없습니다.")
                                            .size(13.0)
                                            .color(MUTED),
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
                                                Button::new(RichText::new(label).color(ACCENT))
                                                    .min_size(egui::vec2(0.0, 26.0)),
                                            )
                                            .clicked()
                                        {
                                            clicked_backlink = Some((backlink.path.clone(), None));
                                        }
                                    }
                                }
                            }
                        });
                    if scrolled {
                        session.scroll_to_anchor = false;
                    }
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
        } else if let Some((path, kind, anchor)) = chosen_candidate {
            action = self.open_target(path, kind, anchor);
        } else if let Some(link) = clicked_link {
            action = self.activate_link(&link);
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
