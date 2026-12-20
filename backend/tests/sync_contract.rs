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
    domain::sync::{
        EntityId, EntityKind, LogGenerationId, OperationId, SyncChangeEvent, SyncEntityRecord,
        SyncOperationPayload, SyncOperationReceipt, SyncVaultId,
    },
    infrastructure::{
        sync_store::{ChangesPage, SnapshotPage, SyncStore},
        vault::VaultRoot,
    },
    state::AppState,
};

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
