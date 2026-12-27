use std::fs;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;

use crate::state::AppState;

/// 공개 `/api/health` liveness 응답입니다. 내부 파일시스템 경로나 설정값은 포함하지 않습니다.
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    status: &'static str,
    version: &'static str,
}

/// `/api/ready` 의존성별 상태 요약입니다.
#[derive(Debug, Serialize)]
pub struct ReadinessChecks {
    vault: &'static str,
    hosted_auth: &'static str,
    search_index: &'static str,
    sync_store: &'static str,
    object_storage: &'static str,
}

/// `/api/ready` readiness 응답입니다.
///
/// 필수 의존성(`vault`, 활성화된 `hosted_auth`) 실패 시 HTTP `503`과 `status: "not_ready"`를 반환하고,
/// 선택 의존성(`search_index`, `sync_store`, `object_storage`) 저하 시에는 HTTP `200`과
/// `status: "degraded"`를 반환합니다.
#[derive(Debug, Serialize)]
pub struct ReadinessResponse {
    status: &'static str,
    version: &'static str,
    checks: ReadinessChecks,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
}

async fn health() -> Response {
    let body = Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    });
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        body,
    )
        .into_response()
}

async fn ready(State(state): State<AppState>) -> Response {
    let checks = tokio::task::spawn_blocking(move || evaluate_readiness(&state))
        .await
        .unwrap_or(ReadinessChecks {
            vault: "failed",
            hosted_auth: "failed",
            search_index: "degraded",
            sync_store: "degraded",
            object_storage: "degraded",
        });

    let required_failed = checks.vault == "failed" || checks.hosted_auth == "failed";
    let optional_degraded =
        checks.search_index != "ok" || checks.sync_store != "ok" || checks.object_storage != "ok";

    let (http_status, status_label) = if required_failed {
        (StatusCode::SERVICE_UNAVAILABLE, "not_ready")
    } else if optional_degraded {
        (StatusCode::OK, "degraded")
    } else {
        (StatusCode::OK, "ok")
    };

    let body = Json(ReadinessResponse {
        status: status_label,
        version: env!("CARGO_PKG_VERSION"),
        checks,
    });
    (
        http_status,
        [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
        body,
    )
        .into_response()
}

fn evaluate_readiness(state: &AppState) -> ReadinessChecks {
    let vault_ok = fs::metadata(state.vault.canonical_path()).is_ok_and(|meta| meta.is_dir())
        && fs::read_dir(state.vault.canonical_path()).is_ok();
    let vault = if vault_ok { "ok" } else { "failed" };

    let hosted_auth = match state.hosted_auth.as_deref() {
        None => "disabled",
        Some(store) => {
            if store.health_check().is_ok() {
                "ok"
            } else {
                "failed"
            }
        }
    };

    let search_index = match state.search_index.as_ref() {
        Some(index) if index.status().is_ok() => "ok",
        _ => "degraded",
    };

    let sync_store = match state.sync_store.as_deref() {
        Some(store) if store.health_check().is_ok() => "ok",
        _ => "degraded",
    };

    let object_storage = match state.object_storage.as_deref() {
        Some(storage) if storage.list_objects(None).is_ok() => "ok",
        _ => "degraded",
    };

    ReadinessChecks {
        vault,
        hosted_auth,
        search_index,
        sync_store,
        object_storage,
    }
}
