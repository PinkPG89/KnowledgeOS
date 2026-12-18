use std::{
    path::PathBuf,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Button, Color32, CornerRadius, Id, ImeEvent, Label, Layout, Margin, RichText, ScrollArea,
    Stroke, TextEdit,
};
use zeroize::Zeroizing;

use crate::{
    api::{
        AttachmentData, Directory, Document, DocumentMetadata, Entry, Error, Kind, LinkStatus,
        LinkTargetKind, Match, ResolvedLink, TrashEntry, normalize_new_directory_path,
        normalize_new_note_path,
    },
    attachments::{AttachmentCache, decode_png_rgba, open_with_system_viewer},
    drafts::{Draft, DraftStore},
    workspace::{INTRO_PATH, Job, Reply, Worker, name, parent},
};

const CANVAS: Color32 = Color32::from_rgb(17, 25, 29);
const SIDEBAR: Color32 = Color32::from_rgb(22, 32, 36);
const LIST: Color32 = Color32::from_rgb(26, 37, 41);
const EDITOR_BG: Color32 = Color32::from_rgb(20, 30, 34);
const BANNER_BG: Color32 = Color32::from_rgb(31, 45, 49);
const CONFLICT_BG: Color32 = Color32::from_rgb(52, 33, 32);
const BORDER: Color32 = Color32::from_rgb(53, 68, 72);
const ACCENT: Color32 = Color32::from_rgb(180, 229, 207);
const SELECTION: Color32 = Color32::from_rgb(41, 70, 61);
const TEXT: Color32 = Color32::from_rgb(233, 241, 236);
const MUTED: Color32 = Color32::from_rgb(171, 191, 189);
const WARNING: Color32 = Color32::from_rgb(245, 206, 134);
const ERROR: Color32 = Color32::from_rgb(255, 170, 151);

const DRAFT_DEBOUNCE: Duration = Duration::from_millis(300);

pub(crate) struct App {
    worker: Worker,
    drafts: Option<DraftStore>,
    attachments: Option<AttachmentCache>,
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
    demo: bool,
    directory: Directory,
    document: Option<DocumentSession>,
    disambiguation: Option<Disambiguation>,
    active_attachment: Option<AttachmentPreview>,
    link_notice: Option<String>,
    query: String,
    search: Option<Search>,
    saved_draft_paths: Vec<String>,
    creating_note: bool,
    new_note_name: String,
    create_error: Option<String>,
    creating_folder: bool,
    new_folder_name: String,
    moving_note: bool,
    move_target_path: String,
    showing_trash: bool,
    trash_entries: Vec<TrashEntry>,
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

struct AttachmentPreview {
    data: AttachmentData,
    texture: Option<egui::TextureHandle>,
    saved_path: Option<PathBuf>,
    notice: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Read,
    Edit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveState {
    Clean,
    Dirty,
    Saving,
    Conflict,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DraftBackupState {
    Idle,
    Pending,
    Saved,
    Error,
}

struct DocumentSession {
    document: Document,
    metadata: Option<DocumentMetadata>,
    active_anchor: Option<String>,
    scroll_to_anchor: bool,
    draft: String,
    draft_base_hash: String,
    mode: ViewMode,
    save_state: SaveState,
    save_error: Option<String>,
    recovered_draft: Option<Draft>,
    recovery_conflict: bool,
    backup_state: DraftBackupState,
    last_edit: Option<Instant>,
}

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
    Logout,
}

impl App {
    pub fn new(ctx: &egui::Context, demo: bool) -> std::io::Result<Self> {
        apply_theme(ctx);
        let mut app = Self {
            worker: Worker::start(ctx.clone())?,
            drafts: DraftStore::default_location(),
            attachments: AttachmentCache::default_location(),
            address: "127.0.0.1:3000".into(),
            account: String::new(),
            key: Zeroizing::new(String::new()),
            workspace: None,
            pending: None,
            error: None,
            ime_composing: false,
        };
        if demo {
            app.dispatch(Job::Demo, Pending::Login);
        }
        Ok(app)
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
                demo,
            }) => {
                let mut workspace = Workspace::new(
                    origin,
                    account,
                    can_edit,
                    directory,
                    demo,
                    self.drafts.as_ref(),
                );
                let open_intro = demo && workspace.saved_draft_paths.is_empty();
                let first_draft = demo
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

    fn login(&mut self, ui: &mut egui::Ui) {
        let width = 344.0_f32.min(ui.available_width());
        let left = ((ui.available_width() - width) / 2.0).max(0.0);
        let top = ((ui.available_height() - 364.0) / 2.0).max(12.0);
        let busy = self.pending.is_some();
        ui.add_space(top);
        ui.horizontal_top(|ui| {
            ui.add_space(left);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.label(RichText::new("KnowledgeOS").size(34.0).strong().color(TEXT));
                ui.label(
                    RichText::new("로컬 작업공간에 연결")
                        .size(16.0)
                        .color(MUTED),
                );
                ui.add_space(20.0);
                ui.add_enabled_ui(!busy, |ui| {
                    login_field(ui, "서버 주소", &mut self.address, false);
                    login_field(ui, "계정", &mut self.account, false);
                    let key = login_field(ui, "로그인 키", &mut self.key, true);
                    let enter =
                        key.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    let ready = !self.account.trim().is_empty() && !self.key.trim().is_empty();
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
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive(ui.ctx());
        self.update_ime_state(ui);
        if ui.input(|input| input.viewport().close_requested()) {
            self.flush_draft_now();
        }
        let Some(workspace) = &mut self.workspace else {
            egui::CentralPanel::default()
                .frame(panel_frame(CANVAS, 26))
                .show(ui, |ui| self.login(ui));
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

impl DocumentSession {
    #[allow(clippy::too_many_arguments)]
    fn open(
        document: Document,
        metadata: Option<DocumentMetadata>,
        anchor: Option<String>,
        mode: ViewMode,
        origin: &str,
        account: &str,
        can_edit: bool,
        drafts: Option<&DraftStore>,
    ) -> Self {
        let mut recovered_draft = None;
        let mut recovery_conflict = false;
        let mut backup_state = DraftBackupState::Idle;

        if can_edit
            && let Some(store) = drafts
            && let Some(stored) = store.load(origin, account, &document.path)
        {
            if stored.content == document.content {
                let _ = store.remove(origin, account, &document.path);
            } else {
                recovery_conflict = stored.base_hash != document.hash;
                recovered_draft = Some(stored);
                backup_state = DraftBackupState::Saved;
            }
        }

        let draft = document.content.clone();
        let draft_base_hash = document.hash.clone();
        let has_anchor = anchor.is_some();
        Self {
            document,
            metadata,
            active_anchor: anchor,
            scroll_to_anchor: has_anchor,
            draft,
            draft_base_hash,
            mode: if recovered_draft.is_some() {
                ViewMode::Read
            } else {
                mode
            },
            save_state: SaveState::Clean,
            save_error: None,
            recovered_draft,
            recovery_conflict,
            backup_state,
            last_edit: None,
        }
    }

    fn is_dirty(&self) -> bool {
        self.draft != self.document.content
    }

    fn can_save(&self, can_edit: bool, busy: bool, ime_composing: bool) -> bool {
        can_edit
            && !busy
            && !ime_composing
            && self.recovered_draft.is_none()
            && self.is_dirty()
            && self.save_state != SaveState::Saving
            && self.save_state != SaveState::Conflict
    }

    fn resume_recovered_draft(&mut self) {
        let Some(recovered) = self.recovered_draft.take() else {
            return;
        };
        let conflict = recovered.base_hash != self.document.hash;
        self.draft = recovered.content;
        self.draft_base_hash = recovered.base_hash;
        self.recovery_conflict = conflict;
        self.mode = ViewMode::Edit;
        if conflict {
            self.save_state = SaveState::Conflict;
            self.save_error = Some(
                "Mac 초안의 기준 hash와 서버 문서가 다릅니다. 자동으로 덮어쓰지 않습니다.".into(),
            );
        } else if self.is_dirty() {
            self.save_state = SaveState::Dirty;
            self.save_error = None;
        } else {
            self.save_state = SaveState::Clean;
            self.save_error = None;
        }
    }
}

impl Workspace {
    pub(crate) fn new(
        origin: String,
        account: String,
        can_edit: bool,
        directory: Directory,
        demo: bool,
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
            demo,
            directory,
            document: None,
            disambiguation: None,
            active_attachment: None,
            link_notice: None,
            query: String::new(),
            search: None,
            saved_draft_paths,
            creating_note: false,
            new_note_name: String::new(),
            create_error: None,
            creating_folder: false,
            new_folder_name: String::new(),
            moving_note: false,
            move_target_path: String::new(),
            showing_trash: false,
            trash_entries: Vec::new(),
            focus_new_note: false,
            focus_editor: false,
        }
    }

    fn refresh_draft_index(&mut self, drafts: Option<&DraftStore>) {
        self.saved_draft_paths = if self.can_edit {
            drafts
                .map(|store| store.list_paths(&self.origin, &self.account))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
    }

    pub(crate) fn persist_active_draft(&mut self, drafts: Option<&DraftStore>) {
        if !self.can_edit {
            return;
        }
        let Some(store) = drafts else {
            return;
        };
        let Some(session) = &mut self.document else {
            return;
        };
        if session.recovered_draft.is_some() {
            return;
        }
        if session.is_dirty() {
            let draft = Draft::new(
                &self.origin,
                &self.account,
                &session.document.path,
                &session.draft_base_hash,
                session.draft.clone(),
            );
            session.backup_state = match store.save(&draft) {
                Ok(()) => DraftBackupState::Saved,
                Err(_) => DraftBackupState::Error,
            };
            session.last_edit = None;
            self.refresh_draft_index(Some(store));
        } else if session.backup_state != DraftBackupState::Idle {
            let _ = store.remove(&self.origin, &self.account, &session.document.path);
            session.backup_state = DraftBackupState::Idle;
            session.last_edit = None;
            self.refresh_draft_index(Some(store));
        }
    }

    fn tick_draft_backup(&mut self, ctx: &egui::Context, drafts: Option<&DraftStore>) {
        if !self.can_edit {
            return;
        }
        let Some(session) = &self.document else {
            return;
        };
        if session.backup_state != DraftBackupState::Pending {
            return;
        }
        let Some(last_edit) = session.last_edit else {
            return;
        };
        let elapsed = last_edit.elapsed();
        if elapsed >= DRAFT_DEBOUNCE {
            self.persist_active_draft(drafts);
        } else {
            ctx.request_repaint_after(DRAFT_DEBOUNCE.saturating_sub(elapsed));
        }
    }

    pub(crate) fn apply(
        &mut self,
        reply: Reply,
        pending: Option<Pending>,
        drafts: Option<&DraftStore>,
    ) {
        match reply {
            Reply::Directory(directory) => {
                if directory.path == self.root {
                    self.root_folders = folders(&directory);
                }
                self.directory = directory;
                self.search = None;
                self.creating_note = false;
                self.create_error = None;
            }
            Reply::Search(results) => {
                if let Some(Pending::Search(query)) = pending {
                    self.search = Some(Search { query, results });
                    self.creating_note = false;
                    self.create_error = None;
                }
            }
            Reply::Document {
                document,
                metadata,
                anchor,
            } => {
                self.disambiguation = None;
                self.active_attachment = None;
                self.link_notice = None;
                self.document = Some(DocumentSession::open(
                    document,
                    metadata,
                    anchor,
                    ViewMode::Read,
                    &self.origin,
                    &self.account,
                    self.can_edit,
                    drafts,
                ));
                self.refresh_draft_index(drafts);
            }
            Reply::Created {
                document,
                metadata,
                directory,
            } => {
                if let Some(directory) = directory {
                    if directory.path == self.root {
                        self.root_folders = folders(&directory);
                    }
                    self.directory = directory;
                }
                self.creating_note = false;
                self.new_note_name.clear();
                self.create_error = None;
                self.search = None;
                self.disambiguation = None;
                self.active_attachment = None;
                self.link_notice = None;
                self.document = Some(DocumentSession::open(
                    document,
                    metadata,
                    None,
                    ViewMode::Edit,
                    &self.origin,
                    &self.account,
                    self.can_edit,
                    drafts,
                ));
                self.focus_editor = true;
                self.refresh_draft_index(drafts);
            }
            Reply::Saved {
                document,
                metadata,
                saved_content,
            } => {
                if let Some(session) = &mut self.document
                    && session.document.path == document.path
                {
                    let changed_during_save = session.draft != saved_content;
                    session.document = document;
                    if metadata.is_some() {
                        session.metadata = metadata;
                    }
                    session.draft_base_hash = session.document.hash.clone();
                    session.recovery_conflict = false;
                    session.save_error = None;
                    if changed_during_save {
                        session.save_state = SaveState::Dirty;
                        session.backup_state = DraftBackupState::Pending;
                        session.last_edit = Some(Instant::now());
                        self.persist_active_draft(drafts);
                    } else {
                        session.draft = session.document.content.clone();
                        session.save_state = SaveState::Clean;
                        session.backup_state = DraftBackupState::Idle;
                        session.last_edit = None;
                        if let Some(store) = drafts {
                            let _ =
                                store.remove(&self.origin, &self.account, &session.document.path);
                        }
                        self.refresh_draft_index(drafts);
                    }
                }
            }
            Reply::DirectoryCreated { path, directory } => {
                if let Some(directory) = directory {
                    if directory.path == self.root {
                        self.root_folders = folders(&directory);
                    }
                    self.directory = directory;
                }
                self.creating_folder = false;
                self.new_folder_name.clear();
                self.create_error = None;
                self.link_notice = Some(format!("새 폴더를 만들었습니다: {path}"));
            }
            Reply::Moved {
                result,
                document,
                metadata,
                directory,
            } => {
                if let Some(directory) = directory {
                    if directory.path == self.root {
                        self.root_folders = folders(&directory);
                    }
                    self.directory = directory;
                }
                self.moving_note = false;
                self.move_target_path.clear();
                let total_rewrites: usize = result.updated_links.iter().map(|u| u.rewrites).sum();
                self.link_notice = Some(if total_rewrites > 0 {
                    format!(
                        "'{}' → '{}' 이동 완료 (링크 {}건 자동 갱신)",
                        result.from, result.to, total_rewrites
                    )
                } else {
                    format!("'{}' → '{}' 이동 완료", result.from, result.to)
                });
                if let Some(doc) = document {
                    self.document = Some(DocumentSession::open(
                        doc,
                        metadata,
                        None,
                        ViewMode::Read,
                        &self.origin,
                        &self.account,
                        self.can_edit,
                        drafts,
                    ));
                    self.refresh_draft_index(drafts);
                }
            }
            Reply::Trashed {
                result,
                directory,
                trash,
            } => {
                if let Some(directory) = directory {
                    if directory.path == self.root {
                        self.root_folders = folders(&directory);
                    }
                    self.directory = directory;
                }
                if self
                    .document
                    .as_ref()
                    .is_some_and(|session| session.document.path == result.path)
                {
                    self.document = None;
                }
                self.trash_entries = trash;
                self.link_notice = Some(format!(
                    "'{}'을(를) 휴지통({})으로 보냈습니다.",
                    result.path, result.trashed_path
                ));
            }
            Reply::TrashList(entries) => {
                self.trash_entries = entries;
            }
            Reply::Restored {
                result,
                directory,
                trash,
            } => {
                if let Some(directory) = directory {
                    if directory.path == self.root {
                        self.root_folders = folders(&directory);
                    }
                    self.directory = directory;
                }
                self.trash_entries = trash;
                self.link_notice = Some(format!(
                    "휴지통에서 '{}'을(를) 복원했습니다.",
                    result.restored_path
                ));
            }
            _ => unreachable!("workspace receives only content updates"),
        }
    }

    pub(crate) fn apply_attachment(
        &mut self,
        attachment: AttachmentData,
        launch_external: bool,
        ctx: Option<&egui::Context>,
        cache: Option<&AttachmentCache>,
    ) {
        self.disambiguation = None;
        self.link_notice = None;
        let texture = if attachment.content_type == "image/png" {
            ctx.and_then(|ctx| {
                let (size, rgba) = decode_png_rgba(&attachment.bytes)?;
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                Some(ctx.load_texture(
                    format!("attachment:{}:{}", attachment.path, attachment.sha256),
                    image,
                    egui::TextureOptions::LINEAR,
                ))
            })
        } else {
            None
        };
        let mut preview = AttachmentPreview {
            data: attachment,
            texture,
            saved_path: None,
            notice: None,
            error: None,
        };
        if launch_external {
            self.open_attachment_externally(&mut preview, cache);
        }
        self.active_attachment = Some(preview);
    }

    fn open_attachment_externally(
        &self,
        preview: &mut AttachmentPreview,
        cache: Option<&AttachmentCache>,
    ) {
        let Some(store) = cache else {
            preview.error = Some("첨부 임시 저장 경로를 찾을 수 없습니다.".into());
            return;
        };
        match store.materialize(&self.origin, &self.account, &preview.data) {
            Ok(path) => {
                preview.saved_path = Some(path.clone());
                match open_with_system_viewer(&path) {
                    Ok(()) => {
                        preview.notice = Some(format!(
                            "시스템 뷰어로 열었습니다. 원본 바이트를 그대로 보존했습니다: {}",
                            path.display()
                        ));
                        preview.error = None;
                    }
                    Err(_) => {
                        preview.error = Some(format!(
                            "원본 파일을 저장했지만 시스템 뷰어를 실행하지 못했습니다: {}",
                            path.display()
                        ));
                    }
                }
            }
            Err(_) => {
                preview.error = Some("첨부 원본 파일을 로컬에 저장하지 못했습니다.".into());
            }
        }
    }

    fn activate_link(&mut self, link: &ResolvedLink) -> Option<(Job, Pending)> {
        self.link_notice = None;
        match link.status {
            LinkStatus::Unresolved => {
                self.disambiguation = None;
                self.link_notice = Some(format!(
                    "연결 대상 '{}'을(를) 현재 계정 권한 범위에서 찾지 못했습니다.",
                    link.target
                ));
                None
            }
            LinkStatus::Ambiguous => {
                self.disambiguation = Some(Disambiguation {
                    label: link.label.clone(),
                    target_kind: link.target_kind,
                    anchor: link.anchor.clone(),
                    candidates: link.candidates.clone(),
                });
                None
            }
            LinkStatus::Resolved => {
                self.disambiguation = None;
                let target_path = link.candidates.first()?.clone();
                self.open_target(target_path, link.target_kind, link.anchor.clone())
            }
        }
    }

    fn open_target(
        &mut self,
        path: String,
        target_kind: LinkTargetKind,
        anchor: Option<String>,
    ) -> Option<(Job, Pending)> {
        self.disambiguation = None;
        self.link_notice = None;
        match target_kind {
            LinkTargetKind::Note => {
                if let Some(session) = &mut self.document
                    && session.document.path == path
                {
                    session.mode = ViewMode::Read;
                    session.active_anchor = anchor;
                    session.scroll_to_anchor = session.active_anchor.is_some();
                    return None;
                }
                Some((Job::Open { path, anchor }, Pending::Load))
            }
            LinkTargetKind::Attachment => Some((
                Job::OpenAttachment {
                    path,
                    launch_external: false,
                },
                Pending::Load,
            )),
        }
    }

    pub(crate) fn apply_save_error(
        &mut self,
        path: &str,
        error: &Error,
        message: String,
        drafts: Option<&DraftStore>,
    ) {
        let Some(session) = &mut self.document else {
            return;
        };
        if session.document.path != path {
            return;
        }
        session.save_state = match error {
            Error::Conflict { .. } => SaveState::Conflict,
            _ => SaveState::Error,
        };
        session.save_error = Some(message);
        self.persist_active_draft(drafts);
    }

    fn show(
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

    fn start_save(&mut self, drafts: Option<&DraftStore>) -> Option<(Job, Pending)> {
        self.persist_active_draft(drafts);
        let session = self.document.as_ref()?;
        let path = session.document.path.clone();
        let content = session.draft.clone();
        let base_hash = session.document.hash.clone();
        Some((
            Job::Save {
                path: path.clone(),
                content,
                base_hash,
            },
            Pending::Save { path },
        ))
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
                        if ui
                            .add_enabled(
                                !busy,
                                Button::new(if self.demo {
                                    "예제 닫기"
                                } else {
                                    "로그아웃"
                                }),
                            )
                            .clicked()
                        {
                            action = Some((Job::Logout, Pending::Logout));
                        }
                        if busy {
                            ui.spinner();
                        } else {
                            let label = if self.demo {
                                "예제 Vault"
                            } else {
                                &self.account
                            };
                            let suffix = if self.demo {
                                ""
                            } else if self.can_edit {
                                " · 편집"
                            } else {
                                " · 읽기 전용"
                            };
                            ui.add(
                                Label::new(RichText::new(format!("{label}{suffix}")).color(MUTED))
                                    .truncate(),
                            );
                        }
                    });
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

    fn has_draft_for(&self, path: &str) -> bool {
        if let Some(session) = &self.document
            && session.document.path == path
            && (session.is_dirty() || session.recovered_draft.is_some())
        {
            return true;
        }
        self.saved_draft_paths.iter().any(|saved| saved == path)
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
                            .on_hover_text("새 Markdown 문서 만들기 (⌘N)")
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
                                match normalize_new_directory_path(
                                    &self.directory.path,
                                    &self.new_folder_name,
                                ) {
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
                    if let Some(act) = folder_action {
                        return Some(act);
                    }
                }

                if self.showing_trash && self.can_edit && self.search.is_none() {
                    ui.add_space(6.0);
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
                                    Label::new(
                                        RichText::new(&entry.original_path).size(12.0).color(TEXT),
                                    )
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
                    if let Some(act) = restore_action {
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
                    "보관된 Mac 초안 · {}건",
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
        let origin = self.origin.clone();
        let account = self.account.clone();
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
                                "저장 중…"
                            } else {
                                "저장 (⌘S)"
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
                                DraftBackupState::Pending => Some("· Mac 초안 저장 대기"),
                                DraftBackupState::Saved => Some("· Mac 초안 보관됨"),
                                DraftBackupState::Error => Some("· Mac 초안 저장 실패"),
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
                    ui.add_space(8.0);
                    banner_frame(BANNER_BG, ACCENT).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("첨부 · {}", preview.data.path))
                                    .strong()
                                    .color(ACCENT),
                            );
                            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("닫기").clicked() {
                                    close_attachment = true;
                                }
                                if ui.button("시스템 뷰어로 열기").clicked() {
                                    open_attachment_external = true;
                                }
                                if ui.button("SHA-256 복사").clicked() {
                                    ui.ctx().copy_text(preview.data.sha256.clone());
                                }
                            });
                        });
                        let short_hash: String = preview.data.sha256.chars().take(23).collect();
                        ui.label(
                            RichText::new(format!(
                                "{} · {} bytes · {short_hash}…",
                                preview.data.content_type,
                                preview.data.bytes.len()
                            ))
                            .size(12.5)
                            .color(MUTED),
                        );
                        if let Some(texture) = &preview.texture {
                            ui.add_space(6.0);
                            let [width, height] = texture.size();
                            let max_w = ui.available_width().clamp(120.0, 560.0);
                            let max_h = 260.0_f32;
                            let scale = (max_w / width.max(1) as f32)
                                .min(max_h / height.max(1) as f32)
                                .min(1.0);
                            let draw_size =
                                egui::vec2(width as f32 * scale, height as f32 * scale);
                            ui.image((texture.id(), draw_size));
                        } else if preview.data.content_type == "application/pdf" {
                            let valid_header = preview.data.bytes.starts_with(b"%PDF-");
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(if valid_header {
                                    "PDF 원본 바이트가 무결성 검증과 함께 준비되었습니다. '시스템 뷰어로 열기'로 Preview에서 열람하세요."
                                } else {
                                    "PDF 파일을 불러왔습니다. '시스템 뷰어로 열기'로 열람하세요."
                                })
                                .size(13.0)
                                .color(TEXT),
                            );
                        }
                        if let Some(notice) = &preview.notice {
                            ui.label(RichText::new(notice).size(12.0).color(ACCENT));
                        }
                        if let Some(err) = &preview.error {
                            ui.label(RichText::new(err).size(12.0).color(ERROR));
                        }
                    });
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
                                "서버 변경과 충돌하는 Mac 초안이 있습니다."
                            } else {
                                "저장하지 않은 Mac 초안이 있습니다."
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
                                "현재 초안은 화면과 Mac 저장소에 보존됩니다. 자동으로 덮어쓰지 않습니다.",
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

        if draft_changed && let Some(session) = &mut self.document {
            if session.is_dirty() {
                if session.save_state != SaveState::Conflict
                    && session.save_state != SaveState::Saving
                {
                    session.save_state = SaveState::Dirty;
                    session.save_error = None;
                }
                session.backup_state = DraftBackupState::Pending;
                session.last_edit = Some(Instant::now());
                ui.ctx().request_repaint_after(DRAFT_DEBOUNCE);
            } else {
                session.save_state = SaveState::Clean;
                session.draft_base_hash = session.document.hash.clone();
                session.save_error = None;
                session.backup_state = DraftBackupState::Idle;
                session.last_edit = None;
                if let Some(store) = drafts {
                    let _ = store.remove(&origin, &account, &session.document.path);
                }
                self.refresh_draft_index(drafts);
            }
        }

        if should_discard_recovered && let Some(session) = &mut self.document {
            let path = session.document.path.clone();
            if let Some(store) = drafts {
                let _ = store.remove(&origin, &account, &path);
            }
            session.recovered_draft = None;
            session.recovery_conflict = false;
            session.backup_state = DraftBackupState::Idle;
            self.refresh_draft_index(drafts);
        }

        if should_discard_and_reload && let Some(session) = &mut self.document {
            let path = session.document.path.clone();
            if let Some(store) = drafts {
                let _ = store.remove(&origin, &account, &path);
            }
            session.draft = session.document.content.clone();
            session.save_state = SaveState::Clean;
            session.save_error = None;
            session.backup_state = DraftBackupState::Idle;
            self.refresh_draft_index(drafts);
            action = Some((Job::Open { path, anchor: None }, Pending::Load));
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

    #[cfg(test)]
    pub(crate) fn set_active_draft_for_test(&mut self, draft: String) {
        if let Some(session) = &mut self.document {
            session.draft = draft;
            session.save_state = SaveState::Dirty;
        }
    }

    #[cfg(test)]
    pub(crate) fn active_draft_for_test(&self) -> Option<&str> {
        self.document.as_ref().map(|session| session.draft.as_str())
    }

    #[cfg(test)]
    pub(crate) fn active_save_state_for_test(&self) -> Option<SaveState> {
        self.document.as_ref().map(|session| session.save_state)
    }

    #[cfg(test)]
    pub(crate) fn saved_draft_paths_for_test(&self) -> &[String] {
        &self.saved_draft_paths
    }

    #[cfg(test)]
    pub(crate) fn has_conflicting_recovery_for_test(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|session| session.recovered_draft.is_some() && session.recovery_conflict)
    }

    #[cfg(test)]
    pub(crate) fn resume_active_recovered_draft_for_test(&mut self) {
        if let Some(session) = &mut self.document {
            session.resume_recovered_draft();
        }
    }

    #[cfg(test)]
    pub(crate) fn active_anchor_for_test(&self) -> Option<&str> {
        self.document
            .as_ref()
            .and_then(|session| session.active_anchor.as_deref())
    }

    #[cfg(test)]
    pub(crate) fn disambiguation_for_test(&self) -> Option<&Disambiguation> {
        self.disambiguation.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn active_attachment_for_test(&self) -> Option<&AttachmentData> {
        self.active_attachment.as_ref().map(|item| &item.data)
    }

    #[cfg(test)]
    pub(crate) fn activate_link_raw_for_test(&mut self, raw: &str) -> Option<(Job, Pending)> {
        let link = self
            .document
            .as_ref()?
            .metadata
            .as_ref()?
            .links
            .iter()
            .find(|link| link.raw == raw)?
            .clone();
        self.activate_link(&link)
    }

    #[cfg(test)]
    pub(crate) fn choose_disambiguation_for_test(
        &mut self,
        index: usize,
    ) -> Option<(Job, Pending)> {
        let disambiguation = self.disambiguation.clone()?;
        let candidate = disambiguation.candidates.get(index)?.clone();
        self.open_target(candidate, disambiguation.target_kind, disambiguation.anchor)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_markdown_body(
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

fn render_link_chip(ui: &mut egui::Ui, link: &ResolvedLink, busy: bool) -> bool {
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

fn folders(directory: &Directory) -> Vec<Entry> {
    directory
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::Directory)
        .cloned()
        .collect()
}

fn login_field(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    password: bool,
) -> egui::Response {
    let label = ui.label(RichText::new(label).color(MUTED));
    let response = ui.add_sized(
        [ui.available_width(), 34.0],
        TextEdit::singleline(value).password(password),
    );
    if password && let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
        state.clear_undoer();
        TextEdit::store_state(ui.ctx(), response.id, state);
    }
    ui.add_space(5.0);
    response.labelled_by(label.id)
}

fn row(ui: &mut egui::Ui, label: &str, selected: bool, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        Button::selectable(selected, label)
            .min_size(egui::vec2(ui.available_width(), 33.0))
            .truncate(),
    )
    .on_hover_text(label)
    .clicked()
}

fn panel_frame(fill: Color32, padding: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(padding, 13))
}

fn banner_frame(fill: Color32, stroke: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
}

fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = CANVAS;
    visuals.extreme_bg_color = CANVAS;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = SELECTION;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.inactive.bg_fill = BORDER;
    visuals.widgets.inactive.weak_bg_fill = LIST;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals(visuals);
}

fn error_message(error: &Error, logged_in: bool, pending: Option<&Pending>) -> String {
    let detail = match error {
        Error::Address => "주소는 127.0.0.1:3000처럼 Mac의 루프백 IP와 포트로 입력하세요.".into(),
        Error::Connection => {
            "서버에 연결할 수 없습니다. 주소와 Axum 실행 상태를 확인하세요.".into()
        }
        Error::Timeout => "서버 응답 시간이 초과됐습니다. 다시 시도하세요.".into(),
        Error::LoginRequired if logged_in => "세션이 만료됐습니다. 다시 연결하세요.".into(),
        Error::LoginRequired => "계정과 로그인 키를 확인하세요.".into(),
        Error::Forbidden => "계정의 접근 권한과 서버의 trusted origin 설정을 확인하세요.".into(),
        Error::Conflict { .. } => {
            "서버의 문서가 먼저 변경되었습니다. 디스크 원본과 Mac 초안이 모두 보존됩니다.".into()
        }
        Error::AlreadyExists => "같은 이름의 문서나 폴더가 이미 있습니다.".into(),
        Error::InvalidPath => {
            "노트 이름에 '/', '\\', '%', 숨김 점(.) 시작이나 대문자 '.MD'는 사용할 수 없습니다."
                .into()
        }
        Error::Http(status) => format!("요청을 처리할 수 없습니다. (HTTP {})", status.as_u16()),
        Error::Response => "응답 형식이 올바르지 않거나 크기 제한을 초과했습니다.".into(),
    };
    if matches!(pending, Some(Pending::Logout)) && *error != Error::LoginRequired {
        format!("앱에서 연결을 닫았습니다. 서버 세션 종료 확인 실패. {detail}")
    } else {
        detail
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::drafts::sha256_prefixed;

    fn temp_draft_store(label: &str) -> (std::path::PathBuf, DraftStore) {
        let dir = std::env::temp_dir().join(format!(
            "knowledgeos-macos-app-test-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        (dir.clone(), DraftStore::in_dir(dir))
    }

    #[test]
    fn clean_draft_recovers_after_restart_and_preserves_yaml_and_links() {
        let (dir, store) = temp_draft_store("clean-recover");
        let origin = "http://127.0.0.1:3000";
        let account = "editor";
        let path = "team/notes/회의 메모.md";
        let original =
            "---\ntitle: 회의 메모\ntags: [mac]\n---\n\n[[연결 문서#제목]] [상대](./ref.md)\n";
        let hash = sha256_prefixed(original.as_bytes());
        let edited = format!("{original}\n추가된 문장\n");

        let mut workspace = Workspace::new(
            origin.into(),
            account.into(),
            true,
            Directory {
                path: "team/notes".into(),
                entries: Vec::new(),
            },
            false,
            Some(&store),
        );
        workspace.apply(
            Reply::Document {
                document: Document {
                    path: path.into(),
                    content: original.into(),
                    hash: hash.clone(),
                },
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&store),
        );
        let session = workspace.document.as_mut().unwrap();
        session.draft = edited.clone();
        session.save_state = SaveState::Dirty;
        workspace.persist_active_draft(Some(&store));

        // Simulate app restart with a fresh Workspace reading from the same DraftStore.
        let mut restarted = Workspace::new(
            origin.into(),
            account.into(),
            true,
            Directory {
                path: "team/notes".into(),
                entries: Vec::new(),
            },
            false,
            Some(&store),
        );
        assert_eq!(restarted.saved_draft_paths, vec![path.to_owned()]);
        restarted.apply(
            Reply::Document {
                document: Document {
                    path: path.into(),
                    content: original.into(),
                    hash,
                },
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&store),
        );
        let recovered = restarted.document.as_mut().unwrap();
        assert!(recovered.recovered_draft.is_some());
        assert!(!recovered.recovery_conflict);
        assert_eq!(recovered.draft, original);
        assert!(!recovered.can_save(true, false, false));

        recovered.resume_recovered_draft();
        assert!(recovered.recovered_draft.is_none());
        assert_eq!(recovered.draft, edited);
        assert_eq!(recovered.save_state, SaveState::Dirty);
        assert!(recovered.can_save(true, false, false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn conflict_preserves_disk_draft_and_blocks_blind_overwrite_after_restart() {
        let (dir, store) = temp_draft_store("conflict-recover");
        let origin = "http://127.0.0.1:3000";
        let account = "editor";
        let path = "team/notes/충돌 문서.md";
        let original = "# 충돌 문서\n초기 내용\n";
        let original_hash = sha256_prefixed(original.as_bytes());
        let local_draft = "# 충돌 문서\nMac 초안 내용\n";
        let external_disk = "# 충돌 문서\n외부에서 먼저 수정됨\n";
        let external_hash = sha256_prefixed(external_disk.as_bytes());

        let mut workspace = Workspace::new(
            origin.into(),
            account.into(),
            true,
            Directory {
                path: "team/notes".into(),
                entries: Vec::new(),
            },
            false,
            Some(&store),
        );
        workspace.apply(
            Reply::Document {
                document: Document {
                    path: path.into(),
                    content: original.into(),
                    hash: original_hash.clone(),
                },
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&store),
        );
        workspace.document.as_mut().unwrap().draft = local_draft.into();
        workspace.apply_save_error(
            path,
            &Error::Conflict {
                current_hash: Some(external_hash.clone()),
            },
            "conflict".into(),
            Some(&store),
        );
        let active = workspace.document.as_ref().unwrap();
        assert_eq!(active.save_state, SaveState::Conflict);
        assert!(!active.can_save(true, false, false));
        assert_eq!(active.draft, local_draft);

        // Restart and reopen the externally modified file from server.
        let mut restarted = Workspace::new(
            origin.into(),
            account.into(),
            true,
            Directory {
                path: "team/notes".into(),
                entries: Vec::new(),
            },
            false,
            Some(&store),
        );
        restarted.apply(
            Reply::Document {
                document: Document {
                    path: path.into(),
                    content: external_disk.into(),
                    hash: external_hash,
                },
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&store),
        );
        let recovered = restarted.document.as_mut().unwrap();
        assert!(recovered.recovered_draft.is_some());
        assert!(recovered.recovery_conflict);
        assert_eq!(recovered.document.content, external_disk);
        assert_eq!(recovered.draft, external_disk);

        recovered.resume_recovered_draft();
        assert_eq!(recovered.draft, local_draft);
        assert_eq!(recovered.draft_base_hash, original_hash);
        assert_eq!(recovered.save_state, SaveState::Conflict);
        assert!(!recovered.can_save(true, false, false));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_shortcuts_and_layouts_work_at_wide_and_narrow_sizes() {
        let (dir, store) = temp_draft_store("ui-shortcuts");
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let original = "---\ntitle: 테스트\n---\n\n[[링크]]\n";
        let hash = sha256_prefixed(original.as_bytes());

        let mut workspace = Workspace::new(
            "http://127.0.0.1:3000".into(),
            "editor".into(),
            true,
            Directory {
                path: "team/notes".into(),
                entries: vec![Entry {
                    kind: Kind::File,
                    path: "team/notes/테스트.md".into(),
                    name: "테스트.md".into(),
                }],
            },
            false,
            Some(&store),
        );
        workspace.apply(
            Reply::Document {
                document: Document {
                    path: "team/notes/테스트.md".into(),
                    content: original.into(),
                    hash: hash.clone(),
                },
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&store),
        );

        let edited = format!("{original}\n수정본\n");
        workspace.set_active_draft_for_test(edited.clone());

        // Render wide (1160x740) and press Cmd+S -> dispatches Job::Save with base_hash.
        let mut save_action = None;
        let wide_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            events: vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(wide_input, |ui| {
            save_action = workspace.show(ui, false, false, None, Some(&store), None);
        });
        output.textures_delta.clear();
        match save_action {
            Some((
                Job::Save {
                    path,
                    content,
                    base_hash,
                },
                Pending::Save { .. },
            )) => {
                assert_eq!(path, "team/notes/테스트.md");
                assert_eq!(content, edited);
                assert_eq!(base_hash, hash);
            }
            _ => panic!("expected Cmd+S to dispatch Job::Save"),
        }

        // Render narrow (700x520) and press Cmd+N -> opens new note form.
        let narrow_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 520.0),
            )),
            events: vec![egui::Event::Key {
                key: egui::Key::N,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(narrow_input, |ui| {
            let _ = workspace.show(ui, false, false, None, Some(&store), None);
        });
        output.textures_delta.clear();
        assert!(workspace.creating_note);

        // Reader cannot save via Cmd+S or open create form via Cmd+N.
        workspace.can_edit = false;
        workspace.creating_note = false;
        let mut reader_action = None;
        let reader_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1160.0, 740.0),
            )),
            events: vec![
                egui::Event::Key {
                    key: egui::Key::S,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Key {
                    key: egui::Key::N,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(reader_input, |ui| {
            reader_action = workspace.show(ui, false, false, None, Some(&store), None);
        });
        output.textures_delta.clear();
        assert!(reader_action.is_none());
        assert!(!workspace.creating_note);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_navigation_disambiguation_anchors_and_attachments_flow() {
        use crate::api::{Backlink, Heading, LinkKind};

        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let content = "# 회의 메모\n\n## 핵심 안건\n\n- [[공통 노트#상세]]\n- [[#핵심 안건]]\n- ![[설계 도표.png]]\n";
        let metadata = DocumentMetadata {
            path: "team/notes/회의 메모.md".into(),
            title: "회의 메모".into(),
            tags: vec![],
            headings: vec![
                Heading {
                    level: 1,
                    text: "회의 메모".into(),
                    anchor: "회의 메모".into(),
                    line: 1,
                },
                Heading {
                    level: 2,
                    text: "핵심 안건".into(),
                    anchor: "핵심 안건".into(),
                    line: 3,
                },
            ],
            links: vec![
                ResolvedLink {
                    kind: LinkKind::Wiki,
                    raw: "[[공통 노트#상세]]".into(),
                    target: "공통 노트".into(),
                    anchor: Some("상세".into()),
                    label: "공통 노트#상세".into(),
                    target_kind: LinkTargetKind::Note,
                    status: LinkStatus::Ambiguous,
                    candidates: vec![
                        "team/notes/a/공통 노트.md".into(),
                        "team/notes/b/공통 노트.md".into(),
                    ],
                },
                ResolvedLink {
                    kind: LinkKind::Wiki,
                    raw: "[[#핵심 안건]]".into(),
                    target: String::new(),
                    anchor: Some("핵심 안건".into()),
                    label: "#핵심 안건".into(),
                    target_kind: LinkTargetKind::Note,
                    status: LinkStatus::Resolved,
                    candidates: vec!["team/notes/회의 메모.md".into()],
                },
                ResolvedLink {
                    kind: LinkKind::WikiEmbed,
                    raw: "![[설계 도표.png]]".into(),
                    target: "설계 도표.png".into(),
                    anchor: None,
                    label: "설계 도표.png".into(),
                    target_kind: LinkTargetKind::Attachment,
                    status: LinkStatus::Resolved,
                    candidates: vec!["team/notes/_attachments/설계 도표.png".into()],
                },
            ],
            backlinks: vec![Backlink {
                path: "team/notes/a/공통 노트.md".into(),
                title: "공통 노트 A".into(),
                raw: "[[회의 메모#핵심 안건]]".into(),
                anchor: Some("핵심 안건".into()),
                ambiguous: false,
            }],
        };

        let mut workspace = Workspace::new(
            "http://127.0.0.1:3000".into(),
            "reader".into(),
            false,
            Directory {
                path: "team/notes".into(),
                entries: vec![],
            },
            false,
            None,
        );
        workspace.apply(
            Reply::Document {
                document: Document {
                    path: "team/notes/회의 메모.md".into(),
                    content: content.into(),
                    hash: sha256_prefixed(content.as_bytes()),
                },
                metadata: Some(metadata),
                anchor: None,
            },
            Some(Pending::Load),
            None,
        );

        // Same-document heading anchor updates active_anchor without a network job.
        assert!(
            workspace
                .activate_link_raw_for_test("[[#핵심 안건]]")
                .is_none()
        );
        assert_eq!(workspace.active_anchor_for_test(), Some("핵심 안건"));
        assert!(anchor_matches("핵심 안건", "핵심-안건"));

        // Ambiguous wikilink opens disambiguation banner instead of guessing.
        assert!(
            workspace
                .activate_link_raw_for_test("[[공통 노트#상세]]")
                .is_none()
        );
        let disambiguation = workspace.disambiguation_for_test().expect("disambiguation");
        assert_eq!(disambiguation.candidates.len(), 2);
        assert_eq!(disambiguation.anchor.as_deref(), Some("상세"));

        // Choosing candidate #1 dispatches Job::Open with the exact path and heading anchor.
        match workspace.choose_disambiguation_for_test(1) {
            Some((
                Job::Open {
                    path,
                    anchor: Some(anchor),
                },
                Pending::Load,
            )) => {
                assert_eq!(path, "team/notes/b/공통 노트.md");
                assert_eq!(anchor, "상세");
            }
            _ => panic!("expected Job::Open for chosen disambiguation candidate"),
        }
        assert!(workspace.disambiguation_for_test().is_none());

        // Attachment embed dispatches Job::OpenAttachment and loads PNG preview with exact bytes.
        match workspace.activate_link_raw_for_test("![[설계 도표.png]]") {
            Some((Job::OpenAttachment { path, .. }, Pending::Load)) => {
                assert_eq!(path, "team/notes/_attachments/설계 도표.png");
            }
            _ => panic!("expected Job::OpenAttachment"),
        }
        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([180, 229, 207, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let png_hash = sha256_prefixed(&png_bytes);
        workspace.apply_attachment(
            AttachmentData {
                path: "team/notes/_attachments/설계 도표.png".into(),
                content_type: "image/png".into(),
                sha256: png_hash.clone(),
                bytes: png_bytes.clone(),
            },
            false,
            Some(&ctx),
            None,
        );
        let active_attachment = workspace.active_attachment_for_test().expect("attachment");
        assert_eq!(active_attachment.bytes, png_bytes);
        assert_eq!(active_attachment.sha256, png_hash);

        // Render wide layout with active anchor, attachment preview, links, and backlinks.
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1160.0, 740.0),
                )),
                ..Default::default()
            },
            |ui| {
                let _ = workspace.show(ui, false, false, None, None, None);
            },
        );
        output.textures_delta.clear();
    }
}
