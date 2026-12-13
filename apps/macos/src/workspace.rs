use std::{sync::mpsc, thread};

use eframe::egui;
use zeroize::Zeroizing;

use crate::{
    api::{Api, Directory, Document, Entry, Error, Kind, Match},
    drafts::sha256_prefixed,
};

pub(crate) enum Job {
    Login {
        address: String,
        account: String,
        key: Zeroizing<String>,
    },
    Demo,
    Directory(String),
    Search(String),
    Open(String),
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
    Logout,
}

pub(crate) enum Reply {
    Workspace {
        origin: String,
        account: String,
        can_edit: bool,
        directory: Directory,
        demo: bool,
    },
    Directory(Directory),
    Search(Vec<Match>),
    Document(Document),
    Created {
        document: Document,
        directory: Option<Directory>,
    },
    Saved {
        document: Document,
        saved_content: String,
    },
    LoggedOut,
}

enum Source {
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
        Job::Login {
            address,
            account,
            key,
        } => {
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
                demo: false,
            })
        }
        Job::Demo => {
            let vault = DemoVault::new();
            let directory = vault.directory("");
            *source = Some(Source::Demo(vault));
            Ok(Reply::Workspace {
                origin: "demo://local".into(),
                account: "demo".into(),
                can_edit: true,
                directory,
                demo: true,
            })
        }
        Job::Logout => {
            if let Some(Source::Local(api)) = source.take() {
                api.logout().await?;
            }
            Ok(Reply::LoggedOut)
        }
        job => {
            let reply = match source.as_mut().ok_or(Error::LoginRequired)? {
                Source::Local(api) => local(api, job).await,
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
        Job::Open(path) => api.document(&path).await.map(Reply::Document),
        Job::Create {
            path,
            content,
            directory,
        } => {
            let document = api.create_document(&path, &content).await?;
            let directory = api.directory(&directory).await.ok();
            Ok(Reply::Created {
                document,
                directory,
            })
        }
        Job::Save {
            path,
            content,
            base_hash,
        } => {
            let document = api.update_document(&path, &content, &base_hash).await?;
            Ok(Reply::Saved {
                document,
                saved_content: content,
            })
        }
        _ => unreachable!("session jobs are handled by the worker"),
    }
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

struct DemoVault {
    directories: Vec<String>,
    notes: Vec<DemoNote>,
}

impl DemoVault {
    fn new() -> Self {
        Self {
            directories: ["프로젝트", "프로젝트/회의", "리서치", "일지"]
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
        }
    }

    fn handle(&mut self, job: Job) -> Result<Reply, Error> {
        match job {
            Job::Directory(path) => Ok(Reply::Directory(self.directory(&path))),
            Job::Open(path) => self
                .notes
                .iter()
                .find(|note| note.path == path)
                .map(|note| Reply::Document(note.to_document()))
                .ok_or(Error::Response),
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
                let directory = Some(self.directory(&directory));
                Ok(Reply::Created {
                    document,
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
                Ok(Reply::Saved {
                    document: note.to_document(),
                    saved_content: content,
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
}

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
        "---\ntitle: KnowledgeOS 시작하기\ntags: [guide, macos]\n---\n\n# KnowledgeOS 시작하기\n\n생각을 기록하고, 연결하고, 다시 찾는 공간입니다.\n\n## 작업공간 둘러보기\n\n- 왼쪽에서 폴더를 선택합니다.\n- 가운데 목록에서 Markdown 문서를 열거나 `+ 새 노트`로 문서를 만듭니다.\n- 편집 모드에서 `Cmd + S`로 저장하고, `Cmd + F`로 검색창으로 이동합니다.\n\n## 원본과 기록\n\nMarkdown 파일의 YAML 속성과 [[작업 메모]] 같은 링크 원문을 그대로 유지합니다.\n같은 Vault를 사용하는 다른 클라이언트에서도 문서를 이어서 읽을 수 있습니다.\n",
    ),
    (
        "작업 메모.md",
        "# 작업 메모\n\n## 이번 주\n\n- Mac에서 작업공간 열기\n- 한글 검색 확인\n- 회의 노트 다시 읽기\n",
    ),
    (
        "프로젝트/개발 계획.md",
        "# 개발 계획\n\n## 이번 단계\n\n파일 탐색부터 작성·저장·충돌 복구까지 Mac에서 확인합니다.\n",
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
        "일지/오늘의 기록.md",
        "# 오늘의 기록\n\n가장 자주 읽는 프로젝트 문서를 정리했습니다.\n",
    ),
];
