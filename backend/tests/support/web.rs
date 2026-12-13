use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use knowledgeos_backend::{application::web_access::WebAccounts, build_router, config::AppConfig};
use serde_json::json;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

pub const ORIGIN: &str = "http://127.0.0.1:3000";
const EDITOR_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub fn accounts(entries: &[(&str, &str, &str, &str)]) -> WebAccounts {
    let config = entries
        .iter()
        .map(|(id, role, root, token)| {
            json!({ "id": id, "role": role, "root": root,
            "login_token_sha256": hex::encode(Sha256::digest(token.as_bytes())) })
        })
        .collect::<Vec<_>>();
    WebAccounts::from_json(&serde_json::to_vec(&config).unwrap()).unwrap()
}

pub async fn editor_router(mut config: AppConfig) -> (Router, String) {
    config.web_accounts = accounts(&[("editor", "editor", "", EDITOR_TOKEN)]);
    let origin = config.trusted_origin.clone();
    let app = build_router(config).expect("test Vault should initialize");
    let cookie = login(&app, &origin, "editor", EDITOR_TOKEN).await;
    (app, cookie)
}

pub async fn login(app: &Router, origin: &str, id: &str, token: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/web/session")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, origin)
                .body(Body::from(json!({ "id": id, "token": token }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly; SameSite=Strict"));
    assert_eq!(cookie.contains("; Secure"), origin.starts_with("https://"));
    cookie.split_once(';').unwrap().0.to_owned()
}
