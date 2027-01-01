use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static SERVER_SEQ: AtomicU64 = AtomicU64::new(0);

use crate::{
    api::{Api, Error, LinkStatus, LinkTargetKind},
    app::{Pending, SaveState, Workspace},
    attachments::{AttachmentCache, decode_png_rgba},
    drafts::{DraftStore, sha256_hex, sha256_prefixed},
    workspace::{Job, Reply},
};

fn resolve_backend_bin() -> PathBuf {
    if let Ok(path) = std::env::var("KNOWLEDGEOS_BACKEND_BIN")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    let exe_name = format!("knowledgeos-backend{}", std::env::consts::EXE_SUFFIX);
    let target_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../backend/target");
    for profile in ["release", "debug"] {
        let candidate = target_root.join(profile).join(&exe_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!(
        "set KNOWLEDGEOS_BACKEND_BIN or build backend first (expected {} or {})",
        target_root.join("release").join(&exe_name).display(),
        target_root.join("debug").join(&exe_name).display(),
    );
}

struct BackendServer {
    child: Child,
    root: PathBuf,
    vault: PathBuf,
    address: String,
    reader_key: String,
    editor_key: String,
}

impl BackendServer {
    fn start() -> Self {
        let bin = resolve_backend_bin();
        let seq = SERVER_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "knowledgeos-desktop-axum-live-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let vault = root.join("vault");
        let state = root.join("state");
        fs::create_dir_all(vault.join("team/notes")).unwrap();
        fs::create_dir_all(vault.join("team/private")).unwrap();
        fs::create_dir_all(&state).unwrap();

        fs::write(
            vault.join("team/notes/sample.md"),
            "# 공유 문서\n합성검색\n",
        )
        .unwrap();
        fs::write(
            vault.join("team/private/secret.md"),
            "# 비공개 문서\n합성검색\n",
        )
        .unwrap();

        let reader_key = "11".repeat(32);
        let editor_key = "22".repeat(32);
        let accounts = serde_json::json!([
            {
                "id": "reader",
                "role": "reader",
                "root": "team/notes",
                "login_token_sha256": sha256_hex(reader_key.as_bytes()),
            },
            {
                "id": "editor",
                "role": "editor",
                "root": "team/notes",
                "login_token_sha256": sha256_hex(editor_key.as_bytes()),
            },
        ]);
        let accounts_file = root.join("accounts.json");
        fs::write(&accounts_file, serde_json::to_vec(&accounts).unwrap()).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let address = format!("127.0.0.1:{port}");
        let origin = format!("http://{address}");

        let child = Command::new(bin)
            .env("KNOWLEDGEOS_BIND_ADDRESS", &address)
            .env("KNOWLEDGEOS_KNOWLEDGE_ROOT", &vault)
            .env("KNOWLEDGEOS_STATE_ROOT", &state)
            .env("KNOWLEDGEOS_WEB_ACCOUNTS_FILE", &accounts_file)
            .env("KNOWLEDGEOS_TRUSTED_ORIGIN", &origin)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn knowledgeos-backend");

        let mut server = Self {
            child,
            root,
            vault,
            address,
            reader_key,
            editor_key,
        };
        server.wait_ready();
        server
    }

    fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let probe = format!(
            "GET /api/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            self.address
        );
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("poll backend child") {
                panic!(
                    "backend exited before becoming ready on {} (status: {status})",
                    self.address
                );
            }
            if let Ok(mut stream) = std::net::TcpStream::connect(&self.address) {
                let io_timeout = Some(Duration::from_secs(2));
                let _ = stream.set_write_timeout(io_timeout);
                let _ = stream.set_read_timeout(io_timeout);
                if stream.write_all(probe.as_bytes()).is_ok() {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = stream.read(&mut buf)
                        && (buf[..n].starts_with(b"HTTP/1.1 200")
                            || buf[..n].starts_with(b"HTTP/1.0 200"))
                    {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "backend did not return HTTP 200 on /api/health at {}",
            self.address
        );
    }

    fn vault_file(&self, rel: &str) -> PathBuf {
        self.vault.join(rel)
    }

    fn draft_dir(&self) -> PathBuf {
        self.root.join("drafts")
    }
}

impl Drop for BackendServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
#[ignore = "requires live backend binary via KNOWLEDGEOS_BACKEND_BIN"]
fn live_axum_end_to_end_reader_editor_create_save_conflict_and_restart_recovery() {
    let server = BackendServer::start();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        // 1. Reader account: allowed scope only, Korean search, read-only, logout.
        let reader = Api::login(&server.address, "reader", &server.reader_key)
            .await
            .expect("reader login");
        assert!(!reader.can_edit());
        assert_eq!(reader.root(), "team/notes");

        let dir = reader.directory(reader.root()).await.unwrap();
        assert_eq!(dir.path, "team/notes");
        assert_eq!(dir.entries.len(), 1);
        assert_eq!(dir.entries[0].path, "team/notes/sample.md");

        assert_eq!(
            reader.document("team/private/secret.md").await,
            Err(Error::Forbidden)
        );
        let hits = reader.search("합성검색").await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "team/notes/sample.md");

        let sample = reader.document("team/notes/sample.md").await.unwrap();
        assert_eq!(sample.content, "# 공유 문서\n합성검색\n");
        assert_eq!(
            reader
                .create_document("team/notes/blocked.md", "# blocked\n")
                .await,
            Err(Error::Forbidden)
        );
        assert_eq!(
            reader
                .update_document("team/notes/sample.md", "# edit\n", &sample.hash)
                .await,
            Err(Error::Forbidden)
        );
        reader.logout().await.unwrap();
        assert_eq!(
            reader.document("team/notes/sample.md").await,
            Err(Error::LoginRequired)
        );

        // 2. Editor account: create Korean+space note with YAML + wikilinks + relative links, save, reopen, search.
        let editor = Api::login(&server.address, "editor", &server.editor_key)
            .await
            .expect("editor login");
        assert!(editor.can_edit());

        let note_path = "team/notes/회의 메모 2026.md";
        let initial_content = "\
---
title: 회의 메모 2026
tags:
  - macos
  - obsidian
---

# 회의 메모 2026

- 위키링크: [[공유 문서#개요]]
- 첨부: ![[도표.png]]
- 상대 링크: [샘플 문서](./sample.md)
";
        let created = editor
            .create_document(note_path, initial_content)
            .await
            .expect("create Korean+space note");
        assert_eq!(created.path, note_path);
        assert_eq!(created.content, initial_content);
        assert_eq!(
            fs::read_to_string(server.vault_file(note_path)).unwrap(),
            initial_content
        );
        assert_eq!(
            editor.create_document(note_path, "# duplicate\n").await,
            Err(Error::AlreadyExists)
        );

        let updated_content = format!("{initial_content}\n## 추가 기록\n맥 저장 검증 완료.\n");
        let saved = editor
            .update_document(note_path, &updated_content, &created.hash)
            .await
            .expect("save updated note");
        assert_ne!(saved.hash, created.hash);
        assert_eq!(saved.content, updated_content);

        let reopened = editor.document(note_path).await.expect("reopen note");
        assert_eq!(reopened.content, updated_content);
        assert_eq!(reopened.hash, saved.hash);
        assert_eq!(
            fs::read_to_string(server.vault_file(note_path)).unwrap(),
            updated_content
        );

        let search_hits = editor.search("맥 저장 검증").await.unwrap();
        assert_eq!(search_hits.len(), 1);
        assert_eq!(search_hits[0].path, note_path);

        // 3. Base hash 409 conflict + disk preservation + restart recovery via DraftStore + Workspace.
        let draft_store = DraftStore::in_dir(server.draft_dir());
        let dir_listing = editor.directory(editor.root()).await.unwrap();
        let mut ws = Workspace::new(
            editor.origin(),
            editor.account().to_owned(),
            editor.can_edit(),
            dir_listing.clone(),
            false,
            Some(&draft_store),
        );
        ws.apply(
            Reply::Document {
                document: reopened.clone(),
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&draft_store),
        );
        let mac_draft = format!("{updated_content}\nMac 로컬 미저장 초안\n");
        ws.set_active_draft_for_test(mac_draft.clone());

        // External edit directly on disk before Mac attempts to save.
        let external_content = format!("{updated_content}\n외부 편집기에서 먼저 저장함\n");
        fs::write(server.vault_file(note_path), &external_content).unwrap();

        let conflict = editor
            .update_document(note_path, &mac_draft, &reopened.hash)
            .await
            .expect_err("expected 409 write_conflict");
        assert!(matches!(
            conflict,
            Error::Conflict {
                current_hash: Some(_)
            }
        ));
        assert_eq!(
            fs::read_to_string(server.vault_file(note_path)).unwrap(),
            external_content
        );
        ws.apply_save_error(note_path, &conflict, "conflict".into(), Some(&draft_store));
        assert_eq!(ws.active_save_state_for_test(), Some(SaveState::Conflict));

        // Simulate full app restart (new session + fresh Workspace + same DraftStore).
        editor.logout().await.unwrap();
        let editor2 = Api::login(&server.address, "editor", &server.editor_key)
            .await
            .expect("editor relogin");
        let latest = editor2.document(note_path).await.unwrap();
        assert_eq!(latest.content, external_content);

        let mut ws2 = Workspace::new(
            editor2.origin(),
            editor2.account().to_owned(),
            editor2.can_edit(),
            dir_listing.clone(),
            false,
            Some(&draft_store),
        );
        assert_eq!(ws2.saved_draft_paths_for_test(), &[note_path.to_owned()]);
        ws2.apply(
            Reply::Document {
                document: latest.clone(),
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&draft_store),
        );
        assert!(ws2.has_conflicting_recovery_for_test());
        ws2.resume_active_recovered_draft_for_test();
        assert_eq!(ws2.active_draft_for_test(), Some(mac_draft.as_str()));
        assert_eq!(ws2.active_save_state_for_test(), Some(SaveState::Conflict));

        // 4. Clean restart recovery (no external conflict) -> resume -> save -> draft cleared.
        draft_store
            .remove(&editor2.origin(), editor2.account(), note_path)
            .unwrap();
        let clean_draft = format!("{external_content}\n앱 재실행 후 이어쓰기 저장\n");
        let mut ws3 = Workspace::new(
            editor2.origin(),
            editor2.account().to_owned(),
            editor2.can_edit(),
            dir_listing.clone(),
            false,
            Some(&draft_store),
        );
        ws3.apply(
            Reply::Document {
                document: latest.clone(),
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&draft_store),
        );
        ws3.set_active_draft_for_test(clean_draft.clone());
        ws3.persist_active_draft(Some(&draft_store));

        let mut ws4 = Workspace::new(
            editor2.origin(),
            editor2.account().to_owned(),
            editor2.can_edit(),
            dir_listing,
            false,
            Some(&draft_store),
        );
        ws4.apply(
            Reply::Document {
                document: latest.clone(),
                metadata: None,
                anchor: None,
            },
            Some(Pending::Load),
            Some(&draft_store),
        );
        assert!(!ws4.has_conflicting_recovery_for_test());
        ws4.resume_active_recovered_draft_for_test();
        assert_eq!(ws4.active_save_state_for_test(), Some(SaveState::Dirty));

        let final_doc = editor2
            .update_document(note_path, &clean_draft, &latest.hash)
            .await
            .expect("save recovered clean draft");
        ws4.apply(
            Reply::Saved {
                document: final_doc.clone(),
                metadata: None,
                saved_content: clean_draft.clone(),
            },
            Some(Pending::Save {
                path: note_path.into(),
            }),
            Some(&draft_store),
        );
        assert_eq!(ws4.active_save_state_for_test(), Some(SaveState::Clean));
        assert_eq!(ws4.saved_draft_paths_for_test(), &[] as &[String]);
        assert_eq!(
            fs::read_to_string(server.vault_file(note_path)).unwrap(),
            clean_draft
        );

        let _ = Path::new(&server.root);
        editor2.logout().await.unwrap();
    });
}

#[test]
#[ignore = "requires live backend binary via KNOWLEDGEOS_BACKEND_BIN"]
fn live_axum_links_disambiguation_backlinks_and_attachments_preserve_bytes_and_scope() {
    let server = BackendServer::start();
    for dir in [
        "team/notes/a",
        "team/notes/b",
        "team/notes/_attachments",
        "team/private/_attachments",
    ] {
        fs::create_dir_all(server.vault_file(dir)).unwrap();
    }

    let mut png_bytes = Vec::new();
    let img = image::RgbaImage::from_pixel(3, 3, image::Rgba([41, 70, 61, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let pdf_bytes = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n".to_vec();

    fs::write(
        server.vault_file("team/notes/회의 메모 2026.md"),
        "---\ntitle: 회의 메모 2026\n---\n\n# 회의 메모 2026\n\n## 핵심 안건\n\n- 상대: [공통 A](./a/공통%20노트.md#개요)\n- 동명: [[공통 노트#상세|공통 보기]]\n- 경로지정: [[b/공통 노트]]\n- 자체앵커: [[#핵심 안건]]\n- PNG: ![[설계 도표.png]]\n- PDF: ![[사양 문서.pdf]]\n- 비공개: [비밀](../private/secret.md)\n- 비공개첨부: ![[비밀 도표.png]]\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/notes/a/공통 노트.md"),
        "# 공통 노트 A\n\n## 개요\n\n[[회의 메모 2026#핵심 안건]]\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/notes/b/공통 노트.md"),
        "# 공통 노트 B\n\n## 상세\n\n[회의로](../회의%20메모%202026.md)\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/private/공통 노트.md"),
        "# 비공개 동명 노트\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/private/secret.md"),
        "# 비밀\n\n[[회의 메모 2026]]\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/notes/_attachments/설계 도표.png"),
        &png_bytes,
    )
    .unwrap();
    fs::write(
        server.vault_file("team/notes/_attachments/사양 문서.pdf"),
        &pdf_bytes,
    )
    .unwrap();
    fs::write(
        server.vault_file("team/private/_attachments/비밀 도표.png"),
        &png_bytes,
    )
    .unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let reader = Api::login(&server.address, "reader", &server.reader_key)
            .await
            .expect("reader login");

        let note_path = "team/notes/회의 메모 2026.md";
        let doc = reader.document(note_path).await.expect("read note");
        let meta = reader.metadata(note_path).await.expect("read metadata");
        assert_eq!(meta.path, note_path);

        // Private backlink and private duplicate note are never exposed.
        let backlink_paths: Vec<&str> = meta.backlinks.iter().map(|b| b.path.as_str()).collect();
        assert_eq!(
            backlink_paths,
            vec!["team/notes/a/공통 노트.md", "team/notes/b/공통 노트.md"]
        );

        let dir_listing = reader.directory(reader.root()).await.unwrap();
        let mut ws = Workspace::new(
            reader.origin(),
            reader.account().to_owned(),
            reader.can_edit(),
            dir_listing,
            false,
            None,
        );
        ws.apply(
            Reply::Document {
                document: doc,
                metadata: Some(meta.clone()),
                anchor: None,
            },
            Some(Pending::Load),
            None,
        );

        // Relative Markdown link with heading anchor opens exact target.
        match ws.activate_link_raw_for_test("[공통 A](./a/공통%20노트.md#개요)") {
            Some((
                Job::Open {
                    path,
                    anchor: Some(anchor),
                },
                Pending::Load,
            )) => {
                assert_eq!(path, "team/notes/a/공통 노트.md");
                assert_eq!(anchor, "개요");
                let target_doc = reader.document(&path).await.unwrap();
                let target_meta = reader.metadata(&path).await.unwrap();
                assert!(target_meta.headings.iter().any(|h| h.text == anchor));
                assert!(target_doc.content.contains("## 개요"));
            }
            _ => panic!("expected relative link to resolve to team/notes/a/공통 노트.md#개요"),
        }

        // Ambiguous wikilink presents only scoped candidates and lets user pick candidate #1.
        assert!(
            ws.activate_link_raw_for_test("[[공통 노트#상세|공통 보기]]")
                .is_none()
        );
        let disambiguation = ws.disambiguation_for_test().expect("disambiguation banner");
        assert_eq!(
            disambiguation.candidates,
            vec![
                "team/notes/a/공통 노트.md".to_owned(),
                "team/notes/b/공통 노트.md".to_owned(),
            ]
        );
        match ws.choose_disambiguation_for_test(1) {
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
            _ => panic!("expected disambiguation choice to open team/notes/b/공통 노트.md#상세"),
        }

        // Unscoped links are unresolved, never leaked.
        let private_link = meta
            .links
            .iter()
            .find(|link| link.raw == "[비밀](../private/secret.md)")
            .unwrap();
        assert_eq!(private_link.status, LinkStatus::Unresolved);

        // PNG and PDF attachments open within scope and preserve exact original bytes.
        let png_link = meta
            .links
            .iter()
            .find(|link| link.raw == "![[설계 도표.png]]")
            .unwrap();
        assert_eq!(png_link.target_kind, LinkTargetKind::Attachment);
        assert_eq!(png_link.status, LinkStatus::Resolved);
        let fetched_png = reader.attachment(&png_link.candidates[0]).await.unwrap();
        assert_eq!(fetched_png.content_type, "image/png");
        assert_eq!(fetched_png.bytes, png_bytes);
        assert_eq!(fetched_png.sha256, sha256_prefixed(&png_bytes));
        assert!(decode_png_rgba(&fetched_png.bytes).is_some());

        let pdf_link = meta
            .links
            .iter()
            .find(|link| link.raw == "![[사양 문서.pdf]]")
            .unwrap();
        assert_eq!(pdf_link.target_kind, LinkTargetKind::Attachment);
        assert_eq!(pdf_link.status, LinkStatus::Resolved);
        let fetched_pdf = reader.attachment(&pdf_link.candidates[0]).await.unwrap();
        assert_eq!(fetched_pdf.content_type, "application/pdf");
        assert_eq!(fetched_pdf.bytes, pdf_bytes);
        assert_eq!(fetched_pdf.sha256, sha256_prefixed(&pdf_bytes));

        // Materialized local files for external viewer preserve exact bytes.
        let cache = AttachmentCache::in_dir(server.root.join("attachments"));
        let saved_png = cache
            .materialize(&reader.origin(), reader.account(), &fetched_png)
            .unwrap();
        let saved_pdf = cache
            .materialize(&reader.origin(), reader.account(), &fetched_pdf)
            .unwrap();
        assert_eq!(fs::read(saved_png).unwrap(), png_bytes);
        assert_eq!(fs::read(saved_pdf).unwrap(), pdf_bytes);

        // Out-of-scope metadata & attachments are rejected with 403 Forbidden.
        assert_eq!(
            reader.metadata("team/private/secret.md").await,
            Err(Error::Forbidden)
        );
        assert_eq!(
            reader
                .attachment("team/private/_attachments/비밀 도표.png")
                .await,
            Err(Error::Forbidden)
        );

        reader.logout().await.unwrap();
    });
}

#[test]
#[ignore = "requires live backend binary via KNOWLEDGEOS_BACKEND_BIN"]
fn live_axum_vault_organize_create_folder_move_with_link_update_and_trash_restore() {
    let server = BackendServer::start();
    fs::create_dir_all(server.vault_file("team/notes/원래폴더")).unwrap();
    fs::write(
        server.vault_file("team/notes/원래폴더/이동 메모.md"),
        "# 이동 메모\n\n## 요약\n\n복원검색대상토큰\n",
    )
    .unwrap();
    fs::write(
        server.vault_file("team/notes/참조 문서.md"),
        "# 참조 문서\n\n- 상대: [이동 메모](./원래폴더/이동%20메모.md#요약)\n- 위키: [[이동 메모#요약|메모 보기]]\n",
    )
    .unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let editor = Api::login(&server.address, "editor", &server.editor_key)
            .await
            .expect("editor login");

        // 1. Create folder.
        let created_dir = editor
            .create_directory("team/notes/정리함")
            .await
            .expect("create directory");
        assert_eq!(created_dir, "team/notes/정리함");

        // 2. Move & rename note -> relative link and wikilink in 참조 문서.md are updated.
        let moved = editor
            .move_entry(
                "team/notes/원래폴더/이동 메모.md",
                "team/notes/정리함/완성 메모.md",
            )
            .await
            .expect("move note");
        assert_eq!(moved.to, "team/notes/정리함/완성 메모.md");
        assert_eq!(moved.updated_links.len(), 1);
        assert_eq!(moved.updated_links[0].path, "team/notes/참조 문서.md");
        assert_eq!(moved.updated_links[0].rewrites, 2);

        let updated_ref = editor.document("team/notes/참조 문서.md").await.unwrap();
        assert!(
            updated_ref
                .content
                .contains("[이동 메모](./정리함/완성%20메모.md#요약)")
        );
        assert!(updated_ref.content.contains("[[완성 메모#요약|메모 보기]]"));

        // 3. Trash note -> excluded from search, appears in trash list, then restored and searchable again.
        let trashed = editor
            .trash_document("team/notes/정리함/완성 메모.md")
            .await
            .expect("trash note");
        assert!(trashed.trashed_path.starts_with("_trash/"));
        assert_eq!(editor.search("복원검색대상토큰").await.unwrap(), Vec::new());

        let trash_list = editor.list_trash().await.expect("list trash");
        assert_eq!(trash_list.len(), 1);
        assert_eq!(trash_list[0].trashed_path, trashed.trashed_path);

        let restored = editor
            .restore_trash(&trashed.trashed_path, None)
            .await
            .expect("restore note");
        assert_eq!(restored.restored_path, "team/notes/정리함/완성 메모.md");
        let hits = editor.search("복원검색대상토큰").await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "team/notes/정리함/완성 메모.md");

        editor.logout().await.unwrap();
    });
}

#[test]
#[ignore = "requires compiled knowledgeos-backend binary"]
fn standalone_local_core_lifecycle_create_search_restart_draft_recovery_and_single_writer() {
    use crate::{
        drafts::Draft,
        local_core::{LocalCore, LocalCoreError},
    };

    let seq = SERVER_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "knowledgeos-desktop-standalone-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let vault_dir = root.join("my-vault");
    let state_dir = root.join("standalone-state");
    let draft_store = DraftStore::in_dir(root.join("drafts"));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let (stable_origin, saved_hash, png_bytes) = {
        let core =
            LocalCore::start_with_state_root(&vault_dir, &state_dir).expect("start local core");

        // Starter note is seeded on a brand-new empty vault.
        assert!(vault_dir.join("KnowledgeOS 시작하기.md").is_file());

        // Ephemeral accounts file is deleted right after backend boot.
        let runtime_entries: Vec<_> = fs::read_dir(state_dir.join("runtime"))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(runtime_entries.is_empty());

        // Second writer against the same local Vault is blocked by OS single-writer lock.
        let second = LocalCore::start_with_state_root(&vault_dir, &state_dir);
        assert!(matches!(second, Err(LocalCoreError::VaultAlreadyOpen(_))));

        // Wrong credentials against the ephemeral loopback port are rejected.
        let wrong_login = runtime.block_on(Api::login(
            &core.address_string(),
            core.account(),
            &"00".repeat(32),
        ));
        assert!(matches!(wrong_login, Err(Error::LoginRequired)));

        // Authorized owner can create folders, notes, read attachments, and search Korean text.
        let api = runtime
            .block_on(Api::login(
                &core.address_string(),
                core.account(),
                core.ephemeral_key(),
            ))
            .expect("standalone login");
        assert!(api.can_edit());
        assert_eq!(api.root(), "");

        runtime
            .block_on(api.create_directory("메모"))
            .expect("create folder");
        let created = runtime
            .block_on(api.create_document(
                "메모/로컬 독립 테스트.md",
                "# 로컬 독립 테스트\n\n로컬독립검색토큰\n![[도표.png]]\n",
            ))
            .expect("create note");

        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([24, 90, 72, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        fs::create_dir_all(vault_dir.join("메모/_attachments")).unwrap();
        fs::write(vault_dir.join("메모/_attachments/도표.png"), &png_bytes).unwrap();

        let attachment = runtime
            .block_on(api.attachment("메모/_attachments/도표.png"))
            .expect("read attachment");
        assert_eq!(attachment.bytes, png_bytes);
        assert!(decode_png_rgba(&attachment.bytes).is_some());

        let hits = runtime
            .block_on(api.search("로컬독립검색토큰"))
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "메모/로컬 독립 테스트.md");

        // Persist an unsaved local draft keyed by the port-independent stable origin.
        draft_store
            .save(&Draft::new(
                core.stable_origin(),
                core.account(),
                &created.path,
                &created.hash,
                "# 로컬 독립 테스트\n\n재시작 뒤에도 남아야 할 미저장 초안\n".into(),
            ))
            .expect("save draft");

        runtime.block_on(api.logout()).expect("logout");
        let origin = core.stable_origin().to_owned();
        drop(core);
        (origin, created.hash, png_bytes)
    };

    // Restarting LocalCore on the same Vault uses a fresh ephemeral key/port while preserving data & draft origin.
    let core2 =
        LocalCore::start_with_state_root(&vault_dir, &state_dir).expect("restart local core");
    assert_eq!(core2.stable_origin(), stable_origin);
    let api2 = runtime
        .block_on(Api::login(
            &core2.address_string(),
            core2.account(),
            core2.ephemeral_key(),
        ))
        .expect("restarted standalone login");

    let reopened = runtime
        .block_on(api2.document("메모/로컬 독립 테스트.md"))
        .expect("reopen persisted note");
    assert_eq!(reopened.hash, saved_hash);

    let persisted_attachment = runtime
        .block_on(api2.attachment("메모/_attachments/도표.png"))
        .expect("reopen attachment");
    assert_eq!(persisted_attachment.bytes, png_bytes);

    let recovered = draft_store
        .load(
            core2.stable_origin(),
            core2.account(),
            "메모/로컬 독립 테스트.md",
        )
        .expect("draft recovered across restart with new ephemeral port");
    assert!(
        recovered
            .content
            .contains("재시작 뒤에도 남아야 할 미저장 초안")
    );
    assert_eq!(recovered.base_hash, saved_hash);

    runtime.block_on(api2.logout()).expect("logout 2");
    drop(core2);
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "spawns three live knowledgeos-backend processes (central + 2 standalone desktops); run with -- --include-ignored"]
fn standalone_desktop_two_way_sync_with_central_server_and_conflict_resolution() {
    use crate::{local_core::LocalCore, sync};

    let central = BackendServer::start();
    let seq = SERVER_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "knowledgeos-desktop-sync-live-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);

    let mac_vault = root.join("mac/vault");
    let mac_state = root.join("mac/state");
    let win_vault = root.join("win/vault");
    let win_state = root.join("win/state");
    fs::create_dir_all(mac_vault.join("team/notes")).unwrap();
    fs::create_dir_all(win_vault.join("team/notes")).unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let mac_core = LocalCore::start_with_state_root(&mac_vault, &mac_state).expect("mac core");
    let win_core = LocalCore::start_with_state_root(&win_vault, &win_state).expect("win core");
    let mac_api = runtime
        .block_on(Api::login(
            &mac_core.address_string(),
            mac_core.account(),
            mac_core.ephemeral_key(),
        ))
        .expect("mac login");
    let win_api = runtime
        .block_on(Api::login(
            &win_core.address_string(),
            win_core.account(),
            win_core.ephemeral_key(),
        ))
        .expect("win login");

    let mac_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "Mac-Standalone",
        ))
        .expect("connect mac");
    let win_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "Windows-Standalone",
        ))
        .expect("connect win");

    // Initial snapshot hydrate on both standalone desktops.
    let s_mac = runtime
        .block_on(sync::run_sync_cycle(&mac_api, &mac_conn))
        .expect("mac initial sync");
    let s_win = runtime
        .block_on(sync::run_sync_cycle(&win_api, &win_conn))
        .expect("win initial sync");
    assert_eq!(s_mac.conflicts, Vec::new());
    assert_eq!(s_win.conflicts, Vec::new());
    assert_eq!(
        fs::read_to_string(mac_vault.join("team/notes/sample.md")).unwrap(),
        "# 공유 문서\n합성검색\n"
    );
    assert_eq!(
        fs::read_to_string(win_vault.join("team/notes/sample.md")).unwrap(),
        "# 공유 문서\n합성검색\n"
    );

    // Offline edits on both standalone desktops: same note + distinct new notes.
    let mac_edit = "# 공유 문서\nMac 오프라인 수정\n";
    let win_edit = "# 공유 문서\nWindows 오프라인 수정\n";
    fs::write(mac_vault.join("team/notes/sample.md"), mac_edit).unwrap();
    fs::write(mac_vault.join("team/notes/mac-only.md"), "# Mac 신규\n").unwrap();
    fs::write(win_vault.join("team/notes/sample.md"), win_edit).unwrap();
    fs::write(win_vault.join("team/notes/win-only.md"), "# Windows 신규\n").unwrap();

    // Mac syncs first -> pushes cleanly.
    let after_mac = runtime
        .block_on(sync::run_sync_cycle(&mac_api, &mac_conn))
        .expect("mac push");
    assert_eq!(after_mac.conflicts, Vec::new());

    // Windows syncs -> pulls Mac's new note, pushes its own new note, preserves conflict without overwriting!
    let after_win = runtime
        .block_on(sync::run_sync_cycle(&win_api, &win_conn))
        .expect("win sync with conflict");
    assert_eq!(after_win.conflicts.len(), 1);
    assert_eq!(after_win.conflicts[0].path, "team/notes/sample.md");
    assert_eq!(
        fs::read_to_string(win_vault.join("team/notes/sample.md")).unwrap(),
        win_edit
    );
    assert_eq!(
        fs::read_to_string(win_vault.join("team/notes/mac-only.md")).unwrap(),
        "# Mac 신규\n"
    );

    // Resolve conflict on Windows by keeping local edit & re-pushing, then sync Mac to converge.
    let entity_id = after_win.conflicts[0].entity_id.clone();
    let resolved = runtime
        .block_on(sync::resolve_conflict(
            &win_api,
            Some(&win_conn),
            &entity_id,
            true,
        ))
        .expect("resolve keep local");
    assert_eq!(resolved.conflicts, Vec::new());

    let converged_mac = runtime
        .block_on(sync::run_sync_cycle(&mac_api, &mac_conn))
        .expect("mac converge");
    assert_eq!(converged_mac.conflicts, Vec::new());
    assert_eq!(
        fs::read_to_string(mac_vault.join("team/notes/sample.md")).unwrap(),
        win_edit
    );
    assert_eq!(
        fs::read_to_string(mac_vault.join("team/notes/win-only.md")).unwrap(),
        "# Windows 신규\n"
    );

    let _ = runtime.block_on(mac_api.logout());
    let _ = runtime.block_on(win_api.logout());
    drop(mac_core);
    drop(win_core);
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "spawns live central + desktop backend processes; run with -- --include-ignored"]
fn standalone_desktop_preserves_preexisting_local_note_on_first_connect_and_converges_after_restart()
 {
    use crate::{local_core::LocalCore, sync};

    let central = BackendServer::start();
    let seq = SERVER_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "knowledgeos-desktop-first-connect-conflict-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);

    let desk_vault = root.join("desk/vault");
    let desk_state = root.join("desk/state");
    fs::create_dir_all(desk_vault.join("team/notes")).unwrap();
    // Pre-existing local note at the SAME path as the central server's sample.md!
    let pre_local = "# 공유 문서\n최초 연결 전 로컬 작성본\n";
    fs::write(desk_vault.join("team/notes/sample.md"), pre_local).unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let desk_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "FirstConnect-Desktop",
        ))
        .expect("connect desk");

    let conflict_entity_id = {
        let desk_core =
            LocalCore::start_with_state_root(&desk_vault, &desk_state).expect("desk core");
        let desk_api = runtime
            .block_on(Api::login(
                &desk_core.address_string(),
                desk_core.account(),
                desk_core.ephemeral_key(),
            ))
            .expect("desk login");

        let status = runtime
            .block_on(sync::run_sync_cycle(&desk_api, &desk_conn))
            .expect("first connect sync");
        assert_eq!(status.conflicts.len(), 1);
        assert_eq!(status.conflicts[0].path, "team/notes/sample.md");
        assert_eq!(
            status.conflicts[0].local_content.as_deref(),
            Some(pre_local)
        );
        assert_eq!(
            status.conflicts[0].server_content.as_deref(),
            Some("# 공유 문서\n합성검색\n")
        );
        assert_eq!(
            fs::read_to_string(desk_vault.join("team/notes/sample.md")).unwrap(),
            pre_local
        );
        let eid = status.conflicts[0].entity_id.clone();
        let _ = runtime.block_on(desk_api.logout());
        drop(desk_core);
        eid
    };

    // Restart standalone desktop core and explicitly resolve with KeepLocal -> converges with central!
    {
        let restarted_core =
            LocalCore::start_with_state_root(&desk_vault, &desk_state).expect("restarted core");
        let restarted_api = runtime
            .block_on(Api::login(
                &restarted_core.address_string(),
                restarted_core.account(),
                restarted_core.ephemeral_key(),
            ))
            .expect("restarted login");

        let before_resolve = runtime
            .block_on(sync::fetch_local_status(
                &restarted_api,
                Some(&desk_conn),
                None,
                false,
            ))
            .expect("status after restart");
        assert_eq!(before_resolve.conflicts.len(), 1);
        assert_eq!(
            fs::read_to_string(desk_vault.join("team/notes/sample.md")).unwrap(),
            pre_local
        );

        let after_resolve = runtime
            .block_on(sync::resolve_conflict(
                &restarted_api,
                Some(&desk_conn),
                &conflict_entity_id,
                true,
            ))
            .expect("resolve keep local");
        assert_eq!(after_resolve.conflicts, Vec::new());
        assert_eq!(after_resolve.pending_outbox, 0);
        assert_eq!(
            fs::read_to_string(desk_vault.join("team/notes/sample.md")).unwrap(),
            pre_local
        );

        let central_api = runtime
            .block_on(Api::login(&central.address, "editor", &central.editor_key))
            .expect("central login");
        let central_doc = runtime
            .block_on(central_api.document("team/notes/sample.md"))
            .expect("central doc");
        assert_eq!(central_doc.content, pre_local);

        let _ = runtime.block_on(central_api.logout());
        let _ = runtime.block_on(restarted_api.logout());
        drop(restarted_core);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "spawns live central + desktop backend processes; run with -- --include-ignored"]
fn standalone_desktop_hydrates_101_plus_paginated_snapshot_preserves_concurrent_changes_and_resumes_after_interruption()
 {
    use crate::{local_core::LocalCore, sync};

    let central = BackendServer::start();
    // Create 105 markdown notes on central server (> default 100 snapshot page size -> 100 + 5 + sample.md = 106).
    for i in 0..105 {
        fs::write(
            central.vault_file(&format!("team/notes/page-{i:03}.md")),
            format!("# Page {i:03}\ncontent for page {i:03}\n"),
        )
        .unwrap();
    }

    let seq = SERVER_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "knowledgeos-desktop-paginated-sync-{}-{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);

    let desk1_vault = root.join("desk1/vault");
    let desk1_state = root.join("desk1/state");
    let desk2_vault = root.join("desk2/vault");
    let desk2_state = root.join("desk2/state");
    fs::create_dir_all(desk1_vault.join("team/notes")).unwrap();
    fs::create_dir_all(desk2_vault.join("team/notes")).unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let desk1_core =
        LocalCore::start_with_state_root(&desk1_vault, &desk1_state).expect("desk1 core");
    let desk1_api = runtime
        .block_on(Api::login(
            &desk1_core.address_string(),
            desk1_core.account(),
            desk1_core.ephemeral_key(),
        ))
        .expect("desk1 login");
    let desk1_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "Paginated-Desk1",
        ))
        .expect("connect desk1");

    // 1. Initial multi-page snapshot hydrate MUST fetch all 106 notes (100 + 6).
    let status1 = runtime
        .block_on(sync::run_sync_cycle(&desk1_api, &desk1_conn))
        .expect("desk1 initial paginated sync");
    assert_eq!(status1.conflicts, Vec::new());
    assert!(status1.last_seq.is_some());
    for i in 0..105 {
        let path = desk1_vault.join(format!("team/notes/page-{i:03}.md"));
        assert!(
            path.is_file(),
            "paginated snapshot missed note {}",
            path.display()
        );
    }

    // 2. Desk2 connects, hydrates all 106 notes, then Desk1 creates 105 MORE notes (testing >100 incremental changes has_more + cross-device preservation).
    let desk2_core =
        LocalCore::start_with_state_root(&desk2_vault, &desk2_state).expect("desk2 core");
    let desk2_api = runtime
        .block_on(Api::login(
            &desk2_core.address_string(),
            desk2_core.account(),
            desk2_core.ephemeral_key(),
        ))
        .expect("desk2 login");
    let desk2_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "Paginated-Desk2",
        ))
        .expect("connect desk2");

    let status2_init = runtime
        .block_on(sync::run_sync_cycle(&desk2_api, &desk2_conn))
        .expect("desk2 initial sync");
    assert_eq!(status2_init.conflicts, Vec::new());
    for i in 0..105 {
        assert!(
            desk2_vault
                .join(format!("team/notes/page-{i:03}.md"))
                .is_file()
        );
    }

    // Create 105 new notes on central (simulating other device edits exceeding 100 change page limit)
    // AND edit one existing note on desk2 simultaneously so desk2 pushes + pulls without skipping other device's changes.
    for i in 0..105 {
        fs::write(
            central.vault_file(&format!("team/notes/delta-{i:03}.md")),
            format!("# Delta {i:03}\nfrom other device\n"),
        )
        .unwrap();
    }
    fs::write(
        desk2_vault.join("team/notes/desk2-local.md"),
        "# Desk2 Local\nconcurrent edit preserved\n",
    )
    .unwrap();

    let status2_after = runtime
        .block_on(sync::run_sync_cycle(&desk2_api, &desk2_conn))
        .expect("desk2 incremental paginated sync");
    assert_eq!(status2_after.conflicts, Vec::new());
    for i in 0..105 {
        let path = desk2_vault.join(format!("team/notes/delta-{i:03}.md"));
        assert!(
            path.is_file(),
            "paginated changes missed other device note {}",
            path.display()
        );
    }
    assert!(
        central.vault_file("team/notes/desk2-local.md").is_file(),
        "desk2 local note must be pushed cleanly alongside >100 remote deltas"
    );

    // 3. Chunked snapshot transfer (exercising the 32MiB body-limit chunking path with small 4KiB limit)
    //    and interrupted-before-commit restart recovery.
    let desk3_vault = root.join("desk3/vault");
    let desk3_state = root.join("desk3/state");
    fs::create_dir_all(desk3_vault.join("team/notes")).unwrap();
    let desk3_conn = runtime
        .block_on(sync::connect_device(
            &central.address,
            "editor",
            &central.editor_key,
            "Chunked-Desk3",
        ))
        .expect("connect desk3");

    // Pre-write a subset of matching notes to simulate an interrupted partial hydrate before cursor commit,
    // then restart LocalCore and run chunked hydrate.
    fs::write(
        desk3_vault.join("team/notes/page-000.md"),
        "# Page 000\ncontent for page 000\n",
    )
    .unwrap();
    {
        let core_a =
            LocalCore::start_with_state_root(&desk3_vault, &desk3_state).expect("desk3 core a");
        let api_a = runtime
            .block_on(Api::login(
                &core_a.address_string(),
                core_a.account(),
                core_a.ephemeral_key(),
            ))
            .expect("desk3 login a");
        let before = runtime
            .block_on(sync::fetch_local_status(
                &api_a,
                Some(&desk3_conn),
                None,
                false,
            ))
            .expect("status before restart");
        assert_eq!(before.last_seq, None);
        let _ = runtime.block_on(api_a.logout());
        drop(core_a);
    }
    {
        let core_b =
            LocalCore::start_with_state_root(&desk3_vault, &desk3_state).expect("desk3 core b");
        let api_b = runtime
            .block_on(Api::login(
                &core_b.address_string(),
                core_b.account(),
                core_b.ephemeral_key(),
            ))
            .expect("desk3 login b");

        // Force multi-chunk apply-snapshot (4 KiB target chunk size across 211+ notes -> dozens of chunks).
        let conflicts = runtime
            .block_on(sync::hydrate_from_snapshot_with_chunk_limit(
                &api_b,
                &desk3_conn,
                4096,
            ))
            .expect("chunked hydrate");
        assert_eq!(conflicts, 0);
        let after = runtime
            .block_on(sync::fetch_local_status(
                &api_b,
                Some(&desk3_conn),
                None,
                false,
            ))
            .expect("status after chunked hydrate");
        assert!(after.last_seq.is_some());
        for i in 0..105 {
            assert!(
                desk3_vault
                    .join(format!("team/notes/page-{i:03}.md"))
                    .is_file()
            );
            assert!(
                desk3_vault
                    .join(format!("team/notes/delta-{i:03}.md"))
                    .is_file()
            );
        }
        assert!(desk3_vault.join("team/notes/desk2-local.md").is_file());

        let _ = runtime.block_on(api_b.logout());
        drop(core_b);
    }

    let _ = runtime.block_on(desk1_api.logout());
    let _ = runtime.block_on(desk2_api.logout());
    drop(desk1_core);
    drop(desk2_core);
    let _ = fs::remove_dir_all(&root);
}
