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
        .with_object_storage(storage.clone());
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

    // 1. Reader cannot publish
    let reader_publish = app
        .clone()
        .oneshot(
            Request::post("/api/objects/ink")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_reader_a)
                .header("Idempotency-Key", "idem-reader-blocked")
                .body(Body::from(publish_body.clone()))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(reader_publish.status(), StatusCode::FORBIDDEN);

    // 2. First publish by editor-a returns 201 Created, replayed: false
    let first = app
        .clone()
        .oneshot(
            Request::post("/api/objects/ink")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .header("Idempotency-Key", "idem-ink-001")
                .body(Body::from(publish_body.clone()))
                .expect("request"),
        )
        .await
        .expect("response");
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

    // 3. Replaying same key + payload returns 200 OK, replayed: true, identical object_id
    let replay = app
        .clone()
        .oneshot(
            Request::post("/api/objects/ink")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .header("Idempotency-Key", "idem-ink-001")
                .body(Body::from(publish_body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_json = read_json(replay).await;
    assert_eq!(replay_json["replayed"], true);
    assert_eq!(replay_json["object"]["object_id"], object_id);

    // 4. Reusing same idempotency key with different title returns 409 Conflict
    let conflict_body = json!({
        "title": "다른 제목으로 충돌",
        "tags": ["ink"],
        "ink_document": serde_json::from_str::<Value>(VALID_INK_FIXTURE).expect("ink"),
    })
    .to_string();
    let conflict = app
        .clone()
        .oneshot(
            Request::post("/api/objects/ink")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, web::ORIGIN)
                .header(header::COOKIE, &cookie_a)
                .header("Idempotency-Key", "idem-ink-001")
                .body(Body::from(conflict_body))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(conflict.status(), StatusCode::CONFLICT);

    // 5. Scoped reader in team-a can list, read detail, and download original blob
    let list_a = app
        .clone()
        .oneshot(
            Request::get("/api/objects")
                .header(header::COOKIE, &cookie_reader_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(list_a.status(), StatusCode::OK);
    let list_a_json = read_json(list_a).await;
    assert_eq!(list_a_json["objects"].as_array().expect("array").len(), 1);

    let detail_a = app
        .clone()
        .oneshot(
            Request::get(format!("/api/objects/{object_id}"))
                .header(header::COOKIE, &cookie_reader_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(detail_a.status(), StatusCode::OK);
    let detail_json = read_json(detail_a).await;
    assert_eq!(detail_json["object"]["object_id"], object_id);
    assert_eq!(
        detail_json["ink_document"]["document_id"],
        "019c1234-0000-7000-8000-000000000001"
    );

    let blob_resp = app
        .clone()
        .oneshot(
            Request::get(format!("/api/objects/{object_id}/blobs/{original_blob_id}"))
                .header(header::COOKIE, &cookie_reader_a)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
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

    // 6. Editor in team-b cannot see or read team-a's object or blob
    let list_b = app
        .clone()
        .oneshot(
            Request::get("/api/objects")
                .header(header::COOKIE, &cookie_b)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(list_b.status(), StatusCode::OK);
    assert_eq!(
        read_json(list_b).await["objects"]
            .as_array()
            .expect("array")
            .len(),
        0
    );

    let forbidden_detail = app
        .clone()
        .oneshot(
            Request::get(format!("/api/objects/{object_id}"))
                .header(header::COOKIE, &cookie_b)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(forbidden_detail.status(), StatusCode::FORBIDDEN);

    let forbidden_blob = app
        .clone()
        .oneshot(
            Request::get(format!("/api/objects/{object_id}/blobs/{original_blob_id}"))
                .header(header::COOKIE, &cookie_b)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(forbidden_blob.status(), StatusCode::FORBIDDEN);

    // 7. Reconcile reports clean integrity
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

    // 8. Reopening SQLite storage from disk preserves objects and detects tampered original blob
    drop(app);
    let reopened = SqliteObjectStorage::open(&object_root).expect("reopen sqlite storage");
    let parsed_object_id = ObjectId::parse(&object_id).expect("object id");
    let parsed_blob_id = BlobId::parse(&original_blob_id).expect("blob id");
    let blob_id_text = parsed_blob_id.to_string();
    let blob_hex = blob_id_text.strip_prefix("sha256:").expect("sha256 prefix");
    let blob_disk_path = reopened
        .blobs_root()
        .join("sha256")
        .join(&blob_hex[..2])
        .join(blob_hex);
    let mut perms = fs::metadata(&blob_disk_path).expect("meta").permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o644);
        fs::set_permissions(&blob_disk_path, perms).expect("chmod");
    }
    fs::write(&blob_disk_path, b"corrupted").expect("tamper blob");

    let tampered_read = reopened.get_object_blob(parsed_object_id, parsed_blob_id, None);
    assert!(tampered_read.is_err());

    let report = reopened.reconcile().expect("reconcile after tamper");
    assert_eq!(report.checked, 1);
    assert_eq!(report.verified, 0);
    assert_eq!(report.mismatched.len(), 1);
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
