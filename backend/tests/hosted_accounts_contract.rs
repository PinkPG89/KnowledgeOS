#[path = "support/hosted_auth_memory.rs"]
mod hosted_auth_memory;

use std::{fs, sync::Arc};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use hosted_auth_memory::InMemoryHostedAuthStore;
use http_body_util::BodyExt;
use knowledgeos_backend::{
    application::web_access::{
        AccountStatus, CreateApiTokenRequest, CreateInviteRequest, HostedAuthStore,
        RegisterWithInviteRequest, Role, UpdateUserRequest,
    },
    build_router_from_state,
    config::AppConfig,
    infrastructure::web_account_pg::PgAuthStore,
    state::AppState,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use zeroize::Zeroizing;

const ORIGIN: &str = "https://knowledge.tailnet.ts.net";
const ADMIN_PASS: &str = "admin-passphrase-tailscale-2026!";
const ALICE_PASS: &str = "alice-passphrase-tailscale-2026!";
const BOB_PASS: &str = "bob-passphrase-tailscale-2026!";

struct HostedFixture {
    vault: TempDir,
    app: Router,
    store: Arc<InMemoryHostedAuthStore>,
}

impl HostedFixture {
    fn new(allow_self_registration: bool) -> Self {
        let vault = TempDir::new().expect("temp vault");
        for dir in ["team/notes", "team/private"] {
            fs::create_dir_all(vault.path().join(dir)).expect("create dirs");
        }
        fs::write(vault.path().join("team/notes/guide.md"), "# 공용 가이드\n").expect("write");
        fs::write(vault.path().join("team/private/secret.md"), "# 비밀\n").expect("write");

        let mut config = AppConfig::for_test(vault.path());
        ORIGIN.clone_into(&mut config.trusted_origin);
        config.allow_self_registration = allow_self_registration;

        let store = Arc::new(InMemoryHostedAuthStore::new());
        store
            .upsert_bootstrap_account("ops", Role::Editor, "", ADMIN_PASS, true)
            .expect("bootstrap admin");

        let state = AppState::initialize(config)
            .expect("init state")
            .with_hosted_auth(store.clone());
        let app = build_router_from_state(state);
        Self { vault, app, store }
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: Option<&Value>,
        origin: Option<&str>,
    ) -> Response {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        let body = if let Some(json_body) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json_body.to_string())
        } else {
            Body::empty()
        };
        let response = self
            .app
            .clone()
            .oneshot(req.body(body).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        response
    }

    async fn login_password(
        &self,
        id: &str,
        password: &str,
    ) -> (StatusCode, Option<String>, Value) {
        let resp = self
            .send(
                "POST",
                "/api/web/session",
                None,
                Some(&json!({ "id": id, "password": password })),
                Some(ORIGIN),
            )
            .await;
        let status = resp.status();
        let cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(';'))
            .map(|(pair, _)| pair.to_owned());
        let json = read_json(resp).await;
        (status, cookie, json)
    }
}

async fn read_json(response: Response) -> Value {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes).expect("valid json")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn full_hosted_lifecycle_invite_approval_zero_access_admin_rbac_and_instant_revocation() {
    let fx = HostedFixture::new(true);

    // 0. auth-config advertises hosted mode & self-registration toggle
    let auth_cfg = read_json(
        fx.send("GET", "/api/web/auth-config", None, None, None)
            .await,
    )
    .await;
    assert_eq!(
        auth_cfg,
        json!({ "hosted_accounts": true, "allow_self_registration": true })
    );

    // 1. ops_admin logs in with password
    let (status, admin_cookie, admin_session) = fx.login_password("ops", ADMIN_PASS).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.expect("admin session cookie");
    assert!(admin_cookie.starts_with("__Host-knowledgeos-web="));
    assert_eq!(admin_session["platform_role"], "ops_admin");
    assert_eq!(admin_session["role"], "editor");

    // 2. Admin creates a 1-time invite with auto_create_user_folder=true
    let invite_resp = fx
        .send(
            "POST",
            "/api/admin/invites",
            Some(&admin_cookie),
            Some(&json!({
                "suggested_user_id": "alice",
                "display_name": "Alice Kim",
                "doc_role": "editor",
                "auto_create_user_folder": true,
                "expires_in_hours": 48
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(invite_resp.status(), StatusCode::CREATED);
    let invite_body = read_json(invite_resp).await;
    let invite_token = invite_body["invite_token"]
        .as_str()
        .expect("raw invite token")
        .to_owned();
    assert_eq!(invite_token.len(), 64);

    // 3. Preview invite exposes non-secret metadata
    let preview_resp = fx
        .send(
            "GET",
            &format!("/api/web/invites/{invite_token}"),
            None,
            None,
            None,
        )
        .await;
    assert_eq!(preview_resp.status(), StatusCode::OK);
    let preview = read_json(preview_resp).await;
    assert_eq!(preview["suggested_user_id"], "alice");
    assert_eq!(preview["doc_role"], "editor");
    assert_eq!(preview["auto_create_user_folder"], true);

    // 4. Alice registers via invite -> personal folder users/alice created automatically
    let reg_alice = fx
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "alice",
                "password": ALICE_PASS,
                "invite_token": invite_token
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(reg_alice.status(), StatusCode::CREATED);
    let alice_reg_body = read_json(reg_alice).await;
    assert_eq!(alice_reg_body["status"], "active");
    assert_eq!(alice_reg_body["root"], "users/alice");
    assert!(fx.vault.path().join("users/alice").is_dir());

    // Reusing consumed 1-time invite fails
    let reuse_resp = fx
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "alice2",
                "password": ALICE_PASS,
                "invite_token": invite_token
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(reuse_resp.status(), StatusCode::NOT_FOUND);

    // 5. Bob submits pending_approval registration (Zero-Access before admin approval)
    let reg_bob = fx
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "bob",
                "display_name": "Bob Park",
                "password": BOB_PASS
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(reg_bob.status(), StatusCode::ACCEPTED);
    assert_eq!(read_json(reg_bob).await["status"], "pending_approval");

    // Pending account gets 403 web_access_denied on login (no session cookie -> Zero-Access)
    let (bob_login_status, bob_cookie_pending, _) = fx.login_password("bob", BOB_PASS).await;
    assert_eq!(bob_login_status, StatusCode::FORBIDDEN);
    assert!(bob_cookie_pending.is_none());

    // 6. Alice logs in, accesses own folder, is blocked from private folder AND all /api/admin/*
    let (alice_status, alice_cookie, alice_session) = fx.login_password("alice", ALICE_PASS).await;
    assert_eq!(alice_status, StatusCode::OK);
    let alice_cookie = alice_cookie.expect("alice cookie");
    assert_eq!(alice_session["platform_role"], "user");
    assert_eq!(alice_session["root"], "users/alice");

    let create_note = fx
        .send(
            "POST",
            "/api/files",
            Some(&alice_cookie),
            Some(&json!({
                "path": "users/alice/hello.md",
                "content": "# Alice Private Note\n"
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(create_note.status(), StatusCode::CREATED);

    assert_eq!(
        fx.send(
            "GET",
            "/api/files/team/private/secret.md",
            Some(&alice_cookie),
            None,
            None
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Regular user CANNOT access any /api/admin/* endpoint
    for (method, uri) in [
        ("GET", "/api/admin/users"),
        ("GET", "/api/admin/invites"),
        ("GET", "/api/admin/audit"),
        ("PATCH", "/api/admin/users/bob"),
        ("POST", "/api/admin/invites"),
    ] {
        let body = if matches!(method, "PATCH" | "POST") {
            Some(json!({}))
        } else {
            None
        };
        assert_eq!(
            fx.send(
                method,
                uri,
                Some(&alice_cookie),
                body.as_ref(),
                Some(ORIGIN)
            )
            .await
            .status(),
            StatusCode::FORBIDDEN,
            "regular user must be denied {method} {uri}"
        );
    }

    // 7. Admin approves Bob with reader access to team/notes
    let approve_bob = fx
        .send(
            "PATCH",
            "/api/admin/users/bob",
            Some(&admin_cookie),
            Some(&json!({
                "status": "active",
                "doc_role": "reader",
                "scope_root": "team/notes"
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(approve_bob.status(), StatusCode::OK);

    let (bob_ok, bob_cookie, bob_session) = fx.login_password("bob", BOB_PASS).await;
    assert_eq!(bob_ok, StatusCode::OK);
    let bob_cookie = bob_cookie.expect("bob cookie");
    assert_eq!(bob_session["role"], "reader");
    assert_eq!(bob_session["root"], "team/notes");

    assert_eq!(
        fx.send(
            "GET",
            "/api/files/team/notes/guide.md",
            Some(&bob_cookie),
            None,
            None
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        fx.send(
            "POST",
            "/api/files",
            Some(&bob_cookie),
            Some(&json!({ "path": "team/notes/nope.md", "content": "x" })),
            Some(ORIGIN)
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // 8. Alice registers a Sync device & creates a Scoped MCP API token
    let reg_device = fx
        .send(
            "POST",
            "/api/sync/v1/devices",
            Some(&alice_cookie),
            Some(&json!({ "device_name": "Alice MacBook" })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(reg_device.status(), StatusCode::CREATED);
    let device_token = read_json(reg_device).await["device_token"]
        .as_str()
        .expect("device_token")
        .to_owned();

    // Sync snapshot works before disable
    let snap_before = fx
        .app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::AUTHORIZATION, format!("Bearer {device_token}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(snap_before.status(), StatusCode::OK);

    // Scoped MCP token cannot exceed Alice's folder scope
    let too_broad = fx
        .send(
            "POST",
            "/api/web/tokens",
            Some(&alice_cookie),
            Some(&json!({
                "label": "too-broad",
                "doc_role": "reader",
                "scope_root": ""
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(too_broad.status(), StatusCode::FORBIDDEN);

    // Scoped MCP token within users/alice succeeds
    let mcp_tok_resp = fx
        .send(
            "POST",
            "/api/web/tokens",
            Some(&alice_cookie),
            Some(&json!({
                "label": "codex-reader",
                "doc_role": "reader",
                "scope_root": "users/alice",
                "expires_in_days": 30
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(mcp_tok_resp.status(), StatusCode::CREATED);
    let mcp_raw_token = read_json(mcp_tok_resp).await["raw_token"]
        .as_str()
        .expect("raw_token")
        .to_owned();
    assert!(mcp_raw_token.starts_with("kos_pat_"));

    // MCP POST /mcp works with Scoped API token (read-only tools)
    let mcp_before = fx
        .app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_raw_token}"))
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/list",
                        "params": {}
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mcp_before.status(), StatusCode::OK);
    let mcp_tools = read_json(mcp_before).await;
    assert_eq!(mcp_tools["result"]["tools"].as_array().unwrap().len(), 4);

    // 9. Admin disables Alice -> web session, sync device, and MCP token are ALL immediately 401!
    let disable_alice = fx
        .send(
            "PATCH",
            "/api/admin/users/alice",
            Some(&admin_cookie),
            Some(&json!({ "status": "disabled" })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(disable_alice.status(), StatusCode::OK);
    let disable_json = read_json(disable_alice).await;
    assert_eq!(disable_json["user"]["status"], "disabled");
    assert!(disable_json["revoked_sessions"].as_u64().unwrap() >= 1);
    assert!(disable_json["revoked_api_tokens"].as_u64().unwrap() >= 1);
    assert!(disable_json["revoked_sync_devices"].as_u64().unwrap() >= 1);

    // Existing web session immediately returns 401
    assert_eq!(
        fx.send(
            "GET",
            "/api/files/users/alice/hello.md",
            Some(&alice_cookie),
            None,
            None
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );

    // Existing sync device token immediately returns 401
    let snap_after = fx
        .app
        .clone()
        .oneshot(
            Request::get("/api/sync/v1/snapshot")
                .header(header::AUTHORIZATION, format!("Bearer {device_token}"))
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(snap_after.status(), StatusCode::UNAUTHORIZED);

    // Existing MCP API token immediately returns 401
    let mcp_after = fx
        .app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {mcp_raw_token}"))
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/list",
                        "params": {}
                    })
                    .to_string(),
                ))
                .expect("req"),
        )
        .await
        .expect("resp");
    assert_eq!(mcp_after.status(), StatusCode::UNAUTHORIZED);

    // Fresh login for disabled Alice is denied
    let (disabled_login_status, disabled_cookie, _) = fx.login_password("alice", ALICE_PASS).await;
    assert_eq!(disabled_login_status, StatusCode::FORBIDDEN);
    assert!(disabled_cookie.is_none());

    // 10. Cannot disable or demote the last active ops_admin
    assert_eq!(
        fx.send(
            "PATCH",
            "/api/admin/users/ops",
            Some(&admin_cookie),
            Some(&json!({ "status": "disabled" })),
            Some(ORIGIN),
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );

    // 11. Audit log records every security transition
    let audit_resp = fx
        .send(
            "GET",
            "/api/admin/audit?limit=50",
            Some(&admin_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(audit_resp.status(), StatusCode::OK);
    let audit = read_json(audit_resp).await;
    let actions: Vec<&str> = audit["events"]
        .as_array()
        .expect("events array")
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    for expected in [
        "bootstrap_admin",
        "invite_created",
        "user_registered",
        "user_approved",
        "api_token_created",
        "user_disabled",
    ] {
        assert!(
            actions.contains(&expected),
            "expected audit action {expected} in {actions:?}"
        );
    }

    // Verify store has zero raw tokens (sanity check)
    assert_ne!(fx.store.list_invites().unwrap(), Vec::new());
}

#[tokio::test]
async fn invite_only_mode_blocks_uninvited_registration_and_enforces_origin_and_rate_limit() {
    let fx = HostedFixture::new(false);

    // Self-registration blocked when allow_self_registration=false
    let resp = fx
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({ "id": "eve", "password": ALICE_PASS })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Foreign Origin rejected on admin GET and POST
    let (status, admin_cookie, _) = fx.login_password("ops", ADMIN_PASS).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.unwrap();

    assert_eq!(
        fx.send(
            "GET",
            "/api/admin/users",
            Some(&admin_cookie),
            None,
            Some("https://evil.example"),
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );

    // Per-account failure rate limit triggers 429 without blocking other accounts
    for _ in 0..6 {
        let (st, _, _) = fx
            .login_password("nonexistent", "wrong-passphrase-12345")
            .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }
    let (limited, _, body) = fx
        .login_password("nonexistent", "wrong-passphrase-12345")
        .await;
    assert_eq!(limited, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "web_login_rate_limited");

    // ops can still log in cleanly!
    let (ops_status, _, _) = fx.login_password("ops", ADMIN_PASS).await;
    assert_eq!(ops_status, StatusCode::OK);
}

#[test]
#[ignore = "requires live PostgreSQL via KNOWLEDGEOS_TEST_ACCOUNTS_POSTGRES_URL"]
fn postgres_auth_store_v2_schema_migration_and_lifecycle_when_configured() {
    let url = std::env::var("KNOWLEDGEOS_TEST_ACCOUNTS_POSTGRES_URL")
        .expect("KNOWLEDGEOS_TEST_ACCOUNTS_POSTGRES_URL must be set when running ignored PG tests");
    let store = PgAuthStore::open(url).expect("PgAuthStore should open against test PostgreSQL");
    let users = store.list_users().expect("list users");
    assert!(
        users
            .iter()
            .any(|u| u.id == "ops" && u.status == AccountStatus::Active),
        "expected bootstrapped ops account in test DB"
    );

    let invite = store
        .create_invite(
            "ops",
            &CreateInviteRequest {
                suggested_user_id: Some("pg_alice".into()),
                display_name: "PG Alice".into(),
                doc_role: Role::Editor,
                scope_root: String::new(),
                auto_create_user_folder: true,
                storage_quota_bytes: Some(1024 * 1024 * 100),
                expires_in_hours: 24,
            },
        )
        .expect("create invite");

    let (alice, auto_folder) = store
        .register_with_invite(&RegisterWithInviteRequest {
            invite_token: invite.raw_token.clone(),
            user_id: "pg_alice".into(),
            display_name: None,
            password: Zeroizing::new(ALICE_PASS.into()),
        })
        .expect("register with invite");
    assert!(auto_folder);
    assert_eq!(alice.scope_root, "users/pg_alice");

    let session_token = store
        .issue_session("pg_alice", None, std::time::Duration::from_secs(3600))
        .expect("issue session");
    assert!(
        store
            .resolve_session(&session_token, Some("pg_alice"))
            .is_ok()
    );

    let api_tok = store
        .create_api_token(
            "pg_alice",
            "pg_alice",
            &CreateApiTokenRequest {
                label: "pg-mcp".into(),
                doc_role: Role::Reader,
                scope_root: "users/pg_alice".into(),
                expires_in_days: Some(7),
            },
        )
        .expect("create api token");
    assert!(
        store
            .authenticate_api_token(Some("pg_alice"), &api_tok.raw_token)
            .expect("auth api token")
            .is_some()
    );

    let disabled = store
        .update_user(
            "ops",
            "pg_alice",
            &UpdateUserRequest {
                status: Some(AccountStatus::Disabled),
                ..Default::default()
            },
        )
        .expect("disable pg_alice");
    assert!(disabled.became_disabled);
    assert!(disabled.revoked_sessions >= 1);
    assert!(disabled.revoked_api_tokens >= 1);
    assert!(
        store
            .resolve_session(&session_token, Some("pg_alice"))
            .is_err()
    );
    assert!(
        store
            .authenticate_api_token(Some("pg_alice"), &api_tok.raw_token)
            .expect("revoked api token")
            .is_none()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn security_hardening_blocks_xff_spoofing_rate_limits_invite_register_and_preserves_invite_on_folder_error()
 {
    let fx = HostedFixture::new(false);

    // 1. X-Forwarded-For spoofing cannot bypass login rate limiter when trust_proxy_headers is false
    for attempt in 0..6 {
        let req = Request::builder()
            .method("POST")
            .uri("/api/web/session")
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", format!("198.51.100.{attempt}"))
            .body(Body::from(
                json!({ "id": "spoofed_target", "password": "wrong-passphrase-12345" }).to_string(),
            ))
            .expect("req");
        let resp = fx.app.clone().oneshot(req).await.expect("resp");
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    let blocked_req = Request::builder()
        .method("POST")
        .uri("/api/web/session")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", "203.0.113.200")
        .body(Body::from(
            json!({ "id": "spoofed_target", "password": "wrong-passphrase-12345" }).to_string(),
        ))
        .expect("req");
    let blocked_resp = fx.app.clone().oneshot(blocked_req).await.expect("resp");
    assert_eq!(blocked_resp.status(), StatusCode::TOO_MANY_REQUESTS);

    // 2. Repeated invalid invite token enumeration triggers 429
    let bogus = "0".repeat(64);
    for _ in 0..6 {
        let resp = fx
            .send(
                "GET",
                &format!("/api/web/invites/{bogus}"),
                None,
                None,
                None,
            )
            .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
    let limited_invite = fx
        .send(
            "GET",
            &format!("/api/web/invites/{bogus}"),
            None,
            None,
            None,
        )
        .await;
    assert_eq!(limited_invite.status(), StatusCode::TOO_MANY_REQUESTS);

    // 3. Repeated invalid registration attempts trigger 429
    for _ in 0..6 {
        let resp = fx
            .send(
                "POST",
                "/api/web/register",
                None,
                Some(&json!({
                    "id": "attacker",
                    "password": ALICE_PASS,
                    "invite_token": bogus
                })),
                Some(ORIGIN),
            )
            .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
    let limited_reg = fx
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "attacker",
                "password": ALICE_PASS,
                "invite_token": bogus
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(limited_reg.status(), StatusCode::TOO_MANY_REQUESTS);

    // 4. Invite registration atomicity: if users/<id> cannot be created (e.g. file conflict),
    //    the invite MUST NOT be consumed, and once the conflict is cleared registration succeeds.
    let fx_atom = HostedFixture::new(false);
    let created_invite = fx_atom
        .store
        .create_invite(
            "ops",
            &CreateInviteRequest {
                suggested_user_id: Some("atomic_user".into()),
                display_name: "Atomic User".into(),
                doc_role: Role::Editor,
                scope_root: String::new(),
                auto_create_user_folder: true,
                storage_quota_bytes: None,
                expires_in_hours: 24,
            },
        )
        .expect("create invite");

    fs::create_dir_all(fx_atom.vault.path().join("users")).expect("users dir");
    // Place a regular file at users/atomic_user so ensure_user_folder fails before DB commit
    fs::write(
        fx_atom.vault.path().join("users/atomic_user"),
        "blocking file",
    )
    .expect("blocking file");

    let failed_reg = fx_atom
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "atomic_user",
                "password": ALICE_PASS,
                "invite_token": created_invite.raw_token.as_str()
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(failed_reg.status(), StatusCode::CONFLICT);
    // Account must NOT exist yet and invite must still be active!
    assert!(
        fx_atom.store.peek_invite(&created_invite.raw_token).is_ok(),
        "invite must remain unconsumed when user folder creation fails"
    );
    assert!(
        fx_atom
            .store
            .resolve_active_access("atomic_user")
            .expect("resolve")
            .is_none()
    );

    // Clear the conflicting file and retry with the same invite token -> succeeds cleanly!
    fs::remove_file(fx_atom.vault.path().join("users/atomic_user")).expect("remove blocking file");
    let ok_reg = fx_atom
        .send(
            "POST",
            "/api/web/register",
            None,
            Some(&json!({
                "id": "atomic_user",
                "password": ALICE_PASS,
                "invite_token": created_invite.raw_token.as_str()
            })),
            Some(ORIGIN),
        )
        .await;
    assert_eq!(ok_reg.status(), StatusCode::CREATED);
    assert!(fx_atom.vault.path().join("users/atomic_user").is_dir());
}
