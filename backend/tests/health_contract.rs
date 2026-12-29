#[allow(dead_code)]
#[path = "support/hosted_auth_memory.rs"]
mod hosted_auth_memory;
#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

#[cfg(unix)]
use axum::http::header;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use hosted_auth_memory::InMemoryHostedAuthStore;
use knowledgeos_backend::{
    build_router, build_router_from_state, config::AppConfig, infrastructure::vault::VaultRoot,
    state::AppState,
};

#[cfg(unix)]
const EDITOR_TOKEN: &str = "1111111111111111111111111111111111111111111111111111111111111111";
#[cfg(unix)]
const READER_TOKEN: &str = "2222222222222222222222222222222222222222222222222222222222222222";

async fn get_json(app: &axum::Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("test request must be valid"),
        )
        .await
        .expect("endpoint must respond");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("response body must be readable")
        .to_bytes();
    let payload: Value = serde_json::from_slice(&body).expect("response must contain valid JSON");
    (status, payload)
}

#[tokio::test]
async fn health_endpoint_is_public_liveness_without_internal_paths() {
    let vault = TempDir::new().expect("temporary Vault should be created");
    let app =
        build_router(AppConfig::for_test(vault.path())).expect("test Vault should initialize");

    let (status, payload) = get_json(&app, "/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        payload,
        json!({
            "status": "ok",
            "version": env!("CARGO_PKG_VERSION"),
        })
    );
    assert!(
        payload.get("knowledge_root").is_none(),
        "public /api/health must not leak internal filesystem paths"
    );
}

#[tokio::test]
async fn ready_endpoint_separates_required_dependencies_and_optional_degradation() {
    let vault = TempDir::new().expect("temporary Vault should be created");
    let state = AppState::initialize(AppConfig::for_test(vault.path())).expect("state init");

    // 1. All dependencies healthy -> 200 OK, status="ok"
    let healthy_app = build_router_from_state(state.clone());
    let (status, payload) = get_json(&healthy_app, "/api/ready").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(payload["checks"]["vault"], "ok");
    assert_eq!(payload["checks"]["hosted_auth"], "disabled");
    assert_eq!(payload["checks"]["search_index"], "ok");
    assert_eq!(payload["checks"]["sync_store"], "ok");
    assert_eq!(payload["checks"]["object_storage"], "ok");
    assert!(
        !payload
            .to_string()
            .contains(&vault.path().display().to_string())
    );

    // 2. Optional dependency missing (search_index=None) -> 200 OK, status="degraded"
    let mut degraded_state = state.clone();
    degraded_state.search_index = None;
    let degraded_app = build_router_from_state(degraded_state);
    let (deg_status, deg_payload) = get_json(&degraded_app, "/api/ready").await;
    assert_eq!(deg_status, StatusCode::OK);
    assert_eq!(deg_payload["status"], "degraded");
    assert_eq!(deg_payload["checks"]["vault"], "ok");
    assert_eq!(deg_payload["checks"]["search_index"], "degraded");

    // 3. Hosted auth active: healthy -> 200 ok, unhealthy -> 503 not_ready
    let auth_store = Arc::new(InMemoryHostedAuthStore::new());
    let hosted_app = build_router_from_state(state.clone().with_hosted_auth(auth_store.clone()));
    let (hosted_ok_status, hosted_ok_payload) = get_json(&hosted_app, "/api/ready").await;
    assert_eq!(hosted_ok_status, StatusCode::OK);
    assert_eq!(hosted_ok_payload["status"], "ok");
    assert_eq!(hosted_ok_payload["checks"]["hosted_auth"], "ok");

    auth_store.set_healthy(false);
    let (hosted_fail_status, hosted_fail_payload) = get_json(&hosted_app, "/api/ready").await;
    assert_eq!(hosted_fail_status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(hosted_fail_payload["status"], "not_ready");
    assert_eq!(hosted_fail_payload["checks"]["hosted_auth"], "failed");

    // 4. Required dependency broken (Vault directory missing) -> 503 Service Unavailable, status="not_ready"
    let missing_vault_dir = TempDir::new().expect("temporary missing Vault dir");
    let missing_vault = VaultRoot::open(missing_vault_dir.path()).expect("open temporary Vault");
    missing_vault_dir
        .close()
        .expect("remove unopened temporary Vault dir");
    let mut broken_state = state.clone();
    broken_state.vault = missing_vault;
    let broken_app = build_router_from_state(broken_state);
    let (fail_status, fail_payload) = get_json(&broken_app, "/api/ready").await;
    assert_eq!(fail_status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(fail_payload["status"], "not_ready");
    assert_eq!(fail_payload["checks"]["vault"], "failed");
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ready_endpoint_detects_non_writable_vault_and_recovers_without_polluting_vault() {
    use std::os::unix::fs::PermissionsExt;

    let outer = TempDir::new().expect("outer temp dir");
    let vault_dir = outer.path().join("vault");
    let state_dir = outer.path().join("state");
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    std::fs::create_dir_all(&state_dir).expect("state dir");

    // Non-root permission enforcement probe (root bypasses POSIX mode 0555)
    let probe_dir = outer.path().join("perm_probe");
    std::fs::create_dir_all(&probe_dir).expect("probe dir");
    std::fs::set_permissions(&probe_dir, std::fs::Permissions::from_mode(0o555))
        .expect("chmod probe");
    let write_blocked = std::fs::write(probe_dir.join("probe.tmp"), b"x").is_err();
    std::fs::set_permissions(&probe_dir, std::fs::Permissions::from_mode(0o755))
        .expect("restore probe");
    if !write_blocked {
        return;
    }

    let mut config = AppConfig::for_test(&vault_dir);
    config.state_root.clone_from(&state_dir);
    config.object_root = state_dir.join("object-store");
    config.web_accounts = web::accounts(&[("editor", "editor", "", EDITOR_TOKEN)]);
    let state = AppState::initialize(config).expect("state init");
    let app = build_router_from_state(state.clone());
    let cookie = web::login(&app, web::ORIGIN, "editor", EDITOR_TOKEN).await;

    let post_note = |path: &'static str, content: &'static str| {
        let app = app.clone();
        let cookie = cookie.clone();
        async move {
            app.oneshot(
                Request::post("/api/files")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, web::ORIGIN)
                    .header(header::COOKIE, cookie)
                    .body(Body::from(
                        json!({ "path": path, "content": content }).to_string(),
                    ))
                    .expect("create request"),
            )
            .await
            .expect("create response")
            .status()
        }
    };

    // 1. Healthy writable Vault -> note creation 201 and /api/ready 200 ok
    assert_eq!(
        post_note("before.md", "# Before\n").await,
        StatusCode::CREATED
    );
    let (ok_status, ok_payload) = get_json(&app, "/api/ready").await;
    assert_eq!(ok_status, StatusCode::OK);
    assert_eq!(ok_payload["status"], "ok");
    assert_eq!(ok_payload["checks"]["vault"], "ok");

    // 2. Make Vault 0555 (readable, non-writable) -> creation 500, /api/health 200 ok, /api/ready 503 not_ready
    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o555))
        .expect("chmod 0555");
    let create_ro_status = post_note("blocked.md", "# Blocked\n").await;
    let (health_status, health_payload) = get_json(&app, "/api/health").await;
    let (ro_status, ro_payload) = get_json(&app, "/api/ready").await;
    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 0755");

    assert_eq!(create_ro_status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(health_status, StatusCode::OK);
    assert_eq!(health_payload["status"], "ok");
    assert_eq!(
        ro_status,
        StatusCode::SERVICE_UNAVAILABLE,
        "read-only Vault in write-required mode must report 503 not_ready"
    );
    assert_eq!(ro_payload["status"], "not_ready");
    assert_eq!(ro_payload["checks"]["vault"], "failed");

    // 3. Restored permissions -> /api/ready recovers to 200 ok and creation succeeds again
    let (rec_status, rec_payload) = get_json(&app, "/api/ready").await;
    assert_eq!(rec_status, StatusCode::OK);
    assert_eq!(rec_payload["status"], "ok");
    assert_eq!(rec_payload["checks"]["vault"], "ok");
    assert_eq!(
        post_note("after.md", "# After\n").await,
        StatusCode::CREATED
    );

    // 4. Verify zero pollution: only the two user notes exist in Vault, search index, and sync store
    let mut vault_entries: Vec<String> = std::fs::read_dir(&vault_dir)
        .expect("read_dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    vault_entries.sort();
    assert_eq!(
        vault_entries,
        vec!["after.md".to_owned(), "before.md".to_owned()],
        "readiness write probe must not leave any probe files in Vault"
    );
    let search_status = state
        .search_index
        .as_ref()
        .expect("search index")
        .status()
        .expect("index status");
    assert_eq!(search_status.document_count, 2);
    let sync_changes = state
        .sync_store
        .as_ref()
        .expect("sync store")
        .reconcile_vault_to_log(
            &state.vault,
            state.config.max_markdown_bytes,
            state.config.max_attachment_bytes,
        )
        .expect("reconcile");
    assert_eq!(sync_changes, 2);
    let second_reconcile = state
        .sync_store
        .as_ref()
        .expect("sync store")
        .reconcile_vault_to_log(
            &state.vault,
            state.config.max_markdown_bytes,
            state.config.max_attachment_bytes,
        )
        .expect("reconcile again");
    assert_eq!(second_reconcile, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn ready_endpoint_allows_read_only_vault_for_reader_only_configuration() {
    use std::os::unix::fs::PermissionsExt;

    let outer = TempDir::new().expect("outer temp dir");
    let vault_dir = outer.path().join("vault");
    let state_dir = outer.path().join("state");
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    std::fs::create_dir_all(&state_dir).expect("state dir");

    let mut config = AppConfig::for_test(&vault_dir);
    config.state_root.clone_from(&state_dir);
    config.object_root = state_dir.join("object-store");
    config.web_accounts = web::accounts(&[("reader", "reader", "", READER_TOKEN)]);
    let state = AppState::initialize(config).expect("state init");
    assert!(!state.vault_write_required());
    let app = build_router_from_state(state);

    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o555))
        .expect("chmod 0555");
    let (status, payload) = get_json(&app, "/api/ready").await;
    std::fs::set_permissions(&vault_dir, std::fs::Permissions::from_mode(0o755))
        .expect("chmod 0755");

    assert_eq!(status, StatusCode::OK);
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["checks"]["vault"], "ok");
}

#[tokio::test]
async fn ready_endpoint_detects_enospc_and_io_errors_while_liveness_stays_ok() {
    let outer = TempDir::new().expect("outer temp dir");
    let vault_dir = outer.path().join("vault");
    let state_dir = outer.path().join("state");
    std::fs::create_dir_all(&vault_dir).expect("vault dir");
    std::fs::create_dir_all(&state_dir).expect("state dir");

    // 0 = ok, 1 = ENOSPC, 2 = EIO
    let mode = Arc::new(AtomicU8::new(0));
    let mode_for_probe = mode.clone();

    let mut config = AppConfig::for_test(&vault_dir);
    config.state_root.clone_from(&state_dir);
    config.object_root = state_dir.join("object-store");
    let state = AppState::initialize(config)
        .expect("state init")
        .with_vault_write_probe(move |_| match mode_for_probe.load(Ordering::SeqCst) {
            0 => Ok(()),
            1 => Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC on vault",
            )),
            _ => Err(io::Error::other("simulated EIO on vault")),
        });
    let app = build_router_from_state(state);

    // 1. Healthy -> 200 ok
    let (s0, p0) = get_json(&app, "/api/ready").await;
    assert_eq!(s0, StatusCode::OK);
    assert_eq!(p0["status"], "ok");
    assert_eq!(p0["checks"]["vault"], "ok");

    // 2. ENOSPC -> /api/health 200 ok, /api/ready 503 not_ready
    mode.store(1, Ordering::SeqCst);
    let (h1, hp1) = get_json(&app, "/api/health").await;
    let (s1, p1) = get_json(&app, "/api/ready").await;
    assert_eq!(h1, StatusCode::OK);
    assert_eq!(hp1["status"], "ok");
    assert_eq!(s1, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(p1["status"], "not_ready");
    assert_eq!(p1["checks"]["vault"], "failed");

    // 3. EIO -> /api/health 200 ok, /api/ready 503 not_ready
    mode.store(2, Ordering::SeqCst);
    let (h2, hp2) = get_json(&app, "/api/health").await;
    let (s2, p2) = get_json(&app, "/api/ready").await;
    assert_eq!(h2, StatusCode::OK);
    assert_eq!(hp2["status"], "ok");
    assert_eq!(s2, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(p2["status"], "not_ready");
    assert_eq!(p2["checks"]["vault"], "failed");

    // 4. Recovery -> /api/ready 200 ok
    mode.store(0, Ordering::SeqCst);
    let (s3, p3) = get_json(&app, "/api/ready").await;
    assert_eq!(s3, StatusCode::OK);
    assert_eq!(p3["status"], "ok");
    assert_eq!(p3["checks"]["vault"], "ok");
}
