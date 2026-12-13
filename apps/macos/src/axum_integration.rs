use std::{
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use crate::{
    api::{Api, Error},
    app::{Pending, SaveState, Workspace},
    drafts::{DraftStore, sha256_hex},
    workspace::Reply,
};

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
        let bin = std::env::var("KNOWLEDGEOS_BACKEND_BIN")
            .expect("set KNOWLEDGEOS_BACKEND_BIN to the compiled knowledgeos-backend binary");
        let root = std::env::temp_dir().join(format!(
            "knowledgeos-macos-axum-live-{}",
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
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn knowledgeos-backend");

        let server = Self {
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

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if std::net::TcpStream::connect(&self.address).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("backend did not start listening on {}", self.address);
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
            Reply::Document(reopened.clone()),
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
            Reply::Document(latest.clone()),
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
            Reply::Document(latest.clone()),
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
            Reply::Document(latest.clone()),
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
                saved_content: clean_draft.clone(),
            },
            Some(Pending::Save {
                path: note_path.into(),
            }),
            Some(&draft_store),
        );
        assert_eq!(ws4.active_save_state_for_test(), Some(SaveState::Clean));
        assert!(ws4.saved_draft_paths_for_test().is_empty());
        assert_eq!(
            fs::read_to_string(server.vault_file(note_path)).unwrap(),
            clean_draft
        );

        let _ = Path::new(&server.root);
        editor2.logout().await.unwrap();
    });
}
