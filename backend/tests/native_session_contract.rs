#![cfg(unix)]

use std::{fs, sync::Arc};

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use tempfile::TempDir;
use time::OffsetDateTime;
use tokio::{io::AsyncReadExt, net::UnixStream};
use tower::ServiceExt;
use zeroize::Zeroizing;

use knowledgeos_backend::{
    build_router_from_state,
    config::AppConfig,
    domain::knowledge_object::manifest::Timestamp,
    infrastructure::{
        guarded_os_keyring_store::InMemoryCredentialBackend,
        local_session_handoff_ipc::UnixLocalSessionHandoffServer,
        os_random_challenge_generator::OsRandomChallengeGenerator,
    },
    state::AppState,
};

const HANDOFF_FRAME_BYTES: usize = 41;

struct Fixture {
    _directory: TempDir,
    application: axum::Router,
    ipc: UnixLocalSessionHandoffServer<OsRandomChallengeGenerator>,
    origin: String,
}

impl Fixture {
    fn new() -> Self {
        Self::with_origin(None)
    }

    fn with_origin(trusted_origin: Option<&str>) -> Self {
        let directory = tempfile::Builder::new()
            .prefix("kos-")
            .tempdir_in("/tmp")
            .unwrap_or_else(|_| TempDir::new().expect("root"));
        let vault = directory.path().join("v");
        fs::create_dir(&vault).expect("Vault");
        let mut config = AppConfig::for_test(&vault);
        config.state_root = directory.path().join("s");
        if let Some(trusted_origin) = trusted_origin {
            trusted_origin.clone_into(&mut config.trusted_origin);
        }
        let origin = config.trusted_origin.clone();
        let state = AppState::initialize_with_credential_backend(
            config,
            Arc::new(InMemoryCredentialBackend::default()),
        )
        .expect("state");
        let ipc = state
            .native_provisioning
            .as_ref()
            .expect("native resources")
            .bind_local_session_ipc()
            .expect("IPC");
        let application = build_router_from_state(state);
        Self {
            _directory: directory,
            application,
            ipc,
            origin,
        }
    }

    async fn issue_handoff(&self) -> Zeroizing<[u8; 32]> {
        let socket_path = self.ipc.socket_path().to_path_buf();
        let issued_at = Timestamp::try_from_datetime(OffsetDateTime::now_utc()).expect("timestamp");
        let serve = self.ipc.serve_one(issued_at);
        let client = async {
            let mut stream = UnixStream::connect(socket_path).await.expect("connect");
            let mut frame = Zeroizing::new([0_u8; HANDOFF_FRAME_BYTES]);
            stream.read_exact(&mut frame[..]).await.expect("frame");
            frame
        };
        let (serve_result, frame) = tokio::join!(serve, client);
        serve_result.expect("serve");
        assert_eq!(frame[0], 1);
        Zeroizing::new(frame[1..33].try_into().expect("handoff"))
    }

    fn exchange_request(origin: &str, handoff: &[u8; 32]) -> Request<Body> {
        let body = format!(r#"{{"handoff":"{}"}}"#, hex::encode(handoff));
        Request::builder()
            .method("POST")
            .uri("/api/native/session/exchange")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin)
            .body(Body::from(body))
            .expect("request")
    }

    async fn exchange_cookie(&self) -> String {
        let handoff = self.issue_handoff().await;
        let response = self
            .application
            .clone()
            .oneshot(Self::exchange_request(&self.origin, &handoff))
            .await
            .expect("exchange response");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        response
            .headers()
            .get(header::SET_COOKIE)
            .expect("session cookie")
            .to_str()
            .expect("ASCII cookie")
            .split(';')
            .next()
            .expect("cookie pair")
            .to_owned()
    }
}

#[tokio::test]
async fn https_origin_adds_secure_cookie_attribute() {
    let fixture = Fixture::with_origin(Some("https://knowledge.example"));
    let handoff = fixture.issue_handoff().await;
    let response = fixture
        .application
        .clone()
        .oneshot(Fixture::exchange_request(&fixture.origin, &handoff))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        response
            .headers()
            .get(header::SET_COOKIE)
            .expect("cookie")
            .to_str()
            .expect("ASCII")
            .contains("; Secure")
    );
}

#[tokio::test]
async fn exchanges_same_origin_handoff_once_into_http_only_cookie() {
    let fixture = Fixture::new();
    let handoff = fixture.issue_handoff().await;

    let forbidden = fixture
        .application
        .clone()
        .oneshot(Fixture::exchange_request(
            "https://attacker.example",
            &handoff,
        ))
        .await
        .expect("response");
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    let response = fixture
        .application
        .clone()
        .oneshot(Fixture::exchange_request(&fixture.origin, &handoff))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .expect("cache control"),
        "no-store, private"
    );
    let cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .expect("cookie")
        .to_str()
        .expect("ASCII cookie");
    assert!(cookie.starts_with("knowledgeos_local_session="));
    assert!(cookie.contains("; HttpOnly"));
    assert!(cookie.contains("; SameSite=Strict"));
    assert!(cookie.contains("; Path=/api/native"));
    assert!(cookie.contains("; Max-Age=900"));
    assert!(!cookie.contains("; Secure"));
    assert!(!cookie.contains(&hex::encode(&handoff[..])));
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(body.as_ref(), b"");

    let replay_request = Fixture::exchange_request(&fixture.origin, &handoff);
    let replay = fixture
        .application
        .oneshot(replay_request)
        .await
        .expect("response");
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rejects_missing_origin_and_malformed_handoff_without_cookie() {
    let fixture = Fixture::new();
    let request = Request::builder()
        .method("POST")
        .uri("/api/native/session/exchange")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"handoff":"ABC"}"#))
        .expect("request");

    let response = fixture
        .application
        .clone()
        .oneshot(request)
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response.headers().get(header::SET_COOKIE).is_none());

    let malformed = Request::builder()
        .method("POST")
        .uri("/api/native/session/exchange")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .body(Body::from(r#"{"handoff":"ABC"}"#))
        .expect("request");
    let response = fixture
        .application
        .oneshot(malformed)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn unavailable_native_resources_return_service_unavailable() {
    let directory = TempDir::new().expect("root");
    let vault = directory.path().join("vault");
    let state_file = directory.path().join("state-file");
    fs::create_dir(&vault).expect("Vault");
    fs::write(&state_file, b"not a directory").expect("state fixture");
    let mut config = AppConfig::for_test(&vault);
    config.state_root = state_file;
    let origin = config.trusted_origin.clone();
    let state = AppState::initialize(config).expect("degraded state");
    assert!(state.native_provisioning.is_none());
    let application = build_router_from_state(state);

    let response = application
        .oneshot(Fixture::exchange_request(&origin, &[0_u8; 32]))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

#[tokio::test]
async fn authenticated_cookie_issues_vault_bound_provisioning_challenge() {
    let fixture = Fixture::new();
    let cookie = fixture.exchange_cookie().await;
    let request = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/challenges")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, cookie)
        .body(Body::from(
            r#"{"action":"provision","purpose":"protected_index"}"#,
        ))
        .expect("request");

    let response = fixture
        .application
        .clone()
        .oneshot(request)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .expect("cache control"),
        "no-store, private"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
    let challenge_id = payload["challenge_id"].as_str().expect("challenge ID");
    assert_eq!(challenge_id.len(), 64);
    assert!(
        challenge_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
    assert!(
        payload["required_confirmation"]
            .as_str()
            .expect("confirmation")
            .starts_with("PROVISION ")
    );
    assert!(payload["expires_at"].is_string());
}

#[tokio::test]
async fn provisioning_challenge_rejects_missing_session_and_wrong_origin() {
    let fixture = Fixture::new();
    let body = r#"{"action":"rotate","purpose":"vault_key_encryption"}"#;
    let missing_session = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/challenges")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .body(Body::from(body))
        .expect("request");
    let response = fixture
        .application
        .clone()
        .oneshot(missing_session)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let cookie = fixture.exchange_cookie().await;
    let wrong_origin = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/challenges")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, "https://attacker.example")
        .header(header::COOKIE, cookie)
        .body(Body::from(body))
        .expect("request");
    let response = fixture
        .application
        .oneshot(wrong_origin)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn wrong_confirmation_consumes_challenge_before_lifecycle_execution() {
    let fixture = Fixture::new();
    let cookie = fixture.exchange_cookie().await;
    let issue = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/challenges")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, &cookie)
        .body(Body::from(
            r#"{"action":"provision","purpose":"protected_index"}"#,
        ))
        .expect("issue request");
    let issue_response = fixture
        .application
        .clone()
        .oneshot(issue)
        .await
        .expect("issue response");
    assert_eq!(issue_response.status(), StatusCode::OK);
    let issue_body = issue_response
        .into_body()
        .collect()
        .await
        .expect("issue body")
        .to_bytes();
    let challenge: serde_json::Value = serde_json::from_slice(&issue_body).expect("JSON");
    let challenge_id = challenge["challenge_id"].as_str().expect("challenge ID");
    let confirmation = challenge["required_confirmation"]
        .as_str()
        .expect("confirmation");

    let wrong = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/execute")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, &cookie)
        .body(Body::from(
            serde_json::json!({
                "challenge_id": challenge_id,
                "confirmation": "WRONG"
            })
            .to_string(),
        ))
        .expect("wrong confirmation");
    let response = fixture
        .application
        .clone()
        .oneshot(wrong)
        .await
        .expect("wrong response");
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let replay = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/execute")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, cookie)
        .body(Body::from(
            serde_json::json!({
                "challenge_id": challenge_id,
                "confirmation": confirmation
            })
            .to_string(),
        ))
        .expect("replay");
    let response = fixture
        .application
        .oneshot(replay)
        .await
        .expect("replay response");
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn authenticated_status_reports_metadata_only_uninitialized_readiness() {
    let fixture = Fixture::new();
    let cookie = fixture.exchange_cookie().await;
    let request = Request::builder()
        .method("GET")
        .uri("/api/native/provisioning/status")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("status request");

    let response = fixture
        .application
        .oneshot(request)
        .await
        .expect("status response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .expect("cache control"),
        "no-store, private"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
    assert_eq!(payload["metadata_scope"], "tracked_metadata_only");
    assert_eq!(payload["untracked_secure_keys_detectable"], false);
    assert_eq!(payload["review_required"], false);
    assert_eq!(payload["secure_cleanup_required"], false);
    assert!(
        payload["interrupted_operations"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    assert!(
        payload["recent_terminal_operations"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    let purposes = payload["purposes"].as_array().expect("purposes");
    assert_eq!(purposes.len(), 2);
    assert!(purposes.iter().all(|purpose| {
        purpose["readiness"] == "uninitialized"
            && purpose["active_key"].is_null()
            && purpose["review_items"]
                .as_array()
                .is_some_and(Vec::is_empty)
    }));
}

#[tokio::test]
async fn authenticated_key_audit_is_no_store_and_validates_cursor_page() {
    let fixture = Fixture::new();
    let cookie = fixture.exchange_cookie().await;
    let request = Request::builder()
        .method("GET")
        .uri("/api/native/provisioning/audit?limit=10")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("audit request");
    let response = fixture
        .application
        .clone()
        .oneshot(request)
        .await
        .expect("audit response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .expect("cache control"),
        "no-store, private"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let payload: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
    assert!(payload["events"].as_array().is_some_and(Vec::is_empty));
    assert!(payload["next_cursor"].is_null());

    let invalid = Request::builder()
        .method("GET")
        .uri("/api/native/provisioning/audit?cursor=0")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("invalid request");
    let response = fixture
        .application
        .oneshot(invalid)
        .await
        .expect("invalid response");
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn reconciliation_requires_session_origin_and_exact_confirmation() {
    let fixture = Fixture::new();
    let target_key_id = knowledgeos_backend::domain::knowledge_object::identity::KeyId::generate();
    let body = serde_json::json!({
        "action": "resume",
        "target_key_id": target_key_id,
        "confirmation": "WRONG"
    })
    .to_string();
    let missing_session = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/reconcile")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .body(Body::from(body.clone()))
        .expect("request");
    let response = fixture
        .application
        .clone()
        .oneshot(missing_session)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let cookie = fixture.exchange_cookie().await;
    let wrong_origin = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/reconcile")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, "https://attacker.example")
        .header(header::COOKIE, &cookie)
        .body(Body::from(body.clone()))
        .expect("request");
    let response = fixture
        .application
        .clone()
        .oneshot(wrong_origin)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let wrong_confirmation = Request::builder()
        .method("POST")
        .uri("/api/native/provisioning/reconcile")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, &fixture.origin)
        .header(header::COOKIE, cookie)
        .body(Body::from(body))
        .expect("request");
    let response = fixture
        .application
        .oneshot(wrong_confirmation)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
#[tokio::test]
async fn unsupported_os_returns_service_unavailable_for_native_routes() {
    let directory = TempDir::new().expect("root");
    let vault = directory.path().join("vault");
    fs::create_dir(&vault).expect("Vault");
    let mut config = AppConfig::for_test(&vault);
    config.state_root = directory.path().join("state");
    let origin = config.trusted_origin.clone();
    let state = AppState::initialize(config).expect("state on unsupported OS");
    assert!(state.native_provisioning.is_none());
    let application = build_router_from_state(state);

    let exchange = application
        .clone()
        .oneshot(Fixture::exchange_request(&origin, &[0_u8; 32]))
        .await
        .expect("exchange response");
    assert_eq!(exchange.status(), StatusCode::SERVICE_UNAVAILABLE);

    let status = application
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/native/provisioning/status")
                .header(header::ORIGIN, &origin)
                .body(Body::empty())
                .expect("status request"),
        )
        .await
        .expect("status response");
    assert_eq!(status.status(), StatusCode::SERVICE_UNAVAILABLE);

    let health = application
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/health")
                .body(Body::empty())
                .expect("health request"),
        )
        .await
        .expect("health response");
    assert_eq!(health.status(), StatusCode::OK);
}
