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

const READER_KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EDITOR_KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ORIGIN: &str = "https://knowledge.test";

struct Fixture {
    vault: TempDir,
    app: Router,
}

impl Fixture {
    fn new() -> Self {
        let vault = TempDir::new().unwrap();
        for dir in ["team/notes", "team/notes/기존폴더", "team/private"] {
            fs::create_dir_all(vault.path().join(dir)).unwrap();
        }
        fs::write(
            vault.path().join("team/notes/기존폴더/원본 메모.md"),
            "# 원본 메모\n\n## 핵심\n\n유니크키워드복원\n\n[인덱스로](../인덱스.md)\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/인덱스.md"),
            "# 인덱스\n\n- 상대: [원본](./기존폴더/원본%20메모.md#핵심)\n- 위키: [[원본 메모#핵심|원본 보기]]\n- 경로위키: [[기존폴더/원본 메모]]\n- 코드예외: `[[원본 메모]]`\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/비밀.md"),
            "# 비밀\n\n[[원본 메모]]\n",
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

fn encode_segments(path: &str) -> String {
    path.split('/')
        .map(|segment| utf8_percent_encode(segment, NON_ALPHANUMERIC).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

async fn json_body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn create_directory_and_move_rewrites_scoped_links_only() {
    let fixture = Fixture::new();
    let reader = web::login(&fixture.app, ORIGIN, "reader", READER_KEY).await;
    let editor = web::login(&fixture.app, ORIGIN, "editor", EDITOR_KEY).await;

    assert_eq!(
        fixture
            .send(
                "POST",
                "/api/directories",
                &reader,
                Some(json!({ "path": "team/notes/보관함" }))
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture
            .send(
                "POST",
                "/api/directories",
                &editor,
                Some(json!({ "path": "team/private/금지" }))
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let created_dir = fixture
        .send(
            "POST",
            "/api/directories",
            &editor,
            Some(json!({ "path": "team/notes/보관함" })),
        )
        .await;
    assert_eq!(created_dir.status(), StatusCode::CREATED);
    assert!(fixture.vault.path().join("team/notes/보관함").is_dir());

    let move_resp = fixture
        .send(
            "POST",
            "/api/move",
            &editor,
            Some(json!({
                "from": "team/notes/기존폴더/원본 메모.md",
                "to": "team/notes/보관함/정리된 메모.md"
            })),
        )
        .await;
    assert_eq!(move_resp.status(), StatusCode::OK);
    let move_json = json_body(move_resp).await;
    assert_eq!(move_json["kind"], "file");
    assert_eq!(
        move_json["updated_links"][0]["path"],
        "team/notes/인덱스.md"
    );
    assert_eq!(move_json["updated_links"][0]["rewrites"], 3);

    let updated_index =
        fs::read_to_string(fixture.vault.path().join("team/notes/인덱스.md")).unwrap();
    assert!(updated_index.contains("[원본](./보관함/정리된%20메모.md#핵심)"));
    assert!(updated_index.contains("[[정리된 메모#핵심|원본 보기]]"));
    assert!(updated_index.contains("[[team/notes/보관함/정리된 메모]]"));
    assert!(updated_index.contains("`[[원본 메모]]`"));

    let private_text =
        fs::read_to_string(fixture.vault.path().join("team/private/비밀.md")).unwrap();
    assert!(private_text.contains("[[원본 메모]]"));

    // Rename directory and verify relative link updates as well.
    let dir_move = fixture
        .send(
            "POST",
            "/api/move",
            &editor,
            Some(json!({
                "from": "team/notes/보관함",
                "to": "team/notes/아카이브"
            })),
        )
        .await;
    assert_eq!(dir_move.status(), StatusCode::OK);
    let after_dir_move =
        fs::read_to_string(fixture.vault.path().join("team/notes/인덱스.md")).unwrap();
    assert!(after_dir_move.contains("[원본](./아카이브/정리된%20메모.md#핵심)"));
    assert!(after_dir_move.contains("[[team/notes/아카이브/정리된 메모]]"));
}

#[tokio::test]
async fn trash_removes_from_search_and_restore_recovers_note() {
    let fixture = Fixture::new();
    let editor = web::login(&fixture.app, ORIGIN, "editor", EDITOR_KEY).await;

    let del_uri = format!(
        "/api/files/{}",
        encode_segments("team/notes/기존폴더/원본 메모.md")
    );
    let trash_resp = fixture.send("DELETE", &del_uri, &editor, None).await;
    assert_eq!(trash_resp.status(), StatusCode::OK);
    let trash_json = json_body(trash_resp).await;
    let trashed_path = trash_json["trashed_path"].as_str().unwrap().to_owned();
    assert!(trashed_path.starts_with("_trash/"));
    assert!(
        !fixture
            .vault
            .path()
            .join("team/notes/기존폴더/원본 메모.md")
            .exists()
    );

    let search_uri = format!("/api/search?q={}", encode_segments("유니크키워드복원"));
    let while_trashed = json_body(fixture.send("GET", &search_uri, &editor, None).await).await;
    assert_eq!(while_trashed["results"].as_array().unwrap().len(), 0);

    let list_trash = json_body(fixture.send("GET", "/api/trash", &editor, None).await).await;
    assert_eq!(list_trash["entries"].as_array().unwrap().len(), 1);
    assert_eq!(list_trash["entries"][0]["trashed_path"], trashed_path);

    let restore_resp = fixture
        .send(
            "POST",
            "/api/trash/restore",
            &editor,
            Some(json!({ "trashed_path": trashed_path })),
        )
        .await;
    assert_eq!(restore_resp.status(), StatusCode::OK);
    assert!(
        fixture
            .vault
            .path()
            .join("team/notes/기존폴더/원본 메모.md")
            .is_file()
    );

    let after_restore = json_body(fixture.send("GET", &search_uri, &editor, None).await).await;
    assert_eq!(after_restore["results"].as_array().unwrap().len(), 1);
    assert_eq!(
        after_restore["results"][0]["path"],
        "team/notes/기존폴더/원본 메모.md"
    );
}
