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
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tower::ServiceExt;

#[allow(dead_code)]
#[path = "support/web.rs"]
mod web;

const READER_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const ORIGIN: &str = "https://knowledge.test";

struct Fixture {
    _vault: TempDir,
    app: Router,
    png_bytes: Vec<u8>,
    pdf_bytes: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let vault = TempDir::new().unwrap();
        for dir in [
            "team/notes/a",
            "team/notes/b",
            "team/notes/_attachments",
            "team/private/_attachments",
        ] {
            fs::create_dir_all(vault.path().join(dir)).unwrap();
        }

        let png_bytes = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE,
        ];
        let pdf_bytes = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n".to_vec();

        fs::write(
            vault.path().join("team/notes/회의 메모.md"),
            "---\ntitle: 회의 메모\ntags: [mac, links]\n---\n\n# 회의 메모\n\n## 핵심 안건\n\n- 상대 링크: [공통 A](./a/공통%20노트.md#개요)\n- 동명 위키: [[공통 노트#상세|공통 보기]]\n- 경로 지정 위키: [[b/공통 노트]]\n- 자체 앵커: [[#핵심 안건]]\n- 이미지 임베드: ![[설계 도표.png]]\n- PDF 임베드: ![[사양 문서.pdf]]\n- 비공개 링크: [비밀](../private/비밀.md)\n- 비공개 첨부: ![[비밀 도표.png]]\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/a/공통 노트.md"),
            "# 공통 노트 A\n\n## 개요\n\n[[회의 메모#핵심 안건]]\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/b/공통 노트.md"),
            "# 공통 노트 B\n\n## 상세\n\n[회의 메모로](../회의%20메모.md)\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/비밀.md"),
            "# 비밀\n\n[[회의 메모]]\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/공통 노트.md"),
            "# 비공개 동명 노트\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/_attachments/설계 도표.png"),
            &png_bytes,
        )
        .unwrap();
        fs::write(
            vault.path().join("team/notes/_attachments/사양 문서.pdf"),
            &pdf_bytes,
        )
        .unwrap();
        fs::write(
            vault.path().join("team/private/_attachments/비밀 도표.png"),
            &png_bytes,
        )
        .unwrap();

        let mut config = AppConfig::for_test(vault.path());
        ORIGIN.clone_into(&mut config.trusted_origin);
        config.web_accounts = web::accounts(&[("reader", "reader", "team/notes", READER_KEY)]);
        let app = build_router(config).unwrap();
        Self {
            _vault: vault,
            app,
            png_bytes,
            pdf_bytes,
        }
    }

    async fn get(&self, uri: &str, cookie: Option<&str>) -> Response {
        let mut req = Request::builder().method("GET").uri(uri);
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        let response = self
            .app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        response
    }
}

fn encode_segments(path: &str) -> String {
    path.split('/')
        .map(|segment| utf8_percent_encode(segment, NON_ALPHANUMERIC).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

async fn body_bytes(response: Response) -> Vec<u8> {
    response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec()
}

#[tokio::test]
async fn metadata_resolves_links_ambiguous_notes_and_scoped_backlinks() {
    let fixture = Fixture::new();
    let meta_uri = format!(
        "/api/metadata/{}",
        encode_segments("team/notes/회의 메모.md")
    );
    assert_eq!(
        fixture.get(&meta_uri, None).await.status(),
        StatusCode::UNAUTHORIZED
    );

    let cookie = web::login(&fixture.app, ORIGIN, "reader", READER_KEY).await;
    let meta_resp = fixture.get(&meta_uri, Some(&cookie)).await;
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let meta: Value = serde_json::from_slice(&body_bytes(meta_resp).await).unwrap();
    assert_eq!(meta["path"], "team/notes/회의 메모.md");
    assert_eq!(meta["title"], "회의 메모");
    assert_eq!(meta["headings"][1]["text"], "핵심 안건");

    let links = meta["links"].as_array().unwrap();
    let find_link = |raw: &str| links.iter().find(|item| item["raw"] == raw).unwrap();

    let relative = find_link("[공통 A](./a/공통%20노트.md#개요)");
    assert_eq!(relative["status"], "resolved");
    assert_eq!(relative["anchor"], "개요");
    assert_eq!(relative["candidates"][0], "team/notes/a/공통 노트.md");

    let ambiguous = find_link("[[공통 노트#상세|공통 보기]]");
    assert_eq!(ambiguous["status"], "ambiguous");
    assert_eq!(ambiguous["anchor"], "상세");
    assert_eq!(ambiguous["label"], "공통 보기");
    assert_eq!(
        ambiguous["candidates"],
        serde_json::json!(["team/notes/a/공통 노트.md", "team/notes/b/공통 노트.md"])
    );

    let disambiguated = find_link("[[b/공통 노트]]");
    assert_eq!(disambiguated["status"], "resolved");
    assert_eq!(disambiguated["candidates"][0], "team/notes/b/공통 노트.md");

    let self_anchor = find_link("[[#핵심 안건]]");
    assert_eq!(self_anchor["status"], "resolved");
    assert_eq!(self_anchor["candidates"][0], "team/notes/회의 메모.md");
    assert_eq!(self_anchor["anchor"], "핵심 안건");

    let png_link = find_link("![[설계 도표.png]]");
    assert_eq!(png_link["target_kind"], "attachment");
    assert_eq!(png_link["status"], "resolved");
    assert_eq!(
        png_link["candidates"][0],
        "team/notes/_attachments/설계 도표.png"
    );

    let pdf_link = find_link("![[사양 문서.pdf]]");
    assert_eq!(pdf_link["target_kind"], "attachment");
    assert_eq!(pdf_link["status"], "resolved");
    assert_eq!(
        pdf_link["candidates"][0],
        "team/notes/_attachments/사양 문서.pdf"
    );

    assert_eq!(
        find_link("[비밀](../private/비밀.md)")["status"],
        "unresolved"
    );
    assert_eq!(find_link("![[비밀 도표.png]]")["status"], "unresolved");

    let backlinks = meta["backlinks"].as_array().unwrap();
    let backlink_paths: Vec<&str> = backlinks
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        backlink_paths,
        vec!["team/notes/a/공통 노트.md", "team/notes/b/공통 노트.md"]
    );

    let private_meta = format!("/api/metadata/{}", encode_segments("team/private/비밀.md"));
    assert_eq!(
        fixture.get(&private_meta, Some(&cookie)).await.status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn attachments_enforce_auth_scope_and_preserve_exact_bytes() {
    let fixture = Fixture::new();
    let png_uri = format!(
        "/api/attachments/{}",
        encode_segments("team/notes/_attachments/설계 도표.png")
    );
    let pdf_uri = format!(
        "/api/attachments/{}",
        encode_segments("team/notes/_attachments/사양 문서.pdf")
    );

    for uri in [&png_uri, &pdf_uri] {
        assert_eq!(
            fixture.get(uri, None).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }

    let cookie = web::login(&fixture.app, ORIGIN, "reader", READER_KEY).await;

    let png_resp = fixture.get(&png_uri, Some(&cookie)).await;
    assert_eq!(png_resp.status(), StatusCode::OK);
    assert_eq!(png_resp.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        png_resp.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
    let expected_png_hash = format!("sha256:{}", hex::encode(Sha256::digest(&fixture.png_bytes)));
    assert_eq!(
        png_resp.headers()["x-content-sha256"],
        expected_png_hash.as_str()
    );
    assert_eq!(body_bytes(png_resp).await, fixture.png_bytes);

    let pdf_resp = fixture.get(&pdf_uri, Some(&cookie)).await;
    assert_eq!(pdf_resp.status(), StatusCode::OK);
    assert_eq!(pdf_resp.headers()[header::CONTENT_TYPE], "application/pdf");
    assert_eq!(body_bytes(pdf_resp).await, fixture.pdf_bytes);

    let private_png = format!(
        "/api/attachments/{}",
        encode_segments("team/private/_attachments/비밀 도표.png")
    );
    let unsupported_ext = format!(
        "/api/attachments/{}",
        encode_segments("team/notes/회의 메모.md")
    );
    assert_eq!(
        fixture.get(&private_png, Some(&cookie)).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture.get(&unsupported_ext, Some(&cookie)).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
