mod attachment_viewer;
mod editor_assist;
mod markdown_toolbar;
mod markdown_view;
mod replies;
mod session;
mod syntax_highlight;
#[cfg(test)]
mod tests;
mod theme;
mod ui;
mod ui_document;
mod ui_inspector;
mod ui_list;
mod ui_sync;

use std::{path::PathBuf, sync::mpsc::TryRecvError};

use eframe::egui::{self, ImeEvent};
use zeroize::Zeroizing;

use crate::{
    LaunchOption, ThemeMode,
    api::{
        Directory, Entry, Error, GroundedDraft, LinkTargetKind, Match, ObjectDetail, ObjectSummary,
        TrashEntry,
    },
    attachments::AttachmentCache,
    drafts::DraftStore,
    platform,
    sync::SyncStatusSnapshot,
    workspace::{INTRO_PATH, Job, Reply, Worker, WorkspaceMode},
};

use self::{
    attachment_viewer::AttachmentPreview,
    replies::folders,
    session::DocumentSession,
    theme::{apply_theme_mode, panel_frame, surfaces},
};

pub(crate) use self::session::SaveState;
#[cfg(test)]
pub(crate) use self::{
    editor_assist::{
        apply_wikilink_completion, collect_wikilink_candidates, detect_unclosed_wikilink,
        find_matches_char_ranges, replace_all_matches, replace_single_match,
    },
    markdown_toolbar::{MarkdownTool, apply_markdown_tool},
    markdown_view::{
        anchor_matches, build_inline_styled_job, summarize_live_markdown, toggle_task_line_in_draft,
    },
    syntax_highlight::highlight_markdown_editor_job,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InspectorTab {
    Outline = 0,
    AiDraft = 1,
    Objects = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LoginTab {
    LocalVault,
    Server,
}

pub(crate) struct App {
    first_frame: bool,
    theme_mode: ThemeMode,
    worker: Worker,
    drafts: Option<DraftStore>,
    attachments: Option<AttachmentCache>,
    login_tab: LoginTab,
    vault_path: String,
    address: String,
    account: String,
    key: Zeroizing<String>,
    workspace: Option<Workspace>,
    pending: Option<Pending>,
    error: Option<String>,
    ime_composing: bool,
}

impl Drop for App {
    fn drop(&mut self) {
        self.flush_draft_now();
    }
}

pub(crate) struct Workspace {
    origin: String,
    account: String,
    can_edit: bool,
    root: String,
    root_folders: Vec<Entry>,
    mode: WorkspaceMode,
    directory: Directory,
    document: Option<DocumentSession>,
    disambiguation: Option<Disambiguation>,
    active_attachment: Option<AttachmentPreview>,
    link_notice: Option<String>,
    query: String,
    search: Option<Search>,
    last_search: Option<Search>,
    saved_draft_paths: Vec<String>,
    creating_note: bool,
    new_note_name: String,
    create_error: Option<String>,
    creating_folder: bool,
    new_folder_name: String,
    moving_note: bool,
    move_target_path: String,
    duplicating_note: bool,
    duplicate_target_path: String,
    moving_folder: bool,
    move_folder_target_path: String,
    showing_trash: bool,
    trash_entries: Vec<TrashEntry>,
    showing_sync: bool,
    sync_status: SyncStatusSnapshot,
    sync_address: String,
    sync_account: String,
    sync_key: Zeroizing<String>,
    sync_device_name: String,
    sync_error: Option<String>,
    inspector_tab: Option<InspectorTab>,
    ai_query: String,
    ai_draft: Option<GroundedDraft>,
    ai_draft_body: String,
    ai_target_path: String,
    ai_error: Option<String>,
    objects_list: Vec<ObjectSummary>,
    objects_loaded_once: bool,
    selected_object: Option<ObjectDetail>,
    objects_error: Option<String>,
    find_replace: editor_assist::EditorFindState,
    focus_new_note: bool,
    focus_editor: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Disambiguation {
    pub label: String,
    pub target_kind: LinkTargetKind,
    pub anchor: Option<String>,
    pub candidates: Vec<String>,
}

#[derive(Clone)]
struct Search {
    query: String,
    results: Vec<Match>,
}

pub(crate) enum Pending {
    Login,
    Load,
    Search(String),
    Create,
    Save { path: String },
    AiDraft,
    Objects,
    Sync,
    Logout,
}

impl App {
    #[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
    pub fn new(ctx: &egui::Context, launch: LaunchOption) -> std::io::Result<Self> {
        Self::new_with_theme(ctx, launch, ThemeMode::Dark)
    }

    pub fn new_with_theme(
        ctx: &egui::Context,
        launch: LaunchOption,
        theme_mode: ThemeMode,
    ) -> std::io::Result<Self> {
        apply_theme_mode(ctx, theme_mode);
        let initial_vault = match &launch {
            LaunchOption::LocalVault(path) => path.to_string_lossy().into_owned(),
            _ => platform::load_last_vault_path()
                .or_else(platform::default_standalone_vault_dir)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        let mut app = Self {
            first_frame: true,
            theme_mode,
            worker: Worker::start(ctx.clone())?,
            drafts: DraftStore::default_location(),
            attachments: AttachmentCache::default_location(),
            login_tab: LoginTab::LocalVault,
            vault_path: initial_vault,
            address: "127.0.0.1:3000".into(),
            account: String::new(),
            key: Zeroizing::new(String::new()),
            workspace: None,
            pending: None,
            error: None,
            ime_composing: false,
        };
        match launch {
            LaunchOption::Demo => app.dispatch(Job::Demo, Pending::Login),
            LaunchOption::LocalVault(vault_path) => {
                app.dispatch(Job::OpenLocalVault { vault_path }, Pending::Login);
            }
            LaunchOption::Picker => {}
        }
        Ok(app)
    }

    pub(super) fn reset_default_vault_path(&mut self) {
        if let Some(path) = platform::default_standalone_vault_dir() {
            self.vault_path = path.to_string_lossy().into_owned();
        }
    }

    pub(super) fn open_local_vault(&mut self) {
        let trimmed = self.vault_path.trim();
        if trimmed.is_empty() {
            self.error = Some("로컬 Vault 경로를 입력해 주세요.".into());
            return;
        }
        self.key = Zeroizing::new(String::new());
        self.dispatch(
            Job::OpenLocalVault {
                vault_path: PathBuf::from(trimmed),
            },
            Pending::Login,
        );
    }

    fn dispatch(&mut self, job: Job, pending: Pending) {
        if !matches!(job, Job::Save { .. }) {
            self.flush_draft_now();
        }
        self.error = None;
        if let Some(workspace) = &mut self.workspace {
            if matches!(pending, Pending::Save { .. })
                && let Some(session) = &mut workspace.document
            {
                session.save_state = SaveState::Saving;
                session.save_error = None;
            }
            if matches!(pending, Pending::Create) {
                workspace.create_error = None;
            }
        }
        if self.worker.jobs.send(job).is_ok() {
            self.pending = Some(pending);
        } else {
            if let Some(workspace) = &mut self.workspace
                && let Some(session) = &mut workspace.document
                && session.save_state == SaveState::Saving
            {
                session.save_state = SaveState::Error;
                session.save_error = Some("요청을 보낼 수 없습니다. 앱을 다시 열어 주세요.".into());
            }
            self.error = Some("요청을 보낼 수 없습니다. 앱을 다시 열어 주세요.".into());
        }
    }

    fn flush_draft_now(&mut self) {
        if let Some(workspace) = &mut self.workspace {
            workspace.persist_active_draft(self.drafts.as_ref());
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let reply = match self.worker.replies.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                if self.pending.take().is_some() {
                    self.error = Some("연결 작업이 중단됐습니다. 앱을 다시 열어 주세요.".into());
                }
                return;
            }
        };
        let pending = self.pending.take();
        match reply {
            Ok(Reply::Workspace {
                origin,
                account,
                can_edit,
                directory,
                mode,
            }) => {
                let is_demo = matches!(mode, WorkspaceMode::Demo);
                let is_standalone = matches!(mode, WorkspaceMode::Standalone { .. });
                let mut workspace = Workspace::with_mode(
                    origin,
                    account,
                    can_edit,
                    directory,
                    mode,
                    self.drafts.as_ref(),
                );
                let open_intro = (is_demo || is_standalone)
                    && workspace.saved_draft_paths.is_empty()
                    && workspace
                        .directory
                        .entries
                        .iter()
                        .any(|entry| entry.path == INTRO_PATH);
                let first_draft = (is_demo || is_standalone)
                    .then(|| workspace.saved_draft_paths.first().cloned())
                    .flatten();
                workspace.refresh_draft_index(self.drafts.as_ref());
                self.workspace = Some(workspace);
                if let Some(path) = first_draft {
                    self.dispatch(Job::Open { path, anchor: None }, Pending::Load);
                } else if open_intro {
                    self.dispatch(
                        Job::Open {
                            path: INTRO_PATH.into(),
                            anchor: None,
                        },
                        Pending::Load,
                    );
                }
            }
            Ok(Reply::LoggedOut) => self.workspace = None,
            Ok(Reply::Attachment {
                attachment,
                launch_external,
            }) => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.apply_attachment(
                        attachment,
                        launch_external,
                        Some(ctx),
                        self.attachments.as_ref(),
                    );
                }
            }
            Ok(reply) => {
                if let Some(workspace) = &mut self.workspace {
                    workspace.apply(reply, pending, self.drafts.as_ref());
                }
            }
            Err(error) => {
                let logged_in = self.workspace.is_some();
                if matches!(pending, Some(Pending::Sync)) {
                    if let Some(workspace) = &mut self.workspace {
                        if error == Error::LoginRequired {
                            workspace.sync_status.auth_expired = true;
                            workspace.sync_error = Some(
                                "동기화 인증이 만료됐거나 폐기됐습니다. 중앙 서버에 다시 연결하세요."
                                    .into(),
                            );
                        } else {
                            workspace.sync_error =
                                Some(error_message(&error, logged_in, pending.as_ref()));
                        }
                    }
                    return;
                }
                if error == Error::LoginRequired || matches!(pending, Some(Pending::Logout)) {
                    self.flush_draft_now();
                    self.workspace = None;
                    self.error = Some(error_message(&error, logged_in, pending.as_ref()));
                    return;
                }
                if let Some(workspace) = &mut self.workspace {
                    match (&pending, &error) {
                        (Some(Pending::Create), _) => {
                            workspace.create_error =
                                Some(error_message(&error, logged_in, pending.as_ref()));
                            return;
                        }
                        (Some(Pending::AiDraft), _) => {
                            workspace.ai_error =
                                Some(error_message(&error, logged_in, pending.as_ref()));
                            return;
                        }
                        (Some(Pending::Objects), _) => {
                            workspace.objects_error =
                                Some(error_message(&error, logged_in, pending.as_ref()));
                            return;
                        }
                        (Some(Pending::Save { path }), _) => {
                            workspace.apply_save_error(
                                path,
                                &error,
                                error_message(&error, logged_in, pending.as_ref()),
                                self.drafts.as_ref(),
                            );
                            return;
                        }
                        _ => {}
                    }
                }
                self.error = Some(error_message(&error, logged_in, pending.as_ref()));
            }
        }
    }

    fn update_ime_state(&mut self, ui: &egui::Ui) {
        ui.input(|input| {
            for event in &input.events {
                if let egui::Event::Ime(ime) = event {
                    match ime {
                        ImeEvent::Preedit { text, .. } => self.ime_composing = !text.is_empty(),
                        ImeEvent::Commit(_) => self.ime_composing = false,
                        _ => {}
                    }
                }
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.first_frame) {
            crate::launch_log::record(format_args!("first UI frame"));
        }
        self.receive(ui.ctx());
        self.update_ime_state(ui);
        if ui.input(|input| input.viewport().close_requested()) {
            self.flush_draft_now();
        }
        let Some(workspace) = &mut self.workspace else {
            let canvas = surfaces(ui.ctx()).canvas;
            let _pick_folder = egui::CentralPanel::default()
                .frame(panel_frame(canvas, 26))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.login(ui))
                });
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if _pick_folder.inner.inner {
                let current = std::path::Path::new(self.vault_path.trim());
                let mut dialog = rfd::FileDialog::new()
                    .set_parent(_frame)
                    .set_title("Vault 폴더 선택")
                    .set_can_create_directories(true);
                if let Some(dir) = current.ancestors().find(|dir| dir.is_dir()) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(path) = dialog.pick_folder() {
                    self.vault_path = path.to_string_lossy().into_owned();
                    self.error = None;
                }
                ui.ctx().request_repaint();
            }
            return;
        };
        workspace.tick_draft_backup(ui.ctx(), self.drafts.as_ref());
        let busy = self.pending.is_some();
        let action = workspace.show(
            ui,
            busy,
            self.ime_composing,
            self.error.as_deref(),
            self.drafts.as_ref(),
            self.attachments.as_ref(),
        );
        if let Some((job, pending)) = action {
            self.dispatch(job, pending);
        }
    }
}

impl Workspace {
    #[cfg(test)]
    pub(crate) fn new(
        origin: String,
        account: String,
        can_edit: bool,
        directory: Directory,
        demo: bool,
        drafts: Option<&DraftStore>,
    ) -> Self {
        let mode = if demo {
            WorkspaceMode::Demo
        } else {
            WorkspaceMode::Server
        };
        Self::with_mode(origin, account, can_edit, directory, mode, drafts)
    }

    pub(crate) fn with_mode(
        origin: String,
        account: String,
        can_edit: bool,
        directory: Directory,
        mode: WorkspaceMode,
        drafts: Option<&DraftStore>,
    ) -> Self {
        let saved_draft_paths = if can_edit {
            drafts
                .map(|store| store.list_paths(&origin, &account))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Self {
            origin,
            account,
            can_edit,
            root: directory.path.clone(),
            root_folders: folders(&directory),
            mode,
            directory,
            document: None,
            disambiguation: None,
            active_attachment: None,
            link_notice: None,
            query: String::new(),
            search: None,
            last_search: None,
            saved_draft_paths,
            creating_note: false,
            new_note_name: String::new(),
            create_error: None,
            creating_folder: false,
            new_folder_name: String::new(),
            moving_note: false,
            move_target_path: String::new(),
            duplicating_note: false,
            duplicate_target_path: String::new(),
            moving_folder: false,
            move_folder_target_path: String::new(),
            showing_trash: false,
            trash_entries: Vec::new(),
            showing_sync: false,
            sync_status: SyncStatusSnapshot::default(),
            sync_address: "127.0.0.1:3000".into(),
            sync_account: "editor".into(),
            sync_key: Zeroizing::new(String::new()),
            sync_device_name: format!("KnowledgeOS-{}", std::env::consts::OS),
            sync_error: None,
            inspector_tab: None,
            ai_query: String::new(),
            ai_draft: None,
            ai_draft_body: String::new(),
            ai_target_path: String::new(),
            ai_error: None,
            objects_list: Vec::new(),
            objects_loaded_once: false,
            selected_object: None,
            objects_error: None,
            find_replace: editor_assist::EditorFindState::default(),
            focus_new_note: false,
            focus_editor: false,
        }
    }
}

fn error_message(error: &Error, logged_in: bool, pending: Option<&Pending>) -> String {
    let detail = match error {
        Error::Address => {
            "서버는 HTTPS 주소를, 로컬 실행은 127.0.0.1:3000 형식으로 입력하세요.".into()
        }
        Error::Connection => {
            "서버에 연결할 수 없습니다. 주소와 Axum 실행 상태를 확인하세요.".into()
        }
        Error::Timeout => "서버 응답 시간이 초과됐습니다. 다시 시도하세요.".into(),
        Error::LoginRequired if logged_in => "세션이 만료됐습니다. 다시 연결하세요.".into(),
        Error::LoginRequired => "계정과 비밀번호 또는 로그인 키를 확인하세요.".into(),
        Error::Forbidden => "계정의 접근 권한과 서버의 trusted origin 설정을 확인하세요.".into(),
        Error::Conflict { .. } => {
            "서버의 문서가 먼저 변경되었습니다. 디스크 원본과 로컬 초안이 모두 보존됩니다.".into()
        }
        Error::AlreadyExists => "같은 이름의 문서나 폴더가 이미 있습니다.".into(),
        Error::InvalidPath => {
            "노트 이름에 '/', '\\', '%', 숨김 점(.) 시작이나 대문자 '.MD'는 사용할 수 없습니다."
                .into()
        }
        Error::Http(status) => format!("요청을 처리할 수 없습니다. (HTTP {})", status.as_u16()),
        Error::Response => "응답 형식이 올바르지 않거나 크기 제한을 초과했습니다.".into(),
        Error::LocalCore(message) => message.clone(),
    };
    if matches!(pending, Some(Pending::Logout)) && *error != Error::LoginRequired {
        format!("앱에서 연결을 닫았습니다. 서버 세션 종료 확인 실패. {detail}")
    } else {
        detail
    }
}
