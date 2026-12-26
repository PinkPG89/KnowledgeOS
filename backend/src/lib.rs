//! `KnowledgeOS` backend library.

pub mod api;
pub mod application;
pub mod bounded_blocking;
pub mod config;
pub mod domain;
pub mod error;
pub mod infrastructure;
pub mod mcp;
pub mod native_key_lifecycle_runtime;
pub mod native_provisioning;
pub mod native_provisioning_runtime;
pub mod state;

use axum::Router;

use crate::{config::AppConfig, infrastructure::vault::VaultError, state::AppState};

/// 설정된 단일 활성 Vault로 [`AppState`]를 초기화하고 HTTP/MCP [`Router`]를 조립합니다.
///
/// # Errors
///
/// 설정된 단일 활성 Vault를 초기화할 수 없으면 [`VaultError`]를 반환합니다.
pub fn build_router(config: AppConfig) -> Result<Router, VaultError> {
    Ok(build_router_from_state(AppState::initialize(config)?))
}

/// 이미 조립된 state를 HTTP/MCP router에 주입합니다. Native IPC와 HTTP가 동일한 session registry를
/// 공유해야 하는 production composition과 contract test에서 사용합니다.
pub fn build_router_from_state(state: AppState) -> Router {
    let enable_local_sync_api = state.config.enable_local_sync_api;
    Router::new()
        .nest("/api", api::router_with_local_sync(enable_local_sync_api))
        .merge(mcp::http::router())
        .with_state(state)
}
