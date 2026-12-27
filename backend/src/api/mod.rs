//! HTTP API 라우터와 어댑터 계층입니다.

use axum::{
    Router,
    http::{HeaderValue, header},
    middleware,
    response::Response,
    routing::post,
};

use crate::state::AppState;

mod admin;
pub mod ai_drafts;
pub mod attachments;
pub mod error;
pub mod files;
pub mod health;
pub mod metadata;
pub mod native_provisioning;
pub mod native_session;
pub mod objects;
pub mod search;
pub mod sync;
mod sync_local;
pub mod tree;
pub mod vault_ops;
mod web_session;

pub fn router() -> Router<AppState> {
    router_with_local_sync(false)
}

pub fn router_with_local_sync(enable_local_sync_api: bool) -> Router<AppState> {
    let web = Router::new()
        .merge(web_session::router())
        .merge(admin::router())
        .merge(search::router())
        .merge(tree::router())
        .merge(vault_ops::router())
        .merge(objects::router())
        .merge(sync::router(enable_local_sync_api))
        .merge(ai_drafts::router())
        .route("/files", post(files::create_file))
        .nest("/files", files::router())
        .nest("/attachments", attachments::router())
        .nest("/metadata", metadata::router())
        .layer(middleware::map_response(
            |mut response: Response| async move {
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                response
            },
        ));
    Router::new()
        .merge(health::router())
        .merge(native_session::router())
        .merge(native_provisioning::router())
        .merge(web)
}
