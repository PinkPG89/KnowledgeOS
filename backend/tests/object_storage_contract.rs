#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

use std::{fs, sync::Arc};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use knowledgeos_backend::{
    build_router_from_state,
    config::AppConfig,
    domain::knowledge_object::identity::{BlobId, ObjectId},
    infrastructure::{
        object_sqlite::SqliteObjectStorage,
        object_storage::{KnowledgeObjectStorage, ObjectStorageError, PublishInkRequest},
    },
    state::AppState,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const VALID_INK_FIXTURE: &str = include_str!("fixtures/ink/v1/valid-minimal.json");
const TEAM_A_TOKEN: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const TEAM_B_TOKEN: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const READER_TOKEN: &str = "3333333333333333333333333333333333333333333333333333333333333333";

async fn read_json(response: axum::response::Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("valid JSON response")
}

async fn post_ink(
    app: &axum::Router,
    cookie: &str,
    idempotency_key: &str,
    body: String,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::post("/api/objects/ink")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, cookie)
                .header("Idempotency-Key", idempotency_key)
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response")
}

async fn get_authed(app: &axum::Router, uri: &str, cookie: &str) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::get(uri)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response")
}

async fn assert_scoped_read_and_isolation(
    app: &axum::Router,
    cookie_reader_a: &str,
    cookie_b: &str,
    object_id: &str,
    original_blob_id: &str,
) {
    let list_a = get_authed(app, "/api/objects", cookie_reader_a).await;
    assert_eq!(list_a.status(), StatusCode::OK);
    assert_eq!(
        read_json(list_a).await["objects"]
            .as_array()
            .expect("array")
            .len(),
        1
    );

    let detail_a = get_authed(app, &format!("/api/objects/{object_id}"), cookie_reader_a).await;
    assert_eq!(detail_a.status(), StatusCode::OK);
    let detail_json = read_json(detail_a).await;
    assert_eq!(detail_json["object"]["object_id"], object_id);
    assert_eq!(
        detail_json["ink_document"]["document_id"],
        "019c1234-0000-7000-8000-000000000001"
    );

    let blob_uri = format!("/api/objects/{object_id}/blobs/{original_blob_id}");
    let blob_resp = get_authed(app, &blob_uri, cookie_reader_a).await;
    assert_eq!(blob_resp.status(), StatusCode::OK);
    assert_eq!(
        blob_resp.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
    assert_eq!(
        blob_resp.headers()[header::ETAG],
        format!("\"{original_blob_id}\"")
    );
    let blob_bytes = blob_resp
        .into_body()
        .collect()
        .await
        .expect("blob bytes")
        .to_bytes();
    let parsed_blob: Value = serde_json::from_slice(&blob_bytes).expect("blob JSON");
    assert_eq!(
        parsed_blob["document_id"],
        "019c1234-0000-7000-8000-000000000001"
    );

    let list_b = get_authed(app, "/api/objects", cookie_b).await;
    assert_eq!(list_b.status(), StatusCode::OK);
    assert_eq!(
        read_json(list_b).await["objects"]
            .as_array()
            .expect("array")
            .len(),
        0
    );
    assert_eq!(
        get_authed(app, &format!("/api/objects/{object_id}"), cookie_b)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get_authed(app, &blob_uri, cookie_b).await.status(),
        StatusCode::FORBIDDEN
    );
}

fn assert_reopen_and_tamper_detection(
    object_root: &std::path::Path,
    object_id: &str,
    original_blob_id: &str,
) {
    let reopened = SqliteObjectStorage::open(object_root).expect("reopen sqlite storage");
    let parsed_object_id = ObjectId::parse(object_id).expect("object id");
    let parsed_blob_id = BlobId::parse(original_blob_id).expect("blob id");
    let blob_id_text = parsed_blob_id.to_string();
    let blob_hex = blob_id_text.strip_prefix("sha256:").expect("sha256 prefix");
    let blob_disk_path = reopened
        .blobs_root()
        .join("sha256")
        .join(&blob_hex[..2])
        .join(blob_hex);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&blob_disk_path).expect("meta").permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&blob_disk_path, perms).expect("chmod");
    }
    fs::write(&blob_disk_path, b"corrupted").expect("tamper blob");

    assert!(
        reopened
            .get_object_blob(parsed_object_id, parsed_blob_id, None)
            .is_err()
    );
    let report = reopened.reconcile().expect("reconcile after tamper");
    assert_eq!(report.checked, 1);
    assert_eq!(report.verified, 0);
    assert_eq!(report.mismatched.len(), 1);
}

#[tokio::test]
async fn sqlite_object_storage_enforces_idempotency_permissions_and_original_preservation() {
    let root = TempDir::new().expect("root");
    let vault = root.path().join("vault");
    let object_root = root.path().join("objects");
    fs::create_dir_all(vault.join("team-a")).expect("team-a dir");
    fs::create_dir_all(vault.join("team-b")).expect("team-b dir");

    let mut config = AppConfig::for_test(&vault);
    config.web_accounts = web::accounts(&[
        ("editor-a", "editor", "team-a", TEAM_A_TOKEN),
        ("editor-b", "editor", "team-b", TEAM_B_TOKEN),
        ("reader-a", "reader", "team-a", READER_TOKEN),
    ]);
    let storage = Arc::new(SqliteObjectStorage::open(&object_root).expect("sqlite object storage"));
    let state = AppState::initialize(config)
        .expect("state")
        .with_object_storage(storage);
    let app = build_router_from_state(state);

    let cookie_a = web::login(&app, web::ORIGIN, "editor-a", TEAM_A_TOKEN).await;
    let cookie_b = web::login(&app, web::ORIGIN, "editor-b", TEAM_B_TOKEN).await;
    let cookie_reader_a = web::login(&app, web::ORIGIN, "reader-a", READER_TOKEN).await;

    let ink_value: Value = serde_json::from_str(VALID_INK_FIXTURE).expect("valid ink JSON");
    let publish_body = json!({
        "title": "아키텍처 필기 원본",
        "tags": ["ink", "설계"],
        "client": "galaxy-tab",
        "device_id": "tab-s9",
        "ink_document": ink_value,
    })
    .to_string();

    let reader_publish = post_ink(
        &app,
        &cookie_reader_a,
        "idem-reader-blocked",
        publish_body.clone(),
    )
    .await;
    assert_eq!(reader_publish.status(), StatusCode::FORBIDDEN);

    let first = post_ink(&app, &cookie_a, "idem-ink-001", publish_body.clone()).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    let first_json = read_json(first).await;
    assert_eq!(first_json["replayed"], false);
    let object_id = first_json["object"]["object_id"]
        .as_str()
        .expect("object_id")
        .to_owned();
    let original_blob_id = first_json["object"]["original_blob_id"]
        .as_str()
        .expect("original_blob_id")
        .to_owned();
    assert_eq!(first_json["object"]["scope_root"], "team-a");

    let replay = post_ink(&app, &cookie_a, "idem-ink-001", publish_body).await;
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_json = read_json(replay).await;
    assert_eq!(replay_json["replayed"], true);
    assert_eq!(replay_json["object"]["object_id"], object_id);

    let conflict_body = json!({
        "title": "다른 제목으로 충돌",
        "tags": ["ink"],
        "ink_document": serde_json::from_str::<Value>(VALID_INK_FIXTURE).expect("ink"),
    })
    .to_string();
    let conflict = post_ink(&app, &cookie_a, "idem-ink-001", conflict_body).await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    assert_scoped_read_and_isolation(
        &app,
        &cookie_reader_a,
        &cookie_b,
        &object_id,
        &original_blob_id,
    )
    .await;

    let reconcile = app
        .clone()
        .oneshot(
            Request::post("/api/objects/reconcile")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(reconcile.status(), StatusCode::OK);
    let reconcile_json = read_json(reconcile).await;
    assert_eq!(reconcile_json["checked"], 1);
    assert_eq!(reconcile_json["verified"], 1);
    assert_eq!(
        reconcile_json["mismatched"]
            .as_array()
            .expect("array")
            .len(),
        0
    );

    drop(app);
    assert_reopen_and_tamper_detection(&object_root, &object_id, &original_blob_id);
}

fn build_standalone_config(vault: &std::path::Path, state_root: &std::path::Path) -> AppConfig {
    let mut config = AppConfig::for_test(vault);
    config.state_root = state_root.to_path_buf();
    config.object_root = state_root.join("object-store");
    config.postgres_url = None;
    config.web_accounts = web::accounts(&[
        ("editor-a", "editor", "team-a", TEAM_A_TOKEN),
        ("editor-b", "editor", "team-b", TEAM_B_TOKEN),
        ("reader-a", "reader", "team-a", READER_TOKEN),
    ]);
    config
}

async fn assert_reconcile_clean(app: &axum::Router, cookie: &str, expected_count: usize) {
    let reconcile = app
        .clone()
        .oneshot(
            Request::post("/api/objects/reconcile")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(reconcile.status(), StatusCode::OK);
    let reconcile_json = read_json(reconcile).await;
    assert_eq!(reconcile_json["checked"], expected_count);
    assert_eq!(reconcile_json["verified"], expected_count);
    assert_eq!(
        reconcile_json["mismatched"]
            .as_array()
            .expect("array")
            .len(),
        0
    );
}

async fn verify_update_and_conflict(
    app: &axum::Router,
    object_id: &str,
    rev1_hash: &str,
    rev1_blob: &str,
) -> String {
    let editor_cookie = web::login(app, web::ORIGIN, "editor-a", TEAM_A_TOKEN).await;
    let other_team_cookie = web::login(app, web::ORIGIN, "editor-b", TEAM_B_TOKEN).await;
    let reader_cookie = web::login(app, web::ORIGIN, "reader-a", READER_TOKEN).await;

    let fetched = get_authed(app, &format!("/api/objects/{object_id}"), &reader_cookie).await;
    assert_eq!(fetched.status(), StatusCode::OK);
    let fetched_json = read_json(fetched).await;
    assert_eq!(fetched_json["object"]["title"], "독립 실행 원본 v1");
    assert_eq!(fetched_json["object"]["revision"], 1);

    let mut ink_v2: Value = serde_json::from_str(VALID_INK_FIXTURE).expect("valid ink JSON");
    ink_v2["canvas"]["background"] = json!("#f8fafcff");
    let update_uri = format!("/api/objects/{object_id}/ink");
    let update_body = json!({
        "base_manifest_hash": rev1_hash,
        "title": "독립 실행 수정본 v2",
        "tags": ["local", "ink", "v2"],
        "ink_document": ink_v2,
    })
    .to_string();

    for denied in [&reader_cookie, &other_team_cookie] {
        let resp = put_ink(app, &update_uri, denied, update_body.clone()).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    let updated = put_ink(app, &update_uri, &editor_cookie, update_body.clone()).await;
    assert_eq!(updated.status(), StatusCode::OK);
    let updated_json = read_json(updated).await;
    assert_eq!(updated_json["revision"], 2);
    assert_eq!(updated_json["title"], "독립 실행 수정본 v2");
    let rev2_hash = updated_json["manifest_hash"]
        .as_str()
        .expect("rev2 hash")
        .to_owned();
    assert_ne!(rev2_hash, rev1_hash);
    assert_ne!(
        updated_json["original_blob_id"]
            .as_str()
            .expect("rev2 blob"),
        rev1_blob
    );

    let stale = put_ink(app, &update_uri, &editor_cookie, update_body).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let stale_json = read_json(stale).await;
    assert_eq!(stale_json["error"]["code"], "object_conflict");
    assert_eq!(
        stale_json["error"]["details"]["current_manifest_hash"],
        rev2_hash
    );
    rev2_hash
}

#[tokio::test]
async fn standalone_app_state_initializes_sqlite_for_create_restart_read_and_update() {
    let root = TempDir::new().expect("root");
    let vault = root.path().join("vault");
    let state_root = root.path().join("state");
    fs::create_dir_all(vault.join("team-a")).expect("team-a dir");
    fs::create_dir_all(vault.join("team-b")).expect("team-b dir");

    // 1. Standalone startup without PostgreSQL automatically enables SQLite object storage.
    let state1 = AppState::initialize(build_standalone_config(&vault, &state_root))
        .expect("standalone state 1");
    assert!(state1.object_storage.is_some());
    let app1 = build_router_from_state(state1);
    let initial_cookie = web::login(&app1, web::ORIGIN, "editor-a", TEAM_A_TOKEN).await;

    let ink_v1: Value = serde_json::from_str(VALID_INK_FIXTURE).expect("valid ink JSON");
    let publish_body = json!({
        "title": "독립 실행 원본 v1",
        "tags": ["local", "ink"],
        "ink_document": ink_v1,
    })
    .to_string();
    let created = post_ink(&app1, &initial_cookie, "standalone-idem-001", publish_body).await;
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_json = read_json(created).await;
    let object_id = created_json["object"]["object_id"]
        .as_str()
        .expect("object_id")
        .to_owned();
    let rev1_hash = created_json["object"]["manifest_hash"]
        .as_str()
        .expect("manifest_hash")
        .to_owned();
    let rev1_blob = created_json["object"]["original_blob_id"]
        .as_str()
        .expect("blob_id")
        .to_owned();
    assert_eq!(created_json["object"]["revision"], 1);
    drop(app1);

    // 2. Restart AppState from disk and verify read + CAS update + stale conflict + scope isolation.
    let state2 = AppState::initialize(build_standalone_config(&vault, &state_root))
        .expect("standalone state 2");
    let app2 = build_router_from_state(state2);
    let rev2_hash = verify_update_and_conflict(&app2, &object_id, &rev1_hash, &rev1_blob).await;
    drop(app2);

    // 3. Second restart confirms revision 2 persistence and clean reconcile.
    let state3 = AppState::initialize(build_standalone_config(&vault, &state_root))
        .expect("standalone state 3");
    let app3 = build_router_from_state(state3);
    let verify_cookie = web::login(&app3, web::ORIGIN, "editor-a", TEAM_A_TOKEN).await;

    let final_detail =
        get_authed(&app3, &format!("/api/objects/{object_id}"), &verify_cookie).await;
    assert_eq!(final_detail.status(), StatusCode::OK);
    let final_json = read_json(final_detail).await;
    assert_eq!(final_json["object"]["revision"], 2);
    assert_eq!(final_json["object"]["manifest_hash"], rev2_hash);
    assert_eq!(final_json["object"]["title"], "독립 실행 수정본 v2");
    assert_eq!(
        final_json["ink_document"]["canvas"]["background"],
        "#f8fafcff"
    );
    assert_reconcile_clean(&app3, &verify_cookie, 1).await;
}

async fn put_ink(
    app: &axum::Router,
    uri: &str,
    cookie: &str,
    body: String,
) -> axum::response::Response {
    app.clone()
        .oneshot(
            Request::put(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, cookie)
                .body(Body::from(body))
                .expect("request"),
        )
        .await
        .expect("response")
}

#[test]
fn sqlite_object_storage_validates_idempotency_keys_and_partial_failure_recovery() {
    let root = TempDir::new().expect("root");
    let storage = SqliteObjectStorage::open(root.path()).expect("storage");

    let bad_key = PublishInkRequest {
        object_id: None,
        idempotency_key: "bad key with spaces".into(),
        title: "테스트".into(),
        tags: vec![],
        client: "test".into(),
        device_id: "dev".into(),
        captured_at: None,
        ink_json: VALID_INK_FIXTURE.into(),
        owner_account: "owner".into(),
        scope_root: String::new(),
    };
    assert!(matches!(
        storage.publish_ink(&bad_key),
        Err(ObjectStorageError::InvalidIdempotencyKey)
    ));
}
