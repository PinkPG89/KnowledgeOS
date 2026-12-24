use std::fs;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use knowledgeos_backend::{build_router, config::AppConfig};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

#[path = "support/web.rs"]
mod web;

const READER_KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EDITOR_KEY: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ORIGIN: &str = "https://knowledge.test";
const DOC: &str = "/api/files/team/notes/guide.md";

struct Fixture {
    vault: TempDir,
    app: Router,
}

impl Fixture {
    fn new() -> Self {
        let vault = TempDir::new().unwrap();
        for path in ["team/notes", "team/notes-other", "team/private"] {
            fs::create_dir_all(vault.path().join(path)).unwrap();
        }
        fs::write(
            vault.path().join("team/notes/guide.md"),
            "# 공동 문서\n검색검증",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes-other/private.md"),
            "# 검색검증 비공개",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/secret.md"),
            "# 검색검증 비밀",
        )
        .unwrap();
        let mut config = AppConfig::for_test(vault.path());
        ORIGIN.clone_into(&mut config.trusted_origin);
        config.web_accounts = web::accounts(&[
            ("reader", "reader", "team/notes", READER_KEY),
            ("editor", "editor", "team/notes", EDITOR_KEY),
        ]);
        let app = build_router(config).unwrap();
        Self { vault, app }
    }

    async fn request(
        &self,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: &Value,
    ) -> Response {
        self.send(method, uri, cookie, body, ORIGIN, None).await
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        cookie: Option<&str>,
        body: &Value,
        origin: &str,
        account: Option<&str>,
    ) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        if let Some(account) = account {
            request = request.header("x-knowledgeos-account", account);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        response
    }
}

async fn payload(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn rejects_anonymous_requests_and_enforces_reader_scope_before_tree_search_and_writes() {
    let fixture = Fixture::new();
    let search = "/api/search?q=%EA%B2%80%EC%83%89%EA%B2%80%EC%A6%9D";
    for (method, uri) in [
        ("GET", DOC),
        ("GET", "/api/tree"),
        ("GET", search),
        ("POST", "/api/files"),
        ("PUT", DOC),
    ] {
        assert_eq!(
            fixture
                .request(method, uri, None, &Value::Null)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }

    let reader = web::login(&fixture.app, ORIGIN, "reader", READER_KEY).await;
    assert!(reader.starts_with("__Host-knowledgeos-web="));
    let session = payload(
        fixture
            .request("GET", "/api/web/session", Some(&reader), &Value::Null)
            .await,
    )
    .await;
    assert_eq!(
        session,
        json!({"id":"reader", "role":"reader", "root":"team/notes", "platform_role":"user"})
    );
    let tree = payload(
        fixture
            .request("GET", "/api/tree", Some(&reader), &Value::Null)
            .await,
    )
    .await;
    assert_eq!(tree["entries"].as_array().unwrap().len(), 1);
    assert_eq!(tree["entries"][0]["path"], "team");
    let tree = payload(
        fixture
            .request("GET", "/api/tree?path=team", Some(&reader), &Value::Null)
            .await,
    )
    .await;
    assert_eq!(tree["entries"].as_array().unwrap().len(), 1);
    assert_eq!(tree["entries"][0]["path"], "team/notes");
    let listing = payload(
        fixture
            .request(
                "GET",
                "/api/tree?path=team%2Fnotes",
                Some(&reader),
                &Value::Null,
            )
            .await,
    )
    .await;
    assert_eq!(listing["entries"][0]["path"], "team/notes/guide.md");
    let document = payload(
        fixture
            .request("GET", DOC, Some(&reader), &Value::Null)
            .await,
    )
    .await;
    assert_eq!(document["content"], "# 공동 문서\n검색검증");
    for suffix in ["&limit=1", "&path_prefix=team", "&path_prefix=team%2Fnotes"] {
        let found = payload(
            fixture
                .request(
                    "GET",
                    &format!("{search}{suffix}"),
                    Some(&reader),
                    &Value::Null,
                )
                .await,
        )
        .await;
        assert_eq!(found["results"].as_array().unwrap().len(), 1);
        assert_eq!(found["results"][0]["path"], "team/notes/guide.md");
    }
    let denied_search = format!("{search}&path_prefix=team%2Fnotes-other");
    for (method, uri) in [
        ("GET", "/api/files/team/notes-other/private.md"),
        ("GET", "/api/files/team/notes%2Dother/private.md"),
        ("GET", "/api/tree?path=team%2Fnotes-other"),
        ("GET", &denied_search),
        ("POST", "/api/files"),
        ("PUT", DOC),
    ] {
        assert_eq!(
            fixture
                .request(method, uri, Some(&reader), &Value::Null)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn rejects_wrong_credentials_foreign_origin_and_stale_tab_account() {
    let fixture = Fixture::new();
    let wrong_attempt = json!({"id":"reader", "token":EDITOR_KEY});
    assert_eq!(
        fixture
            .request("POST", "/api/web/session", None, &wrong_attempt)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fixture
            .send(
                "POST",
                "/api/web/session",
                None,
                &json!({ "id":"editor", "token":EDITOR_KEY }),
                "https://elsewhere.test",
                None
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let editor = web::login(&fixture.app, ORIGIN, "editor", EDITOR_KEY).await;
    let document = payload(
        fixture
            .request("GET", DOC, Some(&editor), &Value::Null)
            .await,
    )
    .await;
    let update = json!({ "base_hash":document["hash"], "content":"# 내 초안" });
    assert_eq!(
        fixture
            .send(
                "PUT",
                DOC,
                Some(&editor),
                &update,
                "https://elsewhere.test",
                None
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture
            .send("PUT", DOC, Some(&editor), &update, "null", None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture
            .send(
                "GET",
                DOC,
                Some(&editor),
                &Value::Null,
                ORIGIN,
                Some("reader")
            )
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let path = fixture.vault.path().join("team/notes/guide.md");
    assert_eq!(fs::read_to_string(&path).unwrap(), "# 공동 문서\n검색검증");
}

#[tokio::test]
async fn editor_can_save_and_create_within_scope_and_logout_revokes_session() {
    let fixture = Fixture::new();
    let editor = web::login(&fixture.app, ORIGIN, "editor", EDITOR_KEY).await;
    let document = payload(
        fixture
            .request("GET", DOC, Some(&editor), &Value::Null)
            .await,
    )
    .await;
    let update = json!({ "base_hash":document["hash"], "content":"# 내 초안" });
    for path in ["team/notes-other/unapproved.md", "team/unapproved.md"] {
        assert_eq!(
            fixture
                .request(
                    "POST",
                    "/api/files",
                    Some(&editor),
                    &json!({ "path":path, "content":"forbidden" })
                )
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert!(!fixture.vault.path().join(path).exists());
    }
    let path = fixture.vault.path().join("team/notes/guide.md");
    assert_eq!(fs::read_to_string(&path).unwrap(), "# 공동 문서\n검색검증");
    fs::write(&path, "# 디스크 외부 변경").unwrap();
    let conflict = fixture.request("PUT", DOC, Some(&editor), &update).await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert_eq!(payload(conflict).await["error"]["code"], "write_conflict");
    assert_eq!(fs::read_to_string(&path).unwrap(), "# 디스크 외부 변경");
    let latest = payload(
        fixture
            .request("GET", DOC, Some(&editor), &Value::Null)
            .await,
    )
    .await;
    assert_eq!(
        fixture
            .request(
                "PUT",
                DOC,
                Some(&editor),
                &json!({ "base_hash":latest["hash"], "content":"# 편집 완료" })
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "# 편집 완료");
    assert_eq!(
        fixture
            .request(
                "POST",
                "/api/files",
                Some(&editor),
                &json!({ "path":"team/notes/new.md", "content":"created" })
            )
            .await
            .status(),
        StatusCode::CREATED
    );
    let logout = fixture
        .request("DELETE", "/api/web/session", Some(&editor), &Value::Null)
        .await;
    assert_eq!(logout.status(), StatusCode::NO_CONTENT);
    assert!(
        logout.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        fixture
            .request("GET", DOC, Some(&editor), &Value::Null)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn missing_account_configuration_keeps_web_closed() {
    let vault = TempDir::new().unwrap();
    let (configured, cookie) = web::editor_router(AppConfig::for_test(vault.path())).await;
    let closed = build_router(AppConfig::for_test(vault.path())).unwrap();
    for (app, expected) in [
        (configured, StatusCode::OK),
        (closed, StatusCode::UNAUTHORIZED),
    ] {
        let response = app
            .oneshot(
                Request::get("/api/tree")
                    .header(header::COOKIE, &cookie)
                    .header(header::ORIGIN, web::ORIGIN)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
}
