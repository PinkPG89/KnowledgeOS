use std::fs;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use http_body_util::BodyExt;
use knowledgeos_backend::{build_router, config::AppConfig};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

const READER_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const EDITOR_KEY: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const ORIGIN: &str = "https://knowledge.test";

struct Fixture {
    vault: TempDir,
    app: Router,
}

impl Fixture {
    fn new() -> Self {
        let vault = TempDir::new().unwrap();
        for dir in ["team/notes", "team/private"] {
            fs::create_dir_all(vault.path().join(dir)).unwrap();
        }
        fs::write(
            vault.path().join("team/notes/아키텍처 결정.md"),
            "# 아키텍처 결정\n\n단일 Axum 백엔드 근거인용테스트 채택.\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/비공개 근거.md"),
            "# 비공개 근거\n\n근거인용테스트 비밀정보.\n",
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

    async fn send(&self, method: &str, uri: &str, cookie: &str, body: Option<Value>) -> Response {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, ORIGIN);
        let payload = if let Some(json_body) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json_body.to_string())
        } else {
            Body::empty()
        };
        let resp = self
            .app
            .clone()
            .oneshot(req.body(payload).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        resp
    }
}

async fn json_body(response: Response) -> Value {
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

#[tokio::test]
async fn grounded_draft_cites_scoped_sources_only_and_accepted_note_is_searchable() {
    let fixture = Fixture::new();
    let reader = web::login(&fixture.app, ORIGIN, "reader", READER_KEY).await;
    let editor = web::login(&fixture.app, ORIGIN, "editor", EDITOR_KEY).await;

    // 1. Draft generation cites only allowed scope (excludes team/private/비공개 근거.md).
    let draft_resp = fixture
        .send(
            "POST",
            "/api/ai/drafts",
            &editor,
            Some(json!({
                "query": "근거인용테스트",
                "title": "결정 정리 초안"
            })),
        )
        .await;
    assert_eq!(draft_resp.status(), StatusCode::OK);
    let draft = json_body(draft_resp).await;
    let citations = draft["citations"].as_array().unwrap();
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0]["path"], "team/notes/아키텍처 결정.md");
    assert!(
        citations[0]["hash"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    let markdown = draft["draft_markdown"].as_str().unwrap();
    assert!(markdown.contains("team/notes/아키텍처 결정.md"));
    assert!(!markdown.contains("비공개"));

    // 2. Reader cannot accept a draft into the vault.
    assert_eq!(
        fixture
            .send(
                "POST",
                "/api/ai/drafts/accept",
                &reader,
                Some(json!({
                    "path": "team/notes/채택 불가.md",
                    "content": markdown,
                    "citations": ["team/notes/아키텍처 결정.md"]
                }))
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // 3. Editor cannot cite out-of-scope document when accepting.
    assert_eq!(
        fixture
            .send(
                "POST",
                "/api/ai/drafts/accept",
                &editor,
                Some(json!({
                    "path": "team/notes/금지 인용.md",
                    "content": markdown,
                    "citations": ["team/private/비공개 근거.md"]
                }))
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // 4. Editor accepts edited draft -> persisted on disk and immediately searchable.
    let accepted_content = format!("{markdown}\n최종채택결정토큰\n");
    let accept_resp = fixture
        .send(
            "POST",
            "/api/ai/drafts/accept",
            &editor,
            Some(json!({
                "path": "team/notes/채택된 결정.md",
                "content": accepted_content,
                "citations": ["team/notes/아키텍처 결정.md"]
            })),
        )
        .await;
    assert_eq!(accept_resp.status(), StatusCode::CREATED);
    assert!(
        fixture
            .vault
            .path()
            .join("team/notes/채택된 결정.md")
            .is_file()
    );

    let query_encoded = utf8_percent_encode("최종채택결정토큰", NON_ALPHANUMERIC).to_string();
    let search_resp = fixture
        .send(
            "GET",
            &format!("/api/search?q={query_encoded}"),
            &editor,
            None,
        )
        .await;
    assert_eq!(search_resp.status(), StatusCode::OK);
    let search_json = json_body(search_resp).await;
    assert_eq!(search_json["results"].as_array().unwrap().len(), 1);
    assert_eq!(
        search_json["results"][0]["path"],
        "team/notes/채택된 결정.md"
    );
}
