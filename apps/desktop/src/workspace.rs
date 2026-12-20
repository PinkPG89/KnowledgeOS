use std::{collections::HashSet, path::PathBuf, sync::mpsc, thread};

use eframe::egui;
use zeroize::Zeroizing;

use crate::{
    api::{
        Api, AttachmentData, Backlink, Directory, Document, DocumentMetadata, Entry, Error,
        Heading, Kind, LinkKind, LinkStatus, LinkTargetKind, Match, MoveResult, ResolvedLink,
        RestoreResult, TrashEntry, TrashResult,
    },
    drafts::sha256_prefixed,
    local_core::LocalCore,
    platform,
    sync::{self, SyncConnection, SyncStatusSnapshot},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceMode {
    Standalone { vault_path: PathBuf },
    Server,
    Demo,
}

pub(crate) enum Job {
    OpenLocalVault {
        vault_path: PathBuf,
    },
    Login {
        address: String,
        account: String,
        key: Zeroizing<String>,
    },
    Demo,
    Directory(String),
    Search(String),
    Open {
        path: String,
        anchor: Option<String>,
    },
    OpenAttachment {
        path: String,
        launch_external: bool,
    },
    Create {
        path: String,
        content: String,
        directory: String,
    },
    Save {
        path: String,
        content: String,
        base_hash: String,
    },
    CreateDirectory {
        path: String,
        directory: String,
    },
    Move {
        from: String,
        to: String,
        directory: String,
    },
    Trash {
        path: String,
        directory: String,
    },
    ListTrash,
    RestoreTrash {
        trashed_path: String,
        directory: String,
    },
    ConnectSync {
        address: String,
        account: String,
        key: Zeroizing<String>,
        device_name: String,
        directory: String,
        open_document: Option<String>,
    },
    RunSync {
        directory: String,
        open_document: Option<String>,
    },
    ResolveSyncConflict {
        entity_id: String,
        keep_local: bool,
        directory: String,
        open_document: Option<String>,
    },
    Logout,
}

pub(crate) enum Reply {
    Workspace {
        origin: String,
        account: String,
        can_edit: bool,
        directory: Directory,
        mode: WorkspaceMode,
    },
    Directory(Directory),
    Search(Vec<Match>),
    Document {
        document: Document,
        metadata: Option<DocumentMetadata>,
        anchor: Option<String>,
    },
    Attachment {
        attachment: AttachmentData,
        launch_external: bool,
    },
    Created {
        document: Document,
        metadata: Option<DocumentMetadata>,
        directory: Option<Directory>,
    },
    Saved {
        document: Document,
        metadata: Option<DocumentMetadata>,
        saved_content: String,
    },
    DirectoryCreated {
        path: String,
        directory: Option<Directory>,
    },
    Moved {
        result: MoveResult,
        document: Option<Document>,
        metadata: Option<DocumentMetadata>,
        directory: Option<Directory>,
    },
    Trashed {
        result: TrashResult,
        directory: Option<Directory>,
        trash: Vec<TrashEntry>,
    },
    TrashList(Vec<TrashEntry>),
    Restored {
        result: RestoreResult,
        directory: Option<Directory>,
        trash: Vec<TrashEntry>,
    },
    SyncUpdated {
        status: SyncStatusSnapshot,
        directory: Option<Directory>,
        document: Option<Document>,
        metadata: Option<DocumentMetadata>,
    },
    LoggedOut,
}

enum Source {
    Standalone {
        api: Api,
        _core: Box<LocalCore>,
        sync: Option<SyncConnection>,
    },
    Local(Api),
    Demo(DemoVault),
}

pub(crate) struct Worker {
    pub jobs: mpsc::Sender<Job>,
    pub replies: mpsc::Receiver<Result<Reply, Error>>,
}

impl Worker {
    pub fn start(ctx: egui::Context) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (jobs, incoming) = mpsc::channel();
        let (outgoing, replies) = mpsc::channel();
        thread::Builder::new()
            .name("knowledgeos-api".into())
            .spawn(move || {
                let mut source = None;
                for job in incoming {
                    let result = runtime.block_on(process(&mut source, job));
                    if outgoing.send(result).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })?;
        Ok(Self { jobs, replies })
    }
}

async fn process(source: &mut Option<Source>, job: Job) -> Result<Reply, Error> {
    match job {
        Job::OpenLocalVault { vault_path } => {
            if let Some(Source::Standalone { api, _core, .. }) = source.take() {
                let _ = api.logout().await;
                drop(_core);
            }
            let core =
                LocalCore::start(&vault_path).map_err(|err| Error::LocalCore(err.to_string()))?;
            let api =
                Api::login(&core.address_string(), core.account(), core.ephemeral_key()).await?;
            let directory = match api.directory(api.root()).await {
                Ok(directory) => directory,
                Err(error) => {
                    let _ = api.logout().await;
                    return Err(error);
                }
            };
            let origin = core.stable_origin().to_owned();
            let account = core.account().to_owned();
            let vault_path = core.vault_path().to_path_buf();
            platform::save_last_vault_path(&vault_path);
            *source = Some(Source::Standalone {
                api,
                _core: Box::new(core),
                sync: None,
            });
            Ok(Reply::Workspace {
                origin,
                account,
                can_edit: true,
                directory,
                mode: WorkspaceMode::Standalone { vault_path },
            })
        }
        Job::Login {
            address,
            account,
            key,
        } => {
            if let Some(Source::Standalone { api, _core, .. }) = source.take() {
                let _ = api.logout().await;
                drop(_core);
            }
            let api = Api::login(&address, &account, &key).await?;
            let directory = match api.directory(api.root()).await {
                Ok(directory) => directory,
                Err(error) => {
                    let _ = api.logout().await;
                    return Err(error);
                }
            };
            let origin = api.origin();
            let account = api.account().to_owned();
            let can_edit = api.can_edit();
            *source = Some(Source::Local(api));
            Ok(Reply::Workspace {
                origin,
                account,
                can_edit,
                directory,
                mode: WorkspaceMode::Server,
            })
        }
        Job::Demo => {
            if let Some(Source::Standalone { api, _core, .. }) = source.take() {
                let _ = api.logout().await;
                drop(_core);
            }
            let vault = DemoVault::new();
            let directory = vault.directory("");
            *source = Some(Source::Demo(vault));
            Ok(Reply::Workspace {
                origin: "demo://local".into(),
                account: "demo".into(),
                can_edit: true,
                directory,
                mode: WorkspaceMode::Demo,
            })
        }
        Job::ConnectSync {
            address,
            account,
            key,
            device_name,
            directory,
            open_document,
        } => {
            let Some(Source::Standalone { api, sync, .. }) = source.as_mut() else {
                return Err(Error::Forbidden);
            };
            let conn = sync::connect_device(&address, &account, &key, &device_name).await?;
            let status = sync::run_sync_cycle(api, &conn).await?;
            *sync = Some(conn);
            let refreshed_dir = api.directory(&directory).await.ok();
            let (doc, meta) = reload_open_doc(api, open_document.as_deref()).await;
            Ok(Reply::SyncUpdated {
                status,
                directory: refreshed_dir,
                document: doc,
                metadata: meta,
            })
        }
        Job::RunSync {
            directory,
            open_document,
        } => {
            let Some(Source::Standalone { api, sync, .. }) = source.as_mut() else {
                return Err(Error::Forbidden);
            };
            let status = if let Some(conn) = sync.as_ref() {
                sync::run_sync_cycle(api, conn).await?
            } else {
                sync::fetch_local_status(api, None, None, false).await?
            };
            let refreshed_dir = api.directory(&directory).await.ok();
            let (doc, meta) = reload_open_doc(api, open_document.as_deref()).await;
            Ok(Reply::SyncUpdated {
                status,
                directory: refreshed_dir,
                document: doc,
                metadata: meta,
            })
        }
        Job::ResolveSyncConflict {
            entity_id,
            keep_local,
            directory,
            open_document,
        } => {
            let Some(Source::Standalone { api, sync, .. }) = source.as_mut() else {
                return Err(Error::Forbidden);
            };
            let status = sync::resolve_conflict(api, sync.as_ref(), &entity_id, keep_local).await?;
            let refreshed_dir = api.directory(&directory).await.ok();
            let (doc, meta) = reload_open_doc(api, open_document.as_deref()).await;
            Ok(Reply::SyncUpdated {
                status,
                directory: refreshed_dir,
                document: doc,
                metadata: meta,
            })
        }
        Job::Logout => {
            match source.take() {
                Some(Source::Local(api)) => {
                    api.logout().await?;
                }
                Some(Source::Standalone { api, _core, .. }) => {
                    let _ = api.logout().await;
                    drop(_core);
                }
                Some(Source::Demo(_)) | None => {}
            }
            Ok(Reply::LoggedOut)
        }
        job => {
            let reply = match source.as_mut().ok_or(Error::LoginRequired)? {
                Source::Standalone { api, .. } | Source::Local(api) => local(api, job).await,
                Source::Demo(vault) => vault.handle(job),
            };
            if matches!(reply, Err(Error::LoginRequired)) {
                *source = None;
            }
            reply
        }
    }
}

async fn local(api: &Api, job: Job) -> Result<Reply, Error> {
    match job {
        Job::Directory(path) => api.directory(&path).await.map(Reply::Directory),
        Job::Search(query) => api.search(&query).await.map(Reply::Search),
        Job::Open { path, anchor } => {
            let document = api.document(&path).await?;
            let metadata = api.metadata(&path).await.ok();
            Ok(Reply::Document {
                document,
                metadata,
                anchor,
            })
        }
        Job::OpenAttachment {
            path,
            launch_external,
        } => {
            let attachment = api.attachment(&path).await?;
            Ok(Reply::Attachment {
                attachment,
                launch_external,
            })
        }
        Job::Create {
            path,
            content,
            directory,
        } => {
            let document = api.create_document(&path, &content).await?;
            let metadata = api.metadata(&document.path).await.ok();
            let directory = api.directory(&directory).await.ok();
            Ok(Reply::Created {
                document,
                metadata,
                directory,
            })
        }
        Job::Save {
            path,
            content,
            base_hash,
        } => {
            let document = api.update_document(&path, &content, &base_hash).await?;
            let metadata = api.metadata(&document.path).await.ok();
            Ok(Reply::Saved {
                document,
                metadata,
                saved_content: content,
            })
        }
        Job::CreateDirectory { path, directory } => {
            let created = api.create_directory(&path).await?;
            let listing = api.directory(&directory).await.ok();
            Ok(Reply::DirectoryCreated {
                path: created,
                directory: listing,
            })
        }
        Job::Move {
            from,
            to,
            directory,
        } => {
            let result = api.move_entry(&from, &to).await?;
            let (document, metadata) = if result.kind == "file" {
                let doc = api.document(&result.to).await.ok();
                let meta = api.metadata(&result.to).await.ok();
                (doc, meta)
            } else {
                (None, None)
            };
            let listing = api.directory(&directory).await.ok();
            Ok(Reply::Moved {
                result,
                document,
                metadata,
                directory: listing,
            })
        }
        Job::Trash { path, directory } => {
            let result = api.trash_document(&path).await?;
            let listing = api.directory(&directory).await.ok();
            let trash = api.list_trash().await.unwrap_or_default();
            Ok(Reply::Trashed {
                result,
                directory: listing,
                trash,
            })
        }
        Job::ListTrash => api.list_trash().await.map(Reply::TrashList),
        Job::RestoreTrash {
            trashed_path,
            directory,
        } => {
            let result = api.restore_trash(&trashed_path, None).await?;
            let listing = api.directory(&directory).await.ok();
            let trash = api.list_trash().await.unwrap_or_default();
            Ok(Reply::Restored {
                result,
                directory: listing,
                trash,
            })
        }
        _ => unreachable!("session jobs are handled by the worker"),
    }
}

async fn reload_open_doc(
    api: &Api,
    open_document: Option<&str>,
) -> (Option<Document>, Option<DocumentMetadata>) {
    let Some(path) = open_document else {
        return (None, None);
    };
    let doc = api.document(path).await.ok();
    let meta = if doc.is_some() {
        api.metadata(path).await.ok()
    } else {
        None
    };
    (doc, meta)
}

struct DemoNote {
    path: String,
    content: String,
}

impl DemoNote {
    fn title(&self) -> &str {
        name(&self.path).trim_end_matches(".md")
    }

    fn to_document(&self) -> Document {
        Document {
            path: self.path.clone(),
            content: self.content.clone(),
            hash: sha256_prefixed(self.content.as_bytes()),
        }
    }
}

struct DemoAttachment {
    path: String,
    content_type: String,
    bytes: Vec<u8>,
}

impl DemoAttachment {
    fn to_data(&self) -> AttachmentData {
        AttachmentData {
            path: self.path.clone(),
            content_type: self.content_type.clone(),
            sha256: sha256_prefixed(&self.bytes),
            bytes: self.bytes.clone(),
        }
    }
}

struct DemoVault {
    directories: Vec<String>,
    notes: Vec<DemoNote>,
    trash: Vec<(String, DemoNote)>,
    attachments: Vec<DemoAttachment>,
}

impl DemoVault {
    fn new() -> Self {
        Self {
            directories: [
                "프로젝트",
                "프로젝트/회의",
                "리서치",
                "일지",
                "_attachments",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            notes: NOTES
                .iter()
                .map(|(path, content)| DemoNote {
                    path: (*path).into(),
                    content: (*content).into(),
                })
                .collect(),
            trash: Vec::new(),
            attachments: vec![
                DemoAttachment {
                    path: "_attachments/구성도.png".into(),
                    content_type: "image/png".into(),
                    bytes: demo_png_bytes(),
                },
                DemoAttachment {
                    path: "_attachments/설계 사양.pdf".into(),
                    content_type: "application/pdf".into(),
                    bytes: DEMO_PDF_BYTES.to_vec(),
                },
            ],
        }
    }

    fn handle(&mut self, job: Job) -> Result<Reply, Error> {
        match job {
            Job::Directory(path) => Ok(Reply::Directory(self.directory(&path))),
            Job::Open { path, anchor } => {
                let document = self
                    .notes
                    .iter()
                    .find(|note| note.path == path)
                    .map(DemoNote::to_document)
                    .ok_or(Error::Response)?;
                let metadata = Some(self.metadata_for(&document.path));
                Ok(Reply::Document {
                    document,
                    metadata,
                    anchor,
                })
            }
            Job::OpenAttachment {
                path,
                launch_external,
            } => {
                let attachment = self
                    .attachments
                    .iter()
                    .find(|item| item.path == path)
                    .map(DemoAttachment::to_data)
                    .ok_or(Error::Response)?;
                Ok(Reply::Attachment {
                    attachment,
                    launch_external,
                })
            }
            Job::Search(query) => {
                let query = query.to_lowercase();
                let results = self
                    .notes
                    .iter()
                    .filter(|note| {
                        note.path.to_lowercase().contains(&query)
                            || note.content.to_lowercase().contains(&query)
                    })
                    .map(|note| Match {
                        path: note.path.clone(),
                        title: note.title().into(),
                        snippet: note
                            .content
                            .lines()
                            .find(|line| line.to_lowercase().contains(&query))
                            .unwrap_or_default()
                            .into(),
                    })
                    .collect();
                Ok(Reply::Search(results))
            }
            Job::Create {
                path,
                content,
                directory,
            } => {
                if self.notes.iter().any(|note| note.path == path)
                    || self.directories.iter().any(|dir| dir == &path)
                {
                    return Err(Error::AlreadyExists);
                }
                let parent_dir = parent(&path).unwrap_or_default();
                if !parent_dir.is_empty() && !self.directories.iter().any(|dir| dir == parent_dir) {
                    return Err(Error::InvalidPath);
                }
                let note = DemoNote { path, content };
                let document = note.to_document();
                self.notes.push(note);
                let metadata = Some(self.metadata_for(&document.path));
                let directory = Some(self.directory(&directory));
                Ok(Reply::Created {
                    document,
                    metadata,
                    directory,
                })
            }
            Job::Save {
                path,
                content,
                base_hash,
            } => {
                let note = self
                    .notes
                    .iter_mut()
                    .find(|note| note.path == path)
                    .ok_or(Error::Response)?;
                let current_hash = sha256_prefixed(note.content.as_bytes());
                if current_hash != base_hash {
                    return Err(Error::Conflict {
                        current_hash: Some(current_hash),
                    });
                }
                note.content = content.clone();
                let document = note.to_document();
                let metadata = Some(self.metadata_for(&document.path));
                Ok(Reply::Saved {
                    document,
                    metadata,
                    saved_content: content,
                })
            }
            Job::CreateDirectory { path, directory } => {
                if self.directories.iter().any(|d| d == &path)
                    || self.notes.iter().any(|n| n.path == path)
                {
                    return Err(Error::AlreadyExists);
                }
                self.directories.push(path.clone());
                let listing = Some(self.directory(&directory));
                Ok(Reply::DirectoryCreated {
                    path,
                    directory: listing,
                })
            }
            Job::Move {
                from,
                to,
                directory,
            } => {
                let note = self
                    .notes
                    .iter_mut()
                    .find(|n| n.path == from)
                    .ok_or(Error::Response)?;
                note.path = to.clone();
                let document = note.to_document();
                let metadata = Some(self.metadata_for(&to));
                let listing = Some(self.directory(&directory));
                Ok(Reply::Moved {
                    result: MoveResult {
                        from,
                        to,
                        kind: "file".into(),
                        updated_links: Vec::new(),
                    },
                    document: Some(document),
                    metadata,
                    directory: listing,
                })
            }
            Job::Trash { path, directory } => {
                let idx = self
                    .notes
                    .iter()
                    .position(|n| n.path == path)
                    .ok_or(Error::Response)?;
                let removed = self.notes.remove(idx);
                let trashed_path = format!("_trash/2026-12-18/{path}");
                self.trash.push((trashed_path.clone(), removed));
                let listing = Some(self.directory(&directory));
                let trash = self.trash_entries();
                Ok(Reply::Trashed {
                    result: TrashResult { path, trashed_path },
                    directory: listing,
                    trash,
                })
            }
            Job::ListTrash => Ok(Reply::TrashList(self.trash_entries())),
            Job::RestoreTrash {
                trashed_path,
                directory,
            } => {
                let idx = self
                    .trash
                    .iter()
                    .position(|(t, _)| t == &trashed_path)
                    .ok_or(Error::Response)?;
                let (_, restored) = self.trash.remove(idx);
                let restored_path = restored.path.clone();
                self.notes.push(restored);
                let listing = Some(self.directory(&directory));
                let trash = self.trash_entries();
                Ok(Reply::Restored {
                    result: RestoreResult {
                        trashed_path,
                        restored_path,
                    },
                    directory: listing,
                    trash,
                })
            }
            _ => unreachable!("session jobs are handled by the worker"),
        }
    }

    fn directory(&self, path: &str) -> Directory {
        let mut entries: Vec<Entry> = self
            .directories
            .iter()
            .filter(|entry| parent(entry).unwrap_or_default() == path)
            .map(|entry| Entry {
                kind: Kind::Directory,
                name: name(entry).into(),
                path: entry.clone(),
            })
            .collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));

        let mut files: Vec<Entry> = self
            .notes
            .iter()
            .filter(|note| parent(&note.path).unwrap_or_default() == path)
            .map(|note| Entry {
                kind: Kind::File,
                name: name(&note.path).into(),
                path: note.path.clone(),
            })
            .collect();
        files.sort_by(|a, b| a.name.cmp(&b.name));
        entries.extend(files);

        Directory {
            path: path.into(),
            entries,
        }
    }

    fn trash_entries(&self) -> Vec<TrashEntry> {
        self.trash
            .iter()
            .map(|(trashed_path, note)| TrashEntry {
                trashed_path: trashed_path.clone(),
                original_path: note.path.clone(),
                trashed_date: "2026-12-18".into(),
                size: note.content.len() as u64,
            })
            .collect()
    }

    fn metadata_for(&self, target_path: &str) -> DocumentMetadata {
        let Some(current) = self.notes.iter().find(|note| note.path == target_path) else {
            return DocumentMetadata {
                path: target_path.into(),
                title: name(target_path).trim_end_matches(".md").into(),
                tags: Vec::new(),
                headings: Vec::new(),
                links: Vec::new(),
                backlinks: Vec::new(),
            };
        };

        let headings = parse_demo_headings(&current.content);
        let links = self.resolve_links_for(&current.path, &current.content);

        let mut backlinks = Vec::new();
        let mut seen = HashSet::new();
        for other in &self.notes {
            if other.path == current.path {
                continue;
            }
            for link in self.resolve_links_for(&other.path, &other.content) {
                if link.target_kind == LinkTargetKind::Note
                    && link.candidates.iter().any(|cand| cand == &current.path)
                    && seen.insert((other.path.clone(), link.raw.clone()))
                {
                    backlinks.push(Backlink {
                        path: other.path.clone(),
                        title: other.title().into(),
                        raw: link.raw,
                        anchor: link.anchor,
                        ambiguous: link.status == LinkStatus::Ambiguous,
                    });
                }
            }
        }
        backlinks.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.raw.cmp(&b.raw)));

        DocumentMetadata {
            path: current.path.clone(),
            title: current.title().into(),
            tags: Vec::new(),
            headings,
            links,
            backlinks,
        }
    }

    fn resolve_links_for(&self, source_path: &str, content: &str) -> Vec<ResolvedLink> {
        let mut results = Vec::new();
        let mut seen_raw = HashSet::new();
        for token in extract_demo_tokens(content) {
            if !seen_raw.insert(token.raw.clone()) {
                continue;
            }
            let (raw_target, raw_anchor) = token
                .dest
                .split_once('#')
                .map_or((token.dest.as_str(), None), |(t, a)| (t, Some(a)));
            let target = raw_target.trim().to_owned();
            let anchor = raw_anchor
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned);

            if target.is_empty() {
                results.push(ResolvedLink {
                    kind: token.kind,
                    raw: token.raw,
                    target,
                    anchor,
                    label: token.label,
                    target_kind: LinkTargetKind::Note,
                    status: LinkStatus::Resolved,
                    candidates: vec![source_path.to_owned()],
                });
                continue;
            }

            let is_attachment =
                is_demo_attachment_ext(&target) || matches!(token.kind, LinkKind::MarkdownImage);
            let target_kind = if is_attachment {
                LinkTargetKind::Attachment
            } else {
                LinkTargetKind::Note
            };

            let candidates = match token.kind {
                LinkKind::Markdown | LinkKind::MarkdownImage => {
                    let normalized = resolve_demo_relative(source_path, &target);
                    match (normalized, target_kind) {
                        (Some(path), LinkTargetKind::Note) => self
                            .notes
                            .iter()
                            .find(|n| n.path == path || n.path == format!("{path}.md"))
                            .map(|n| vec![n.path.clone()])
                            .unwrap_or_default(),
                        (Some(path), LinkTargetKind::Attachment) => self
                            .attachments
                            .iter()
                            .find(|a| a.path == path)
                            .map(|a| vec![a.path.clone()])
                            .unwrap_or_default(),
                        _ => Vec::new(),
                    }
                }
                LinkKind::Wiki | LinkKind::WikiEmbed => match target_kind {
                    LinkTargetKind::Attachment => {
                        let mut matches: Vec<String> = self
                            .attachments
                            .iter()
                            .filter(|a| {
                                if target.contains('/') {
                                    a.path == target || a.path.ends_with(&format!("/{target}"))
                                } else {
                                    name(&a.path) == target
                                }
                            })
                            .map(|a| a.path.clone())
                            .collect();
                        matches.sort();
                        matches
                    }
                    LinkTargetKind::Note => {
                        let with_md = if target.ends_with(".md") {
                            target.clone()
                        } else {
                            format!("{target}.md")
                        };
                        let mut matches: Vec<String> = self
                            .notes
                            .iter()
                            .filter(|n| {
                                if with_md.contains('/') {
                                    n.path == with_md || n.path.ends_with(&format!("/{with_md}"))
                                } else {
                                    name(&n.path) == with_md
                                }
                            })
                            .map(|n| n.path.clone())
                            .collect();
                        matches.sort();
                        matches
                    }
                },
            };

            let status = match candidates.len() {
                0 => LinkStatus::Unresolved,
                1 => LinkStatus::Resolved,
                _ => LinkStatus::Ambiguous,
            };
            results.push(ResolvedLink {
                kind: token.kind,
                raw: token.raw,
                target,
                anchor,
                label: token.label,
                target_kind,
                status,
                candidates,
            });
        }
        results
    }
}

struct DemoToken {
    kind: LinkKind,
    raw: String,
    dest: String,
    label: String,
}

fn extract_demo_tokens(content: &str) -> Vec<DemoToken> {
    let mut tokens = Vec::new();
    for line in content.lines() {
        let mut rest = line;
        while let Some(pos) = rest.find("[[") {
            let embedded = rest[..pos].ends_with('!');
            let after = &rest[pos + 2..];
            let Some(end) = after.find("]]") else {
                break;
            };
            let inner = &after[..end];
            let (dest, label) = inner
                .split_once('|')
                .map_or((inner, inner), |(d, l)| (d, l));
            tokens.push(DemoToken {
                kind: if embedded {
                    LinkKind::WikiEmbed
                } else {
                    LinkKind::Wiki
                },
                raw: if embedded {
                    format!("![[{inner}]]")
                } else {
                    format!("[[{inner}]]")
                },
                dest: dest.trim().into(),
                label: label.trim().into(),
            });
            rest = &after[end + 2..];
        }

        let mut rest = line;
        while let Some(open_bracket) = rest.find('[') {
            if rest[open_bracket..].starts_with("[[") {
                rest = &rest[open_bracket + 2..];
                continue;
            }
            let image = rest[..open_bracket].ends_with('!');
            let after_open = &rest[open_bracket + 1..];
            let Some(mid) = after_open.find("](") else {
                break;
            };
            let label = &after_open[..mid];
            let after_mid = &after_open[mid + 2..];
            let Some(close_paren) = after_mid.find(')') else {
                break;
            };
            let dest = &after_mid[..close_paren];
            if !dest.starts_with("http://") && !dest.starts_with("https://") {
                tokens.push(DemoToken {
                    kind: if image {
                        LinkKind::MarkdownImage
                    } else {
                        LinkKind::Markdown
                    },
                    raw: if image {
                        format!("![{label}]({dest})")
                    } else {
                        format!("[{label}]({dest})")
                    },
                    dest: dest.trim().into(),
                    label: label.trim().into(),
                });
            }
            rest = &after_mid[close_paren + 1..];
        }
    }
    tokens
}

fn parse_demo_headings(content: &str) -> Vec<Heading> {
    let mut headings = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let text = trimmed[hashes..].trim().to_owned();
            if !text.is_empty() {
                headings.push(Heading {
                    level: hashes as u8,
                    anchor: text.clone(),
                    text,
                    line: idx + 1,
                });
            }
        }
    }
    headings
}

fn is_demo_attachment_ext(target: &str) -> bool {
    target.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf"
        )
    })
}

fn resolve_demo_relative(source_path: &str, raw_target: &str) -> Option<String> {
    let mut stack: Vec<&str> = parent(source_path)
        .filter(|p| !p.is_empty())
        .map(|p| p.split('/').collect())
        .unwrap_or_default();
    for seg in raw_target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            part => stack.push(part),
        }
    }
    (!stack.is_empty()).then(|| stack.join("/"))
}

fn demo_png_bytes() -> Vec<u8> {
    let mut img = image::RgbaImage::new(120, 64);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let border = !(3..117).contains(&x) || !(3..61).contains(&y);
        *pixel = if border {
            image::Rgba([180, 229, 207, 255])
        } else {
            image::Rgba([41, 70, 61, 255])
        };
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode demo png");
    out
}

const DEMO_PDF_BYTES: &[u8] = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n%%EOF\n";

pub(crate) fn parent(path: &str) -> Option<&str> {
    (!path.is_empty()).then(|| path.rsplit_once('/').map_or("", |(parent, _)| parent))
}

pub(crate) fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(crate) const INTRO_PATH: &str = "KnowledgeOS 시작하기.md";

const NOTES: &[(&str, &str)] = &[
    (
        INTRO_PATH,
        "---\ntitle: KnowledgeOS 시작하기\ntags: [guide, desktop]\n---\n\n# KnowledgeOS 시작하기\n\n생각을 기록하고, 연결하고, 다시 찾는 공간입니다.\n\n## 작업공간 둘러보기\n\n- 왼쪽에서 폴더를 선택합니다.\n- 가운데 목록에서 Markdown 문서를 열거나 `+ 새 노트`로 문서를 만듭니다.\n- 편집 모드에서 저장 단축키(`Cmd/Ctrl + S`)로 저장하고, 검색 단축키(`Cmd/Ctrl + F`)로 검색창으로 이동합니다.\n\n## 원본과 기록\n\nMarkdown 파일의 YAML 속성과 [[작업 메모#이번 주]] 같은 링크 원문을 그대로 유지합니다.\n- 상대 링크: [개발 계획](./프로젝트/개발 계획.md#이번 단계)\n- 동명 노트 선택: [[공통 메모#요약]]\n- 첨부 이미지: ![[구성도.png]]\n- 첨부 PDF: ![[설계 사양.pdf]]\n",
    ),
    (
        "작업 메모.md",
        "# 작업 메모\n\n## 이번 주\n\n- 데스크톱에서 작업공간 열기\n- 한글 검색 확인\n- [[KnowledgeOS 시작하기#원본과 기록]] 다시 읽기\n",
    ),
    (
        "프로젝트/개발 계획.md",
        "# 개발 계획\n\n## 이번 단계\n\n파일 탐색부터 작성·저장·링크 연결·첨부 열람까지 데스크톱에서 확인합니다.\n\n참고: [시작하기](../KnowledgeOS 시작하기.md)\n",
    ),
    (
        "프로젝트/공통 메모.md",
        "# 공통 메모 (프로젝트)\n\n## 요약\n\n프로젝트 폴더에 있는 동명 노트입니다.\n",
    ),
    (
        "프로젝트/회의/설계 회의.md",
        "# 설계 회의\n\n## 결정\n\n문서 탐색과 본문 편집을 한 창에서 이어갑니다.\n",
    ),
    (
        "리서치/검색 메모.md",
        "# 검색 메모\n\n본문의 한글 키워드를 검색할 수 있습니다.\n",
    ),
    (
        "리서치/공통 메모.md",
        "# 공통 메모 (리서치)\n\n## 요약\n\n리서치 폴더에 있는 동명 노트입니다.\n",
    ),
    (
        "일지/오늘의 기록.md",
        "# 오늘의 기록\n\n가장 자주 읽는 프로젝트 문서를 정리했습니다.\n",
    ),
];
