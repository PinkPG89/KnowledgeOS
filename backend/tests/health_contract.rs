#[allow(dead_code)]
#[path = "support/hosted_auth_memory.rs"]
mod hosted_auth_memory;

use std::sync::Arc;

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
    build_router, build_router_from_state, config::AppConfig, state::AppState,
};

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

    // 4. Required dependency broken (Vault directory removed) -> 503 Service Unavailable, status="not_ready"
    std::fs::remove_dir_all(vault.path()).expect("remove vault dir");
    let (fail_status, fail_payload) = get_json(&healthy_app, "/api/ready").await;
    assert_eq!(fail_status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(fail_payload["status"], "not_ready");
    assert_eq!(fail_payload["checks"]["vault"], "failed");
}
