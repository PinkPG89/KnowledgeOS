#![allow(clippy::too_many_lines)]

use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use knowledgeos_backend::{
    application::web_access::{Role, WebAccess},
    build_router,
    config::AppConfig,
    domain::path::CanonicalPath,
    mcp,
    state::AppState,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::BufReader;
use tower::ServiceExt;

#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

const READER_KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EDITOR_KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ANTIGRAVITY_KEY: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ORIGIN: &str = "https://knowledge.test";

struct Fixture {
    vault: TempDir,
    app: Router,
    config: AppConfig,
}

impl Fixture {
    fn new() -> Self {
        let vault = TempDir::new().unwrap();
        for dir in ["team/notes", "team/private"] {
            fs::create_dir_all(vault.path().join(dir)).unwrap();
        }
        fs::write(
            vault.path().join("team/notes/아키텍처.md"),
            "# 아키텍처\n\n한글검색타겟 단일 Axum 백엔드 설계\n\n[[인덱스]]\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/인덱스.md"),
            "# 인덱스\n\n- [[아키텍처]]\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/기밀.md"),
            "# 기밀 문서\n\n한글검색타겟 절대노출금지비밀\n",
        )
        .unwrap();

        let mut config = AppConfig::for_test(vault.path());
        ORIGIN.clone_into(&mut config.trusted_origin);
        config.web_accounts = web::accounts(&[
            ("reader", "reader", "team/notes", READER_KEY),
            ("editor", "editor", "team/notes", EDITOR_KEY),
            ("antigravity", "editor", "team/notes", ANTIGRAVITY_KEY),
        ]);
        let app = build_router(config.clone()).unwrap();
        Self { vault, app, config }
    }

    async fn post_mcp(
        &self,
        bearer: Option<&str>,
        account_header: Option<&str>,
        origin: Option<&str>,
        payload: Value,
    ) -> Response {
        let mut req = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = bearer {
            req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(account) = account_header {
            req = req.header("x-knowledgeos-account", account);
        }
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        let resp = self
            .app
            .clone()
            .oneshot(req.body(Body::from(payload.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        resp
    }
}

async fn read_json(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn mcp_http_enforces_auth_origin_and_method_boundaries() {
    let fx = Fixture::new();

    // Missing credentials -> 401
    let unauth = fx
        .post_mcp(
            None,
            None,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    assert!(unauth.headers().contains_key(header::WWW_AUTHENTICATE));

    // Wrong token -> 401
    let bad = fx
        .post_mcp(
            Some("reader:0000000000000000000000000000000000000000000000000000000000000000"),
            None,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

    // Mismatched account header -> 401
    let mismatched = fx
        .post_mcp(
            Some(&format!("reader:{READER_KEY}")),
            Some("editor"),
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(mismatched.status(), StatusCode::UNAUTHORIZED);

    // Untrusted browser Origin -> 403
    let evil_origin = fx
        .post_mcp(
            Some(&format!("reader:{READER_KEY}")),
            None,
            Some("https://evil.example"),
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(evil_origin.status(), StatusCode::FORBIDDEN);

    // Split Authorization: Bearer <token> + X-KnowledgeOS-Account -> 200
    let split = fx
        .post_mcp(
            Some(READER_KEY),
            Some("reader"),
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
        )
        .await;
    assert_eq!(split.status(), StatusCode::OK);

    // Notification returns 202 Accepted
    let notif = fx
        .post_mcp(
            Some(&format!("reader:{READER_KEY}")),
            None,
            None,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
    assert_eq!(notif.status(), StatusCode::ACCEPTED);

    // GET /mcp -> 405, DELETE /mcp -> 204
    let get_resp = fx
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mcp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::METHOD_NOT_ALLOWED);

    let del_resp = fx
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/mcp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn mcp_http_reader_scope_and_write_denial() {
    let fx = Fixture::new();
    let cred = format!("reader:{READER_KEY}");

    // initialize
    let init_resp = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "test-client", "version": "1.0"}
                }
            }),
        )
        .await;
    assert_eq!(init_resp.status(), StatusCode::OK);
    let init_json = read_json(init_resp).await;
    assert_eq!(init_json["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init_json["result"]["serverInfo"]["name"], "knowledgeos-mcp");

    // tools/list for reader exposes only 4 read-only tools
    let list_resp = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        )
        .await;
    let list_json = read_json(list_resp).await;
    let names: Vec<&str> = list_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["search", "fetch", "list_tree", "list_trash"]);

    // search Korean query returns only scoped team/notes, never team/private
    let search_resp = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "search",
                    "arguments": { "query": "한글검색타겟" }
                }
            }),
        )
        .await;
    let search_json = read_json(search_resp).await;
    assert_eq!(search_json["result"]["isError"], false);
    let results = search_json["result"]["structuredContent"]["results"]
        .as_array()
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["path"], "team/notes/아키텍처.md");
    assert!(!search_json.to_string().contains("절대노출금지비밀"));

    // fetch allowed note returns content, hash, and metadata
    let fetch_resp = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "fetch",
                    "arguments": { "path": "team/notes/아키텍처.md" }
                }
            }),
        )
        .await;
    let fetch_json = read_json(fetch_resp).await;
    assert_eq!(fetch_json["result"]["isError"], false);
    let sc = &fetch_json["result"]["structuredContent"];
    assert!(sc["content"].as_str().unwrap().contains("단일 Axum 백엔드"));
    assert!(sc["hash"].as_str().unwrap().starts_with("sha256:"));
    assert_eq!(sc["metadata"]["backlinks"].as_array().unwrap().len(), 1);

    // fetch out-of-scope private note is denied without leaking body
    let denied_fetch = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "fetch",
                    "arguments": { "path": "team/private/기밀.md" }
                }
            }),
        )
        .await;
    let denied_json = read_json(denied_fetch).await;
    assert_eq!(denied_json["result"]["isError"], true);
    assert_eq!(
        denied_json["result"]["structuredContent"]["error"],
        "access_denied"
    );
    assert!(!denied_json.to_string().contains("절대노출금지비밀"));

    // reader calling write tool directly is denied
    let denied_write = fx
        .post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "create_note",
                    "arguments": {
                        "path": "team/notes/금지.md",
                        "content": "# 금지\n"
                    }
                }
            }),
        )
        .await;
    let denied_write_json = read_json(denied_write).await;
    assert_eq!(denied_write_json["result"]["isError"], true);
    assert_eq!(
        denied_write_json["result"]["structuredContent"]["error"],
        "access_denied"
    );
    assert!(!fx.vault.path().join("team/notes/금지.md").exists());
}

#[tokio::test]
async fn mcp_http_editor_full_read_write_occ_move_and_trash_flow() {
    let fx = Fixture::new();
    let cred = format!("editor:{EDITOR_KEY}");

    // tools/list for editor exposes all 10 tools
    let list_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .await,
    )
    .await;
    assert_eq!(list_json["result"]["tools"].as_array().unwrap().len(), 10);

    // 1. create_directory
    let dir_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "create_directory",
                    "arguments": { "path": "team/notes/MCP 정리" }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(dir_json["result"]["isError"], false);

    // 2. create_note
    let create_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "create_note",
                    "arguments": {
                        "path": "team/notes/MCP 정리/새 노트.md",
                        "content": "# 새 노트\n\n초기본문토큰\n"
                    }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(create_json["result"]["isError"], false);
    let initial_hash = create_json["result"]["structuredContent"]["hash"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3. update_note with wrong base_hash -> write_conflict, disk preserved
    let conflict_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "update_note",
                    "arguments": {
                        "path": "team/notes/MCP 정리/새 노트.md",
                        "content": "# 덮어쓰기 시도\n",
                        "base_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                    }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(conflict_json["result"]["isError"], true);
    assert_eq!(
        conflict_json["result"]["structuredContent"]["error"],
        "write_conflict"
    );
    assert_eq!(
        fs::read_to_string(fx.vault.path().join("team/notes/MCP 정리/새 노트.md")).unwrap(),
        "# 새 노트\n\n초기본문토큰\n"
    );

    // 4. update_note with exact base_hash -> succeeds and updates search index
    let update_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "update_note",
                    "arguments": {
                        "path": "team/notes/MCP 정리/새 노트.md",
                        "content": "# 새 노트\n\n수정완료토큰 [[아키텍처]]\n",
                        "base_hash": initial_hash
                    }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(update_json["result"]["isError"], false);
    assert_ne!(
        update_json["result"]["structuredContent"]["hash"]
            .as_str()
            .unwrap(),
        initial_hash
    );

    let search_updated = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "search",
                    "arguments": { "query": "수정완료토큰" }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(
        search_updated["result"]["structuredContent"]["results"][0]["path"],
        "team/notes/MCP 정리/새 노트.md"
    );

    // 5. move_entry rewrites links inside scope
    let move_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {
                    "name": "move_entry",
                    "arguments": {
                        "from": "team/notes/아키텍처.md",
                        "to": "team/notes/MCP 정리/시스템 아키텍처.md"
                    }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(move_json["result"]["isError"], false);
    assert_ne!(
        move_json["result"]["structuredContent"]["updated_links"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // 6. trash_note -> list_trash -> restore_trash
    let trash_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {
                    "name": "trash_note",
                    "arguments": { "path": "team/notes/MCP 정리/새 노트.md" }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(trash_json["result"]["isError"], false);
    let trashed_path = trash_json["result"]["structuredContent"]["trashed_path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        !fx.vault
            .path()
            .join("team/notes/MCP 정리/새 노트.md")
            .exists()
    );

    let list_trash_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": {
                    "name": "list_trash",
                    "arguments": {}
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(
        list_trash_json["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let restore_json = read_json(
        fx.post_mcp(
            Some(&cred),
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "restore_trash",
                    "arguments": { "trashed_path": trashed_path }
                }
            }),
        )
        .await,
    )
    .await;
    assert_eq!(restore_json["result"]["isError"], false);
    assert!(
        fx.vault
            .path()
            .join("team/notes/MCP 정리/새 노트.md")
            .exists()
    );
}

#[tokio::test]
async fn mcp_stdio_io_and_binary_subprocess_keep_stdout_clean_jsonrpc() {
    let fx = Fixture::new();
    let state = AppState::initialize(fx.config.clone()).unwrap();
    let access = WebAccess::new(
        "local-stdio".to_owned(),
        Role::Editor,
        Some(CanonicalPath::parse("team/notes").unwrap()),
    );

    // 1. In-memory stdio stream test
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-03-26\"}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"list_tree\",\"arguments\":{\"path\":\"team/notes\"}}}\n"
    );
    let mut output = Vec::new();
    mcp::stdio::run_stdio_io(
        &state,
        &access,
        BufReader::new(input.as_bytes()),
        &mut output,
    )
    .await
    .unwrap();
    let out_str = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = out_str.lines().collect();
    assert_eq!(lines.len(), 2, "notification must not emit a response line");
    let first: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(first["result"]["protocolVersion"], "2025-03-26");
    let second: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(second["result"]["isError"], false);

    // 2. Real binary subprocess `knowledgeos-backend mcp-stdio` E2E test
    let bin = env!("CARGO_BIN_EXE_knowledgeos-backend");
    let state_dir = TempDir::new().unwrap();
    let mut child = Command::new(bin)
        .args(["mcp-stdio", "--role", "editor", "--root", "team/notes"])
        .env("KNOWLEDGEOS_KNOWLEDGE_ROOT", fx.vault.path())
        .env("KNOWLEDGEOS_STATE_ROOT", state_dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn knowledgeos-backend mcp-stdio");

    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "create_note",
                    "arguments": {
                        "path": "team/notes/stdio-노트.md",
                        "content": "# stdio 노트\n\n로컬 에이전트 작성\n"
                    }
                }
            })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "fetch",
                    "arguments": { "path": "team/notes/stdio-노트.md", "include_metadata": false }
                }
            })
        )
        .unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "mcp-stdio exited with {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout_text = String::from_utf8(output.stdout).unwrap();
    let resp_lines: Vec<&str> = stdout_text.lines().collect();
    assert_eq!(
        resp_lines.len(),
        3,
        "stdout must contain only JSON-RPC responses without tracing logs: {stdout_text}"
    );
    let r1: Value = serde_json::from_str(resp_lines[0]).unwrap();
    let r2: Value = serde_json::from_str(resp_lines[1]).unwrap();
    let r3: Value = serde_json::from_str(resp_lines[2]).unwrap();
    assert_eq!(r1["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r2["result"]["isError"], false);
    assert_eq!(r3["result"]["isError"], false);
    assert!(
        r3["result"]["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("로컬 에이전트 작성")
    );
}

#[tokio::test]
async fn mcp_http_handoff_shared_by_separate_agent_accounts() {
    async fn call(fx: &Fixture, bearer: &str, name: &str, arguments: Value) -> Value {
        let response = fx
            .post_mcp(
                Some(bearer),
                None,
                None,
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }),
            )
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        read_json(response).await["result"].clone()
    }

    let fx = Fixture::new();
    let codex = format!("editor:{EDITOR_KEY}");
    let antigravity = format!("antigravity:{ANTIGRAVITY_KEY}");
    let path = "team/notes/project-handoff.md";
    let first = "# MCP 인계\n\nhandovercheck 다음 작업은 테스트 검증\n";
    let second = "# MCP 인계\n\n검증 완료. 다음 작업은 결과 리뷰.\n";

    let created = call(
        &fx,
        &codex,
        "create_note",
        json!({"path": path, "content": first}),
    )
    .await;
    assert_eq!(created["isError"], false);
    let found = call(
        &fx,
        &antigravity,
        "search",
        json!({"query": "handovercheck", "path_prefix": "team/notes", "limit": 5}),
    )
    .await;
    assert_eq!(found["structuredContent"]["results"][0]["path"], path);

    let fetched = call(&fx, &antigravity, "fetch", json!({"path": path})).await;
    assert_eq!(fetched["structuredContent"]["content"], first);
    let base_hash = &fetched["structuredContent"]["hash"];
    let updated = call(
        &fx,
        &antigravity,
        "update_note",
        json!({"path": path, "base_hash": base_hash, "content": second}),
    )
    .await;
    assert_eq!(updated["isError"], false);

    let stale = call(
        &fx,
        &codex,
        "update_note",
        json!({"path": path, "base_hash": base_hash, "content": first}),
    )
    .await;
    assert_eq!(stale["structuredContent"]["error"], "write_conflict");
    let resumed = call(&fx, &codex, "fetch", json!({"path": path})).await;
    assert_eq!(resumed["structuredContent"]["content"], second);
}
