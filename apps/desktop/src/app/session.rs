use std::time::{Duration, Instant};

use eframe::egui;

use crate::{
    api::{Document, DocumentMetadata, Error},
    drafts::{Draft, DraftStore},
    workspace::Job,
};

use super::{Pending, Workspace};

pub(super) const DRAFT_DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewMode {
    Read,
    Edit,
    Split,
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
pub(super) enum DraftBackupState {
    Idle,
    Pending,
    Saved,
    Error,
}

pub(super) struct DocumentSession {
    pub(super) document: Document,
    pub(super) metadata: Option<DocumentMetadata>,
    pub(super) active_anchor: Option<String>,
    pub(super) scroll_to_anchor: bool,
    pub(super) draft: String,
    pub(super) draft_base_hash: String,
    pub(super) mode: ViewMode,
    pub(super) save_state: SaveState,
    pub(super) save_error: Option<String>,
    pub(super) recovered_draft: Option<Draft>,
    pub(super) recovery_conflict: bool,
    pub(super) backup_state: DraftBackupState,
    pub(super) last_edit: Option<Instant>,
}

impl DocumentSession {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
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

    pub(super) fn is_dirty(&self) -> bool {
        self.draft != self.document.content
    }

    pub(super) fn can_save(&self, can_edit: bool, busy: bool, ime_composing: bool) -> bool {
        can_edit
            && !busy
            && !ime_composing
            && self.recovered_draft.is_none()
            && self.is_dirty()
            && self.save_state != SaveState::Saving
            && self.save_state != SaveState::Conflict
    }

    pub(super) fn resume_recovered_draft(&mut self) {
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
                "로컬 초안의 기준 hash와 서버 문서가 다릅니다. 자동으로 덮어쓰지 않습니다.".into(),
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
    pub(super) fn refresh_draft_index(&mut self, drafts: Option<&DraftStore>) {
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

    pub(super) fn tick_draft_backup(&mut self, ctx: &egui::Context, drafts: Option<&DraftStore>) {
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

    pub(super) fn has_draft_for(&self, path: &str) -> bool {
        if let Some(session) = &self.document
            && session.document.path == path
            && (session.is_dirty() || session.recovered_draft.is_some())
        {
            return true;
        }
        self.saved_draft_paths.iter().any(|saved| saved == path)
    }

    pub(super) fn start_save(&mut self, drafts: Option<&DraftStore>) -> Option<(Job, Pending)> {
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

    pub(super) fn handle_draft_edited(&mut self, ctx: &egui::Context, drafts: Option<&DraftStore>) {
        let origin = self.origin.clone();
        let account = self.account.clone();
        let Some(session) = &mut self.document else {
            return;
        };
        if session.is_dirty() {
            if session.save_state != SaveState::Conflict && session.save_state != SaveState::Saving
            {
                session.save_state = SaveState::Dirty;
                session.save_error = None;
            }
            session.backup_state = DraftBackupState::Pending;
            session.last_edit = Some(Instant::now());
            ctx.request_repaint_after(DRAFT_DEBOUNCE);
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

    pub(super) fn discard_recovered_draft(&mut self, drafts: Option<&DraftStore>) {
        let origin = self.origin.clone();
        let account = self.account.clone();
        if let Some(session) = &mut self.document {
            let path = session.document.path.clone();
            if let Some(store) = drafts {
                let _ = store.remove(&origin, &account, &path);
            }
            session.recovered_draft = None;
            session.recovery_conflict = false;
            session.backup_state = DraftBackupState::Idle;
            self.refresh_draft_index(drafts);
        }
    }

    pub(super) fn discard_and_reload(
        &mut self,
        drafts: Option<&DraftStore>,
    ) -> Option<(Job, Pending)> {
        let origin = self.origin.clone();
        let account = self.account.clone();
        let path = {
            let session = self.document.as_mut()?;
            let path = session.document.path.clone();
            if let Some(store) = drafts {
                let _ = store.remove(&origin, &account, &path);
            }
            session.draft = session.document.content.clone();
            session.save_state = SaveState::Clean;
            session.save_error = None;
            session.backup_state = DraftBackupState::Idle;
            path
        };
        self.refresh_draft_index(drafts);
        Some((Job::Open { path, anchor: None }, Pending::Load))
    }
}
