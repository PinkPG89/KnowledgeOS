use std::time::Instant;

use crate::{
    api::{Directory, Entry, Kind, LinkStatus, LinkTargetKind, ResolvedLink},
    drafts::DraftStore,
    workspace::{Job, Reply},
};

#[cfg(test)]
use crate::api::AttachmentData;

use super::{
    Disambiguation, Pending, Search, Workspace,
    session::{DocumentSession, DraftBackupState, SaveState, ViewMode},
};

pub(super) fn folders(directory: &Directory) -> Vec<Entry> {
    directory
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::Directory)
        .cloned()
        .collect()
}

impl Workspace {
    pub(super) fn exit_search_to_folder(&mut self) {
        if let Some(active) = self.search.take() {
            self.last_search = Some(active);
        }
    }

    pub(super) fn restore_last_search(&mut self) {
        if let Some(prev) = self.last_search.take() {
            self.query = prev.query.clone();
            self.search = Some(prev);
        }
    }

    pub(super) fn clear_search(&mut self) {
        self.query.clear();
        self.search = None;
        self.last_search = None;
    }

    fn apply_directory(&mut self, directory: Directory) {
        if directory.path == self.root {
            self.root_folders = folders(&directory);
        }
        self.directory = directory;
    }

    pub(crate) fn apply(
        &mut self,
        reply: Reply,
        pending: Option<Pending>,
        drafts: Option<&DraftStore>,
    ) {
        match reply {
            Reply::Directory(directory) => {
                self.apply_directory(directory);
                self.exit_search_to_folder();
                self.creating_note = false;
                self.create_error = None;
            }
            Reply::Search(results) => {
                if let Some(Pending::Search(query)) = pending {
                    self.query = query.clone();
                    self.search = Some(Search { query, results });
                    self.last_search = None;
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
                    self.apply_directory(directory);
                }
                self.creating_note = false;
                self.new_note_name.clear();
                self.duplicating_note = false;
                self.duplicate_target_path.clear();
                self.create_error = None;
                self.ai_error = None;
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
                    self.apply_directory(directory);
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
                    self.apply_directory(directory);
                }
                self.moving_note = false;
                self.move_target_path.clear();
                self.moving_folder = false;
                self.move_folder_target_path.clear();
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
                    self.apply_directory(directory);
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
                    self.apply_directory(directory);
                }
                self.trash_entries = trash;
                self.link_notice = Some(format!(
                    "휴지통에서 '{}'을(를) 복원했습니다.",
                    result.restored_path
                ));
            }
            Reply::AiDraftGenerated(draft) => {
                self.ai_target_path = format!("{}.md", draft.title);
                self.ai_draft_body = draft.draft_markdown.clone();
                self.ai_draft = Some(draft);
                self.ai_error = None;
            }
            Reply::ObjectsListed(list) => {
                self.objects_list = list;
                self.objects_loaded_once = true;
                self.objects_error = None;
            }
            Reply::ObjectLoaded(detail) => {
                self.selected_object = Some(*detail);
                self.objects_error = None;
            }
            Reply::SyncUpdated {
                status,
                directory,
                document,
                metadata,
            } => {
                if let Some(directory) = directory {
                    self.apply_directory(directory);
                }
                if let Some(doc) = document
                    && let Some(session) = &mut self.document
                    && session.document.path == doc.path
                    && session.save_state == SaveState::Clean
                {
                    session.document = doc;
                    if metadata.is_some() {
                        session.metadata = metadata;
                    }
                    session.draft = session.document.content.clone();
                    session.draft_base_hash = session.document.hash.clone();
                }
                self.sync_error = None;
                self.sync_status = status;
            }
            _ => unreachable!("workspace receives only content updates"),
        }
    }

    pub(super) fn activate_link(&mut self, link: &ResolvedLink) -> Option<(Job, Pending)> {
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

    pub(super) fn open_target(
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
