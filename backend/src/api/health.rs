use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Serialize;
use uuid::Uuid;

use crate::state::AppState;

/// 최소 1개 파일시스템 블록 할당을 강제해 지연 할당 `ENOSPC`·`EIO`까지 감지하는 프로브 페이로드입니다.
const READY_PROBE_PAYLOAD: [u8; 4096] = [b' '; 4096];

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

/// Vault 루트 디렉터리에 숨김 임시 파일(`.knowledgeos-ready-probe-*.tmp`) 생성·쓰기·동기화·삭제를
/// 수행해 권한 거부, 읽기 전용 파일시스템, 용량 부족(`ENOSPC`), I/O 오류를 감지합니다.
///
/// 점(`.`)으로 시작하는 비-Markdown 임시 파일만 사용하고 즉시 삭제하므로 사용자 노트, 트리,
/// 검색 색인 및 동기화 로그를 오염시키지 않습니다.
///
/// # Errors
///
/// 프로브 파일 생성·쓰기·동기화·삭제 중 권한 거부, 용량 부족(`ENOSPC`), I/O 오류가 발생하면
/// [`io::Error`]를 반환합니다.
pub fn probe_vault_writable(vault_root: &Path) -> io::Result<()> {
    probe_vault_writable_with(vault_root, |file| {
        file.write_all(&READY_PROBE_PAYLOAD)?;
        file.sync_data()
    })
}

fn probe_vault_writable_with<F>(vault_root: &Path, write_and_sync: F) -> io::Result<()>
where
    F: FnOnce(&mut fs::File) -> io::Result<()>,
{
    let probe_path = vault_root.join(format!(
        ".knowledgeos-ready-probe-{}-{}.tmp",
        std::process::id(),
        Uuid::now_v7()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)?;

    let write_result = write_and_sync(&mut file);
    drop(file);

    if let Err(err) = write_result {
        let _ = fs::remove_file(&probe_path);
        return Err(err);
    }

    fs::remove_file(&probe_path)
}

fn evaluate_readiness(state: &AppState) -> ReadinessChecks {
    let vault_path = state.vault.canonical_path();
    let vault_readable = fs::metadata(vault_path).is_ok_and(|meta| meta.is_dir())
        && fs::read_dir(vault_path).is_ok();
    let vault_ok = if !vault_readable {
        false
    } else if state.vault_write_required() {
        let write_result = match state.vault_write_probe.as_ref() {
            Some(probe) => probe.check(vault_path),
            None => probe_vault_writable(vault_path),
        };
        if let Err(error) = write_result {
            tracing::warn!(%error, "vault readiness write probe failed");
            false
        } else {
            true
        }
    } else {
        true
    };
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

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use tempfile::TempDir;

    use super::{probe_vault_writable, probe_vault_writable_with};

    #[test]
    fn probe_cleans_up_temp_file_on_success_enospc_and_io_error() {
        let dir = TempDir::new().expect("temp dir");

        probe_vault_writable(dir.path()).expect("writable dir should pass");
        assert!(
            fs::read_dir(dir.path()).unwrap().next().is_none(),
            "successful probe must not leave temp files"
        );

        let enospc = probe_vault_writable_with(dir.path(), |_| {
            Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "simulated ENOSPC",
            ))
        });
        assert_eq!(
            enospc.expect_err("ENOSPC must fail").kind(),
            io::ErrorKind::StorageFull
        );
        assert!(
            fs::read_dir(dir.path()).unwrap().next().is_none(),
            "ENOSPC failure must still remove temp probe file"
        );

        let eio = probe_vault_writable_with(dir.path(), |_| {
            Err(io::Error::other("simulated disk I/O error"))
        });
        assert!(eio.is_err());
        assert!(
            fs::read_dir(dir.path()).unwrap().next().is_none(),
            "I/O failure must still remove temp probe file"
        );
    }
}
