#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

use std::fs;

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use knowledgeos_backend::{
    build_router_from_state,
    config::AppConfig,
    domain::{
        knowledge_object::identity::ObjectId,
        sync::{
            EntityId, EntityKind, LinkedMarkdownUpdate, LogGenerationId, OperationId,
            SyncChangeEvent, SyncEntityRecord, SyncOperationPayload, SyncOperationReceipt,
            SyncVaultId,
        },
    },
    infrastructure::{
        sync_store::{ChangesPage, ConflictResolution, SnapshotPage, SyncStore},
        vault::VaultRoot,
    },
    state::AppState,
};
use sha2::{Digest, Sha256};

const VALID_INK_FIXTURE: &str = include_str!("fixtures/ink/v1/valid-minimal.json");

const EDITOR_A_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const READER_A_TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EDITOR_B_TOKEN: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

async fn read_json(response: axum::response::Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

async fn register_device(app: &axum::Router, cookie: &str, device_name: &str) -> (String, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::post("/api/sync/v1/devices")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, cookie)
                .body(Body::from(
                    json!({ "device_name": device_name }).to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body = read_json(resp).await;
    (
        body["device_id"].as_str().expect("device_id").to_owned(),
        body["device_token"]
            .as_str()
            .expect("device_token")
            .to_owned(),
    )
}

async fn get_snapshot(app: &axum::Router, token: &str) -> SnapshotPage {
    let resp = app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    serde_json::from_slice(&bytes).expect("snapshot page")
}

async fn get_changes_raw(
    app: &axum::Router,
    token: &str,
    cursor: u64,
    generation: LogGenerationId,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::get(format!(
                "/api/sync/v1/changes?cursor={cursor}&log_generation={generation}"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request"),
        )
        .await
        .expect("response")
}

async fn fetch_blob_text(
    app: &axum::Router,
    token: &str,
    entity_id: EntityId,
    blob_id: &str,
) -> String {
    let resp = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/sync/v1/blobs/{blob_id}?entity_id={entity_id}"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

async fn submit_op(
    app: &axum::Router,
    token: &str,
    operation_id: OperationId,
    operation: &SyncOperationPayload,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::post("/api/sync/v1/operations")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(
                    json!({
                        "operation_id": operation_id.to_string(),
                        "operation": operation,
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response")
}

fn setup_central() -> (TempDir, AppState, axum::Router) {
    let root = TempDir::new().expect("root");
    let vault = root.path().join("central-vault");
    let state_root = root.path().join("central-state");
    fs::create_dir_all(vault.join("team-a")).expect("team-a");
    fs::create_dir_all(vault.join("team-b")).expect("team-b");

    let mut config = AppConfig::for_test(&vault);
    config.state_root.clone_from(&state_root);
    config.object_root = state_root.join("object-store");
    config.web_accounts = web::accounts(&[
        ("editor-a", "editor", "team-a", EDITOR_A_TOKEN),
        ("reader-a", "reader", "team-a", READER_A_TOKEN),
        ("editor-b", "editor", "team-b", EDITOR_B_TOKEN),
    ]);
    let state = AppState::initialize(config).expect("central state");
    let app = build_router_from_state(state.clone());
    (root, state, app)
}

#[tokio::test]
async fn device_registration_scope_isolation_and_revocation() {
    let (_root, state, app) = setup_central();
    fs::write(
        state.vault.canonical_path().join("team-a/shared.md"),
        "# 팀 A 노트\n",
    )
    .expect("write team-a");
    fs::write(
        state.vault.canonical_path().join("team-b/secret.md"),
        "# 팀 B 비공개\n",
    )
    .expect("write team-b");

    let editor_cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let reader_cookie = web::login(&app, web::ORIGIN, "reader-a", READER_A_TOKEN).await;
    let peer_cookie = web::login(&app, web::ORIGIN, "editor-b", EDITOR_B_TOKEN).await;

    let (mac_id, mac_token) = register_device(&app, &editor_cookie, "MacBook-A").await;
    let (_reader_id, reader_token) = register_device(&app, &reader_cookie, "Reader-Tab").await;
    let (_peer_id, peer_token) = register_device(&app, &peer_cookie, "Windows-B").await;

    let snap_team_a = get_snapshot(&app, &mac_token).await;
    assert_eq!(snap_team_a.entities.len(), 1);
    assert_eq!(snap_team_a.entities[0].path, "team-a/shared.md");
    let team_a_entity = &snap_team_a.entities[0];
    let team_a_blob = team_a_entity.content_hash.as_deref().expect("hash");

    // Team B cannot see Team A entity or fetch its blob even with exact IDs.
    let snap_team_b = get_snapshot(&app, &peer_token).await;
    assert_eq!(snap_team_b.entities.len(), 1);
    assert_eq!(snap_team_b.entities[0].path, "team-b/secret.md");

    let forbidden_blob = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/sync/v1/blobs/{team_a_blob}?entity_id={}",
                team_a_entity.entity_id
            ))
            .header(header::AUTHORIZATION, format!("Bearer {peer_token}"))
            .body(Body::empty())
            .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(forbidden_blob.status(), StatusCode::FORBIDDEN);

    // Reader device can pull snapshot/blob but cannot push operations.
    let reader_op = submit_op(
        &app,
        &reader_token,
        OperationId::generate(),
        &SyncOperationPayload::Create {
            entity_id: EntityId::generate(),
            kind: EntityKind::Markdown,
            path: "team-a/denied.md".into(),
            content_utf8: Some("# denied\n".into()),
            blob_id: None,
        },
    )
    .await;
    assert_eq!(reader_op.status(), StatusCode::FORBIDDEN);

    // Revoking device immediately invalidates its bearer token.
    let revoke = app
        .clone()
        .oneshot(
            Request::delete(format!("/api/sync/v1/devices/{mac_id}"))
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &editor_cookie)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(revoke.status(), StatusCode::NO_CONTENT);

    let after_revoke = app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::AUTHORIZATION, format!("Bearer {mac_token}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn idempotent_operations_portable_paths_and_case_collisions() {
    let (_root, _state, app) = setup_central();
    let cookie_a = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (_dev_id, token) = register_device(&app, &cookie_a, "Windows-PC").await;

    let entity_id = EntityId::generate();
    let op_id = OperationId::generate();
    let create = SyncOperationPayload::Create {
        entity_id,
        kind: EntityKind::Markdown,
        path: "team-a/Note.md".into(),
        content_utf8: Some("# 초안\n".into()),
        blob_id: None,
    };

    let first = submit_op(&app, &token, op_id, &create).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first_receipt: SyncOperationReceipt =
        serde_json::from_value(read_json(first).await).expect("receipt");
    assert!(!first_receipt.replayed);

    // Replaying exact same op_id + payload returns 200 OK and identical receipt.
    let replay = submit_op(&app, &token, op_id, &create).await;
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_receipt: SyncOperationReceipt =
        serde_json::from_value(read_json(replay).await).expect("receipt");
    assert!(replay_receipt.replayed);
    assert_eq!(replay_receipt.change_seq, first_receipt.change_seq);

    // Same op_id with different payload -> 409 idempotency_conflict.
    let tampered = SyncOperationPayload::Create {
        entity_id,
        kind: EntityKind::Markdown,
        path: "team-a/Note.md".into(),
        content_utf8: Some("# 다른 내용\n".into()),
        blob_id: None,
    };
    let conflict = submit_op(&app, &token, op_id, &tampered).await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json(conflict).await["error"]["code"],
        "idempotency_conflict"
    );

    // Case-insensitive sibling collision (`note.md` vs `Note.md`) is rejected.
    let case_collision = SyncOperationPayload::Create {
        entity_id: EntityId::generate(),
        kind: EntityKind::Markdown,
        path: "team-a/note.md".into(),
        content_utf8: Some("# 대소문자 충돌\n".into()),
        blob_id: None,
    };
    let collision_resp = submit_op(&app, &token, OperationId::generate(), &case_collision).await;
    assert_eq!(collision_resp.status(), StatusCode::CONFLICT);

    // Non-portable Windows filenames are rejected with 422.
    for bad_path in ["team-a/CON.md", "team-a/bad:name.md", "team-a/dir /a.md"] {
        let bad = SyncOperationPayload::Create {
            entity_id: EntityId::generate(),
            kind: EntityKind::Markdown,
            path: bad_path.into(),
            content_utf8: Some("x".into()),
            blob_id: None,
        };
        let resp = submit_op(&app, &token, OperationId::generate(), &bad).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
}

async fn hydrate_desktop_from_snapshot(
    app: &axum::Router,
    token: &str,
    vault: &VaultRoot,
    store: &SyncStore,
) -> (SyncVaultId, LogGenerationId, u64) {
    let snap = get_snapshot(app, token).await;
    let mut contents = std::collections::HashMap::new();
    for entity in &snap.entities {
        if let Some(blob_id) = &entity.content_hash {
            let text = fetch_blob_text(app, token, entity.entity_id, blob_id).await;
            contents.insert(entity.entity_id, text);
        }
    }
    store
        .apply_snapshot_to_local(
            vault,
            snap.sync_vault_id,
            snap.log_generation,
            snap.snapshot_cursor,
            &snap.entities,
            |e: &SyncEntityRecord| Ok(contents[&e.entity_id].clone()),
        )
        .expect("apply snapshot");
    (
        snap.sync_vault_id,
        snap.log_generation,
        snap.snapshot_cursor,
    )
}

async fn pull_changes_into_desktop(
    app: &axum::Router,
    token: &str,
    vault: &VaultRoot,
    store: &SyncStore,
) -> usize {
    let cursor = store.load_local_cursor().expect("cursor").expect("some");
    let resp = get_changes_raw(app, token, cursor.last_seq, cursor.log_generation).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let page: ChangesPage = serde_json::from_value(read_json(resp).await).expect("changes page");
    let mut contents = std::collections::HashMap::new();
    for ev in &page.events {
        if !ev.deleted
            && let Some(blob_id) = &ev.content_hash
        {
            let text = fetch_blob_text(app, token, ev.entity_id, blob_id).await;
            contents.insert(ev.seq, text);
        }
    }
    store
        .apply_remote_events_to_local(
            vault,
            page.sync_vault_id,
            page.log_generation,
            page.next_cursor,
            &page.events,
            |ev: &SyncChangeEvent| Ok(contents[&ev.seq].clone()),
        )
        .expect("apply remote events")
}

struct DesktopPeer {
    root: std::path::PathBuf,
    vault: VaultRoot,
    store: SyncStore,
    token: String,
}

async fn setup_desktop_peer(
    base: &std::path::Path,
    name: &str,
    app: &axum::Router,
    cookie: &str,
) -> DesktopPeer {
    let root = base.join(name);
    let vault_dir = root.join("vault");
    fs::create_dir_all(&vault_dir).expect("vault dir");
    let vault = VaultRoot::open(&vault_dir).expect("open vault");
    let store = SyncStore::open(&root.join("state"), &root.join("blobs")).expect("open store");
    let (_id, token) = register_device(app, cookie, name).await;
    hydrate_desktop_from_snapshot(app, &token, &vault, &store).await;
    DesktopPeer {
        root,
        vault,
        store,
        token,
    }
}

#[tokio::test]
async fn two_desktops_offline_sync_conflict_preservation_and_restart_recovery() {
    let (root, state, app) = setup_central();
    let original_note = "---\ntitle: 회의 메모\ntags: [sync]\n---\n\n# 회의 메모\n초기 내용\n";
    fs::write(
        state.vault.canonical_path().join("team-a/회의 메모.md"),
        original_note,
    )
    .expect("write initial note");

    let cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let mac = setup_desktop_peer(root.path(), "Mac-Desktop", &app, &cookie).await;
    let win = setup_desktop_peer(root.path(), "Windows-Desktop", &app, &cookie).await;

    let mac_edit = "---\ntitle: 회의 메모\ntags: [sync]\n---\n\n# 회의 메모\nMac에서 수정함\n";
    let win_edit = "---\ntitle: 회의 메모\ntags: [sync]\n---\n\n# 회의 메모\nWindows에서 수정함\n";
    for (peer, note, extra_path, extra_body) in [
        (&mac, mac_edit, "team-a/desktop-a.md", "# Mac 신규\n"),
        (&win, win_edit, "team-a/desktop-b.md", "# Windows 신규\n"),
    ] {
        fs::write(
            peer.vault.canonical_path().join("team-a/회의 메모.md"),
            note,
        )
        .expect("edit");
        fs::write(peer.vault.canonical_path().join(extra_path), extra_body).expect("new");
    }

    let mac_outbox = mac
        .store
        .scan_local_disk_into_outbox(&mac.vault, 5 * 1024 * 1024)
        .expect("scan mac");
    let win_outbox = win
        .store
        .scan_local_disk_into_outbox(&win.vault, 5 * 1024 * 1024)
        .expect("scan win");
    assert_eq!((mac_outbox.len(), win_outbox.len()), (2, 2));

    // Mac reconnects first and pushes both operations successfully.
    for entry in &mac_outbox {
        let resp = submit_op(&app, &mac.token, entry.operation_id, &entry.payload).await;
        assert_eq!(resp.status(), StatusCode::CREATED);
        let receipt: SyncOperationReceipt =
            serde_json::from_value(read_json(resp).await).expect("receipt");
        mac.store
            .record_push_receipt(&receipt)
            .expect("record receipt");
    }

    // Windows reconnects: pulling detects conflict WITHOUT overwriting local file.
    assert_eq!(
        pull_changes_into_desktop(&app, &win.token, &win.vault, &win.store).await,
        1
    );
    assert_eq!(
        fs::read_to_string(win.vault.canonical_path().join("team-a/회의 메모.md"))
            .expect("win local"),
        win_edit
    );
    assert_eq!(
        fs::read_to_string(win.vault.canonical_path().join("team-a/desktop-a.md"))
            .expect("mac pulled"),
        "# Mac 신규\n"
    );

    // Windows pushes its outbox: new file succeeds, stale edit gets 409 sync_conflict.
    for entry in &win_outbox {
        let resp = submit_op(&app, &win.token, entry.operation_id, &entry.payload).await;
        match &entry.payload {
            SyncOperationPayload::Create { .. } => {
                assert_eq!(resp.status(), StatusCode::CREATED);
                let receipt: SyncOperationReceipt =
                    serde_json::from_value(read_json(resp).await).expect("receipt");
                win.store
                    .record_push_receipt(&receipt)
                    .expect("record receipt");
            }
            SyncOperationPayload::Replace { .. } => {
                assert_eq!(resp.status(), StatusCode::CONFLICT);
                let err = read_json(resp).await;
                assert_eq!(err["error"]["code"], "sync_conflict");
                assert_eq!(err["error"]["details"]["current_revision"], 2);
            }
            _ => panic!("unexpected op"),
        }
    }

    // Mac pulls Windows' new note cleanly, and Windows conflicts persist across restart.
    assert_eq!(
        pull_changes_into_desktop(&app, &mac.token, &mac.vault, &mac.store).await,
        0
    );
    assert_eq!(
        fs::read_to_string(mac.vault.canonical_path().join("team-a/desktop-b.md"))
            .expect("win pulled"),
        "# Windows 신규\n"
    );

    let win_root = win.root.clone();
    drop(win);
    let reopened =
        SyncStore::open(&win_root.join("state"), &win_root.join("blobs")).expect("reopen");
    let conflicts = reopened.list_local_conflicts().expect("conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, "team-a/회의 메모.md");
    assert_eq!(conflicts[0].local_content.as_deref(), Some(win_edit));
    assert_eq!(conflicts[0].server_content.as_deref(), Some(mac_edit));
    assert_eq!(conflicts[0].server_revision, Some(2));
}

async fn submit_created_receipt(
    app: &axum::Router,
    token: &str,
    payload: &SyncOperationPayload,
) -> SyncOperationReceipt {
    let resp = submit_op(app, token, OperationId::generate(), payload).await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    serde_json::from_value(read_json(resp).await).expect("receipt")
}

#[tokio::test]
async fn move_trash_stale_tombstone_restore_and_server_resnapshot_required() {
    let (_root, state, app) = setup_central();
    let cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (_dev_id, token) = register_device(&app, &cookie, "Desktop-Main").await;

    let entity_id = EntityId::generate();
    let created = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Create {
            entity_id,
            kind: EntityKind::Markdown,
            path: "team-a/원본.md".into(),
            content_utf8: Some("# 이동·삭제 테스트\n".into()),
            blob_id: None,
        },
    )
    .await;
    let moved = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Move {
            entity_id,
            base_revision: created.revision,
            from_path: "team-a/원본.md".into(),
            to_path: "team-a/이동됨.md".into(),
        },
    )
    .await;
    let moved_file = state.vault.canonical_path().join("team-a/이동됨.md");
    assert_eq!(moved.revision, 2);
    assert!(moved_file.is_file());

    let trashed = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Trash {
            entity_id,
            base_revision: moved.revision,
            expected_path: "team-a/이동됨.md".into(),
        },
    )
    .await;
    assert!(trashed.deleted);
    assert!(!moved_file.exists());

    // Stale offline update against deleted entity is blocked by tombstone (never resurrects).
    let stale_replace = submit_op(
        &app,
        &token,
        OperationId::generate(),
        &SyncOperationPayload::Replace {
            entity_id,
            base_revision: moved.revision,
            base_hash: created.content_hash.clone().expect("hash"),
            content_utf8: "# stale resurrect attempt\n".into(),
        },
    )
    .await;
    assert_eq!(stale_replace.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json(stale_replace).await["error"]["details"]["deleted"],
        true
    );

    // Explicit Restore using tombstone revision brings the note back.
    submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Restore {
            entity_id,
            base_revision: trashed.revision,
            target_path: None,
        },
    )
    .await;
    assert!(moved_file.is_file());

    // Server restore (log_generation rotation) forces 409 resnapshot_required.
    let snap = get_snapshot(&app, &token).await;
    let new_gen = state
        .sync_store
        .as_ref()
        .expect("sync store")
        .rotate_log_generation()
        .expect("rotate");
    assert_ne!(snap.log_generation, new_gen);

    let stale_changes =
        get_changes_raw(&app, &token, snap.snapshot_cursor, snap.log_generation).await;
    assert_eq!(stale_changes.status(), StatusCode::CONFLICT);
    let resnap_json = read_json(stale_changes).await;
    assert_eq!(resnap_json["error"]["code"], "resnapshot_required");
    assert_eq!(
        resnap_json["error"]["details"]["current_generation"],
        new_gen.to_string()
    );
}

async fn upload_sync_blob(
    app: &axum::Router,
    token: &str,
    bytes: &[u8],
    sha_header: &str,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::post("/api/sync/v1/blobs")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header("x-content-sha256", sha_header)
                .body(Body::from(bytes.to_vec()))
                .expect("request"),
        )
        .await
        .expect("response")
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

#[tokio::test]
async fn attachment_binary_upload_replace_and_download_preserves_exact_bytes() {
    let (_root, state, app) = setup_central();
    let cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (_id, token) = register_device(&app, &cookie, "Desktop-Attach").await;

    let png_v1: &[u8] = b"\x89PNG\r\n\x1a\nVERSION1_PAYLOAD_BYTES";
    let png_v2: &[u8] = b"\x89PNG\r\n\x1a\nVERSION2_UPDATED_BYTES";
    let hash_v1 = sha256_prefixed(png_v1);
    let hash_v2 = sha256_prefixed(png_v2);

    // Mismatched X-Content-Sha256 is rejected.
    let bad_upload = upload_sync_blob(&app, &token, png_v1, &hash_v2).await;
    assert_eq!(bad_upload.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let uploaded_v1 = upload_sync_blob(&app, &token, png_v1, &hash_v1).await;
    assert_eq!(uploaded_v1.status(), StatusCode::CREATED);
    let body_v1 = read_json(uploaded_v1).await;
    assert_eq!(body_v1["blob_id"], hash_v1);

    let entity_id = EntityId::generate();
    // Disallowed attachment extension is rejected.
    let bad_ext = submit_op(
        &app,
        &token,
        OperationId::generate(),
        &SyncOperationPayload::Create {
            entity_id: EntityId::generate(),
            kind: EntityKind::Attachment,
            path: "team-a/virus.exe".into(),
            content_utf8: None,
            blob_id: Some(hash_v1.clone()),
        },
    )
    .await;
    assert_eq!(bad_ext.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Create + ReplaceAttachment materialize exact bytes and allow scoped download.
    let created = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Create {
            entity_id,
            kind: EntityKind::Attachment,
            path: "team-a/_attachments/diagram.png".into(),
            content_utf8: None,
            blob_id: Some(hash_v1.clone()),
        },
    )
    .await;
    let disk_file = state
        .vault
        .canonical_path()
        .join("team-a/_attachments/diagram.png");
    assert_eq!(fs::read(&disk_file).expect("v1 disk"), png_v1);

    let uploaded_v2 = upload_sync_blob(&app, &token, png_v2, &hash_v2).await;
    assert_eq!(uploaded_v2.status(), StatusCode::CREATED);
    let updated = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::ReplaceAttachment {
            entity_id,
            base_revision: created.revision,
            base_hash: hash_v1,
            blob_id: hash_v2.clone(),
        },
    )
    .await;
    assert_eq!(updated.revision, 2);
    assert_eq!(fs::read(&disk_file).expect("v2 disk"), png_v2);

    let download = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/sync/v1/blobs/{hash_v2}?entity_id={entity_id}"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(download.status(), StatusCode::OK);
    let downloaded = download
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(downloaded.as_ref(), png_v2);
}

#[tokio::test]
async fn move_with_links_bundle_is_atomic_and_rejects_stale_linked_note() {
    let (_root, state, app) = setup_central();
    let cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (_id, token) = register_device(&app, &cookie, "Desktop-Links").await;

    let target_id = EntityId::generate();
    let linker_id = EntityId::generate();
    let target = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Create {
            entity_id: target_id,
            kind: EntityKind::Markdown,
            path: "team-a/old.md".into(),
            content_utf8: Some("# 대상 문서\n".into()),
            blob_id: None,
        },
    )
    .await;
    let linker = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::Create {
            entity_id: linker_id,
            kind: EntityKind::Markdown,
            path: "team-a/index.md".into(),
            content_utf8: Some("참고: [대상](./old.md)\n".into()),
            blob_id: None,
        },
    )
    .await;

    // Stale linked note revision rejects the ENTIRE bundle without moving target or editing linker.
    let stale_bundle = submit_op(
        &app,
        &token,
        OperationId::generate(),
        &SyncOperationPayload::MoveWithLinks {
            entity_id: target_id,
            base_revision: target.revision,
            from_path: "team-a/old.md".into(),
            to_path: "team-a/new.md".into(),
            link_updates: vec![LinkedMarkdownUpdate {
                entity_id: linker_id,
                base_revision: 99,
                base_hash: linker.content_hash.clone().expect("hash"),
                content_utf8: "참고: [대상](./new.md)\n".into(),
            }],
        },
    )
    .await;
    assert_eq!(stale_bundle.status(), StatusCode::CONFLICT);
    assert!(state.vault.canonical_path().join("team-a/old.md").is_file());
    assert!(!state.vault.canonical_path().join("team-a/new.md").exists());
    assert_eq!(
        fs::read_to_string(state.vault.canonical_path().join("team-a/index.md")).expect("index"),
        "참고: [대상](./old.md)\n"
    );

    // Valid bundle moves target and rewrites linking note atomically in one receipt.
    let moved = submit_created_receipt(
        &app,
        &token,
        &SyncOperationPayload::MoveWithLinks {
            entity_id: target_id,
            base_revision: target.revision,
            from_path: "team-a/old.md".into(),
            to_path: "team-a/new.md".into(),
            link_updates: vec![LinkedMarkdownUpdate {
                entity_id: linker_id,
                base_revision: linker.revision,
                base_hash: linker.content_hash.expect("hash"),
                content_utf8: "참고: [대상](./new.md)\n".into(),
            }],
        },
    )
    .await;
    assert_eq!(moved.path, "team-a/new.md");
    assert!(state.vault.canonical_path().join("team-a/new.md").is_file());
    assert_eq!(
        fs::read_to_string(state.vault.canonical_path().join("team-a/index.md")).expect("updated"),
        "참고: [대상](./new.md)\n"
    );
}

#[tokio::test]
async fn ink_object_two_way_sync_conflict_and_local_conflict_resolution() {
    let (_root, _state, app) = setup_central();
    let editor_cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let peer_cookie = web::login(&app, web::ORIGIN, "editor-b", EDITOR_B_TOKEN).await;
    let (_id_a, token_a) = register_device(&app, &editor_cookie, "Galaxy-Tab").await;
    let (_id_b, token_b) = register_device(&app, &peer_cookie, "Other-Team").await;

    let object_id = ObjectId::generate();
    let created = submit_created_receipt(
        &app,
        &token_a,
        &SyncOperationPayload::UpsertInkObject {
            object_id,
            base_revision: 0,
            base_manifest_hash: None,
            path: "team-a/필기노트.ink".into(),
            ink_document_json: VALID_INK_FIXTURE.to_owned(),
        },
    )
    .await;
    assert_eq!(created.kind, EntityKind::KnowledgeObject);
    assert_eq!(created.revision, 1);

    // Team A device can fetch the synced object; Team B is blocked with 403.
    let fetch_ok = app
        .clone()
        .oneshot(
            Request::get(format!("/api/sync/v1/objects/{object_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token_a}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(fetch_ok.status(), StatusCode::OK);
    let obj_json = read_json(fetch_ok).await;
    assert_eq!(obj_json["revision"], 1);

    let fetch_denied = app
        .clone()
        .oneshot(
            Request::get(format!("/api/sync/v1/objects/{object_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {token_b}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(fetch_denied.status(), StatusCode::FORBIDDEN);

    // CAS update rev 1 -> rev 2 succeeds; stale rev 1 update fails with 409 sync_conflict.
    let updated = submit_created_receipt(
        &app,
        &token_a,
        &SyncOperationPayload::UpsertInkObject {
            object_id,
            base_revision: 1,
            base_manifest_hash: created.content_hash.clone(),
            path: "team-a/필기노트.ink".into(),
            ink_document_json: VALID_INK_FIXTURE.to_owned(),
        },
    )
    .await;
    assert_eq!(updated.revision, 2);

    let outdated = submit_op(
        &app,
        &token_a,
        OperationId::generate(),
        &SyncOperationPayload::UpsertInkObject {
            object_id,
            base_revision: 1,
            base_manifest_hash: created.content_hash,
            path: "team-a/필기노트.ink".into(),
            ink_document_json: VALID_INK_FIXTURE.to_owned(),
        },
    )
    .await;
    assert_eq!(outdated.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json(outdated).await["error"]["details"]["current_revision"],
        2
    );
}

#[tokio::test]
async fn local_sync_bridge_resolves_conflicts_keep_local_and_accept_server() {
    let (_root, state, app) = setup_central();
    let cookie = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let local_store = state.sync_store.as_ref().expect("sync store");
    let conflict_entity = EntityId::generate();
    let file_path = state.vault.canonical_path().join("team-a/conflict.md");
    fs::write(&file_path, "# 로컬 편집\n").expect("write conflict file");
    local_store
        .record_push_conflict(
            OperationId::generate(),
            conflict_entity,
            "team-a/conflict.md",
            "concurrent edit",
            Some("# 로컬 편집\n"),
            Some(3),
            Some(&sha256_prefixed("# 서버 편집\n".as_bytes())),
            Some("# 서버 편집\n"),
        )
        .expect("record conflict");

    // Resolve via local HTTP bridge (`accept_server`).
    let resolve_resp = app
        .clone()
        .oneshot(
            Request::post(format!(
                "/api/sync/v1/local/conflicts/{conflict_entity}/resolve"
            ))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, web::ORIGIN)
            .header(header::COOKIE, &cookie)
            .body(Body::from(
                json!({ "resolution": ConflictResolution::AcceptServer }).to_string(),
            ))
            .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(resolve_resp.status(), StatusCode::OK);
    assert_eq!(
        fs::read_to_string(&file_path).expect("disk"),
        "# 서버 편집\n"
    );

    // KeepLocal preserves local content and re-enqueues outbox entry targeting latest server base.
    let keep_entity = EntityId::generate();
    let keep_path = state.vault.canonical_path().join("team-a/keep.md");
    fs::write(&keep_path, "# 내가 유지할 내용\n").expect("write keep");
    let srv_hash = sha256_prefixed("# 서버 버전\n".as_bytes());
    local_store
        .record_push_conflict(
            OperationId::generate(),
            keep_entity,
            "team-a/keep.md",
            "concurrent edit",
            Some("# 내가 유지할 내용\n"),
            Some(5),
            Some(&srv_hash),
            Some("# 서버 버전\n"),
        )
        .expect("record keep conflict");
    local_store
        .resolve_local_conflict(&state.vault, keep_entity, ConflictResolution::KeepLocal)
        .expect("keep local");
    assert_eq!(
        fs::read_to_string(&keep_path).expect("kept disk"),
        "# 내가 유지할 내용\n"
    );
    let outbox = local_store.list_local_outbox().expect("outbox");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].entity_id, keep_entity);
}

#[tokio::test]
async fn hosted_mode_disables_local_sync_routes_and_scoped_accounts_cannot_escape() {
    // 1. Hosted mode (`enable_local_sync_api = false`) does not mount `/api/sync/v1/local/*`.
    let root = TempDir::new().expect("tempdir");
    fs::create_dir_all(root.path().join("team-a")).expect("team-a");
    fs::create_dir_all(root.path().join("team-b")).expect("team-b");
    fs::write(root.path().join("team-b/secret.md"), "# 비밀\n").expect("secret");

    let mut hosted_cfg = AppConfig::for_test(root.path());
    hosted_cfg.enable_local_sync_api = false;
    hosted_cfg.web_accounts = web::accounts(&[("editor-a", "editor", "team-a", EDITOR_A_TOKEN)]);
    let hosted_state = AppState::initialize(hosted_cfg).expect("hosted state");
    let hosted_app = build_router_from_state(hosted_state);
    let hosted_cookie = web::login(&hosted_app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;

    let status_resp = hosted_app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/local/status")
                .header(header::COOKIE, &hosted_cookie)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(status_resp.status(), StatusCode::NOT_FOUND);

    // 2. Even with `enable_local_sync_api = true`, scoped accounts cannot read/write outside `scope_root`.
    let (_root2, state, app) = setup_central();
    let cookie_a = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;

    let scan_resp = app
        .clone()
        .oneshot(
            Request::post("/api/sync/v1/local/scan-outbox")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(scan_resp.status(), StatusCode::FORBIDDEN);

    let rogue_id = EntityId::generate();
    let rogue_content = "# 탈취 덮어쓰기\n";
    let rogue_hash = sha256_prefixed(rogue_content.as_bytes());
    let snap_resp = app
        .clone()
        .oneshot(
            Request::post("/api/sync/v1/local/apply-snapshot")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .body(Body::from(
                    json!({
                        "sync_vault_id": SyncVaultId::generate(),
                        "log_generation": LogGenerationId::generate(),
                        "snapshot_cursor": 1,
                        "entities": [{
                            "entity_id": rogue_id,
                            "kind": "markdown",
                            "path": "team-b/pwned.md",
                            "revision": 1,
                            "content_hash": rogue_hash,
                            "size_bytes": rogue_content.len(),
                            "deleted": false,
                            "updated_at": "2026-12-23T00:00:00Z"
                        }],
                        "contents": {
                            rogue_id.to_string(): rogue_content
                        }
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(snap_resp.status(), StatusCode::FORBIDDEN);
    assert!(
        !state
            .vault
            .canonical_path()
            .join("team-b/pwned.md")
            .exists()
    );
}

#[tokio::test]
async fn prune_history_bounds_sync_logs_and_triggers_resnapshot_for_stale_cursors() {
    let (_root, state, app) = setup_central();
    let cookie_a = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (_, token_a) = register_device(&app, &cookie_a, "Prune-Test").await;

    let snap = get_snapshot(&app, &token_a).await;
    for idx in 1..=5 {
        let id = EntityId::generate();
        let _ = submit_created_receipt(
            &app,
            &token_a,
            &SyncOperationPayload::Create {
                entity_id: id,
                kind: EntityKind::Markdown,
                path: format!("team-a/note-{idx}.md"),
                content_utf8: Some(format!("# Note {idx}\n")),
                blob_id: None,
            },
        )
        .await;
    }

    let store = state.sync_store.as_ref().expect("sync store");
    let report = store.prune_history(2, 2, 10).expect("prune");
    assert!(report.deleted_changes >= 3);
    assert!(report.deleted_receipts >= 3);

    // Cursor before the oldest retained seq must force resnapshot instead of silently skipping events.
    let stale_resp =
        get_changes_raw(&app, &token_a, snap.snapshot_cursor, snap.log_generation).await;
    assert_eq!(stale_resp.status(), StatusCode::CONFLICT);
    assert_eq!(
        read_json(stale_resp).await["error"]["code"],
        "resnapshot_required"
    );
}

#[tokio::test]
async fn pwa_session_cookie_and_device_id_header_authenticate_sync_without_bearer_token() {
    let (_root, _state, app) = setup_central();
    let cookie_a = web::login(&app, web::ORIGIN, "editor-a", EDITOR_A_TOKEN).await;
    let (device_id, _device_token) = register_device(&app, &cookie_a, "PWA-Cookie-Auth").await;

    // 1. Snapshot works with HttpOnly cookie + X-KnowledgeOS-Device-Id (no Authorization header).
    let snap_resp = app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::COOKIE, &cookie_a)
                .header("x-knowledgeos-device-id", &device_id)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(snap_resp.status(), StatusCode::OK);

    // 2. Write operation requires matching Origin header under cookie auth (CSRF defense).
    let entity_id = EntityId::generate();
    let op_body = json!({
        "operation_id": OperationId::generate(),
        "operation": SyncOperationPayload::Create {
            entity_id,
            kind: EntityKind::Markdown,
            path: "team-a/pwa-cookie-note.md".into(),
            content_utf8: Some("# PWA 쿠키 동기화\n".into()),
            blob_id: None,
        },
    })
    .to_string();

    let missing_origin = app
        .clone()
        .oneshot(
            Request::post("/api/sync/v1/operations")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie_a)
                .header("x-knowledgeos-device-id", &device_id)
                .body(Body::from(op_body.clone()))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(missing_origin.status(), StatusCode::FORBIDDEN);

    let with_origin = app
        .clone()
        .oneshot(
            Request::post("/api/sync/v1/operations")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .header("x-knowledgeos-device-id", &device_id)
                .body(Body::from(op_body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(with_origin.status(), StatusCode::CREATED);

    // 3. Revoking the device immediately rejects subsequent cookie + X-KnowledgeOS-Device-Id calls.
    let revoke = app
        .clone()
        .oneshot(
            Request::delete(format!("/api/sync/v1/devices/{device_id}"))
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(revoke.status(), StatusCode::NO_CONTENT);

    let after_revoke = app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::COOKIE, &cookie_a)
                .header("x-knowledgeos-device-id", &device_id)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(after_revoke.status(), StatusCode::UNAUTHORIZED);
}
