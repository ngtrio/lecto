use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, RANGE,
    SET_COOKIE,
};
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use lecto_backend::build_router;
use lecto_backend::config::AppConfig;
use lecto_backend::db::init_db;
use lecto_backend::entities::{ai_configs, books, chapter_translations};
use lecto_backend::epub::{extract_blocks_from_html, TranslatableBlock};
use lecto_backend::llm::{BisectionOptions, FakeLlmAdapter, FakeLlmBehavior};
use lecto_backend::state::AppState;
use lecto_backend::storage::{BlobKind, MemoryStore};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
use serde_json::{json, Value};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

#[test]
fn golden_block_extraction_matches_all_fixtures() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures_dir = manifest_dir
        .parent()
        .expect("workspace root")
        .join("fixtures")
        .join("block-extraction-golden");

    let mut xhtml_files: Vec<PathBuf> = std::fs::read_dir(&fixtures_dir)
        .expect("read fixtures/block-extraction-golden")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("xhtml"))
        .collect();
    xhtml_files.sort();
    assert!(
        xhtml_files.len() >= 3,
        "expected at least 3 golden xhtml fixtures"
    );

    for xhtml_path in xhtml_files {
        let stem = xhtml_path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("stem");
        let expected_path = fixtures_dir.join(format!("{stem}.expected.json"));
        let html = std::fs::read_to_string(&xhtml_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", xhtml_path.display()));
        let expected_raw = std::fs::read_to_string(&expected_path)
            .unwrap_or_else(|e| panic!("read {}: {e}", expected_path.display()));
        let expected: Vec<TranslatableBlock> = serde_json::from_str(&expected_raw)
            .unwrap_or_else(|e| panic!("parse {}: {e}", expected_path.display()));

        let actual = extract_blocks_from_html(&html);
        assert_eq!(
            actual, expected,
            "golden mismatch for fixture {}",
            xhtml_path.display()
        );
    }
}

fn build_multi_chapter_epub(
    title: &str,
    author: &str,
    opf_lang: &str,
    chapters: &[(&str, &str, &[&str])],
) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

        zip.start_file("mimetype", opts).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();

        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
              <rootfiles>
                <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
              </rootfiles>
            </container>"#,
        )
        .unwrap();

        let mut manifest_items = String::from(
            r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
               <item id="cover-page" href="cover.xhtml" media-type="application/xhtml+xml"/>"#,
        );
        let mut spine_items = String::from(r#"<itemref idref="cover-page"/>"#);
        let mut nav_items = String::from(r#"<li><a href="cover.xhtml">Cover</a></li>"#);

        for (idx, (href, ch_title, _)) in chapters.iter().enumerate() {
            let id = format!("ch{}", idx + 1);
            manifest_items.push_str(&format!(
                "\n<item id=\"{id}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>"
            ));
            spine_items.push_str(&format!("\n<itemref idref=\"{id}\"/>"));
            nav_items.push_str(&format!("\n<li><a href=\"{href}\">{ch_title}</a></li>"));
        }

        let opf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <package xmlns="http://www.idpf.org/2007/opf" version="3.0">
              <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                <dc:title>{title}</dc:title>
                <dc:creator>{author}</dc:creator>
                <dc:language>{opf_lang}</dc:language>
                <dc:description>Integration test book.</dc:description>
              </metadata>
              <manifest>{manifest_items}</manifest>
              <spine>{spine_items}</spine>
            </package>"#
        );
        zip.start_file("OEBPS/content.opf", opts).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();

        let nav = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
            <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
              <body><nav epub:type="toc"><ol>{nav_items}</ol></nav></body>
            </html>"#
        );
        zip.start_file("OEBPS/nav.xhtml", opts).unwrap();
        zip.write_all(nav.as_bytes()).unwrap();

        zip.start_file("OEBPS/cover.xhtml", opts).unwrap();
        zip.write_all(
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
              <body epub:type="cover"><img src="cover.png" alt="cover"/></body>
            </html>"#,
        )
        .unwrap();

        for (href, ch_title, paragraphs) in chapters {
            let mut body_html = format!("<h1>{ch_title}</h1>\n");
            for p in *paragraphs {
                body_html.push_str(&format!("<p>{p}</p>\n"));
            }
            let xhtml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
                <html xmlns="http://www.w3.org/1999/xhtml">
                  <body>{body_html}</body>
                </html>"#
            );
            zip.start_file(format!("OEBPS/{href}"), opts).unwrap();
            zip.write_all(xhtml.as_bytes()).unwrap();
        }

        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn build_multipart_body(
    boundary: &str,
    field_name: &str,
    filename: &str,
    content_type: &str,
    data: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    write!(
        body,
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
    )
    .unwrap();
    body.extend_from_slice(data);
    write!(body, "\r\n--{boundary}--\r\n").unwrap();
    body
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("invalid json ({e}): {}", String::from_utf8_lossy(&bytes)))
}

async fn read_text(resp: axum::response::Response) -> String {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn extract_session_cookie(resp: &axum::response::Response) -> String {
    resp.headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("lecto_session="))
        .expect("expected lecto_session Set-Cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// Parses raw SSE payload into `(event_name, json_data)` pairs.
fn parse_sse_events(raw: &str) -> Vec<(String, Value)> {
    let mut events = Vec::new();
    let mut event_name = String::from("message");
    let mut data_lines: Vec<&str> = Vec::new();

    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !data_lines.is_empty() {
                let data_str = data_lines.join("\n");
                let val: Value = serde_json::from_str(&data_str)
                    .unwrap_or_else(|_| Value::String(data_str.clone()));
                events.push((event_name.clone(), val));
                data_lines.clear();
            }
            event_name = String::from("message");
        } else if let Some(ev) = line.strip_prefix("event:") {
            event_name = ev.trim().to_string();
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.trim());
        }
    }
    if !data_lines.is_empty() {
        let data_str = data_lines.join("\n");
        let val: Value =
            serde_json::from_str(&data_str).unwrap_or_else(|_| Value::String(data_str));
        events.push((event_name, val));
    }
    events
}

struct TestHarness {
    app: axum::Router,
    state: AppState,
    fake_llm: Arc<FakeLlmAdapter>,
    admin_cookie: String,
    member_cookie: String,
    _tmp: tempfile::TempDir,
}

async fn boot_harness(behavior: FakeLlmBehavior) -> TestHarness {
    let tmp = tempfile::tempdir().unwrap();
    let db = init_db("sqlite::memory:").await.unwrap();
    let storage = Arc::new(MemoryStore::default());
    let config = AppConfig::for_test(tmp.path().to_path_buf(), "sqlite::memory:".to_string());
    let fake_llm = FakeLlmAdapter::with_behavior(behavior);
    let opts = BisectionOptions {
        retry_base_delay_ms: 5,
        ..Default::default()
    };
    let state = AppState::with_llm(db, storage, config, fake_llm.clone(), 2, opts);
    let app = build_router(state.clone());

    // Setup admin
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/setup")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"username":"admin","display_name":"Admin","password":"password123"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let admin_cookie = extract_session_cookie(&resp);

    // Create member
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/users")
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"username":"alice","display_name":"Alice","password":"password123","role":"member"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"username":"alice","password":"password123"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let member_cookie = extract_session_cookie(&resp);

    TestHarness {
        app,
        state,
        fake_llm,
        admin_cookie,
        member_cookie,
        _tmp: tmp,
    }
}

async fn upload_epub(h: &TestHarness, filename: &str, bytes: &[u8]) -> String {
    let boundary = "----LectoMvpBoundary";
    let mp = build_multipart_body(boundary, "files", filename, "application/epub+zip", bytes);
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/books/upload")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(Body::from(mp))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    body["results"][0]["book"]["id"].as_str().unwrap().to_string()
}

async fn configure_global_ai(h: &TestHarness, api_key: &str) {
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/admin/settings/ai")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "base_url": "https://api.example.com/v1",
                        "api_key": api_key,
                        "translate_model": "deepseek-chat",
                        "lookup_model": "gpt-4o-mini",
                        "target_lang": "zh-CN"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn m2_highlights_crud_user_isolation_and_obsidian_markdown_export() {
    let h = boot_harness(FakeLlmBehavior::default()).await;
    let epub = build_multi_chapter_epub(
        "The Glass Meridian",
        "Clara Vance",
        "en",
        &[
            (
                "text/ch01.xhtml",
                "Chapter 1: Opening",
                &["Before dawn broke over Solis Basin, the wind carried mineral salt."],
            ),
            (
                "text/ch02.xhtml",
                "Chapter 2: The Ridge",
                &["Mira aligned the brass meridian lens toward the northern ridge."],
            ),
        ],
    );
    let book_id = upload_epub(&h, "meridian.epub", &epub).await;

    // GET reading state works before any PUT
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/state"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["status"], "unread");

    // Admin creates two highlights (Ch2 first, Ch1 second to test TOC ordering in export)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/highlights"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "spine_href": "text/ch02.xhtml",
                        "cfi": "epubcfi(/6/6!/4/2,/1:0,/1:20)",
                        "block_index": 1,
                        "quoted_text": "Mira aligned the brass meridian lens toward the northern ridge.",
                        "color": "blue",
                        "note": "关键观测仪器"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let h2 = read_json(resp).await;
    assert_eq!(h2["chapter_title"], "Chapter 2: The Ridge"); // auto-resolved from TOC
    let h2_id = h2["id"].as_str().unwrap().to_string();

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/highlights"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "spine_href": "text/ch01.xhtml",
                        "chapter_title": "Chapter 1: Opening",
                        "cfi": "epubcfi(/6/4!/4/2,/1:0,/1:30)",
                        "block_index": 1,
                        "quoted_text": "Before dawn broke over Solis Basin, the wind carried mineral salt.",
                        "prefix_context": "",
                        "suffix_context": "",
                        "color": "yellow",
                        "note": "开篇氛围"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let h1_id = read_json(resp).await["id"].as_str().unwrap().to_string();

    // Member sees 0 highlights and cannot patch/delete admin's highlights
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/highlights"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await.as_array().unwrap().len(), 0);

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/highlights/{h1_id}"))
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"note": "hijack"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Admin updates highlight color & note
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/highlights/{h2_id}"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"color": "green", "note": "更新后的批注"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let patched = read_json(resp).await;
    assert_eq!(patched["color"], "green");
    assert_eq!(patched["note"], "更新后的批注");

    // Color filter works
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/highlights?color=green"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read_json(resp).await.as_array().unwrap().len(), 1);

    // Obsidian Markdown export
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/highlights/export.md"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp
        .headers()
        .get(CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("text/markdown"));
    assert!(resp
        .headers()
        .get(CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("attachment"));
    let md = read_text(resp).await;
    assert!(md.starts_with("---\ntitle: \"The Glass Meridian\"\nauthor: \"Clara Vance\""));
    assert!(md.contains("highlights_count: 2"));
    let c1 = md.find("## Chapter 1: Opening").unwrap();
    let c2 = md.find("## Chapter 2: The Ridge").unwrap();
    assert!(c1 < c2, "Markdown export must order chapters by TOC");
    assert!(md.contains("> Before dawn broke over Solis Basin"));
    assert!(md.contains("更新后的批注"));

    // Delete highlight
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/v1/highlights/{h2_id}"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn m3_ai_config_aes_gcm_encryption_permissions_and_personal_override() {
    let h = boot_harness(FakeLlmBehavior::default()).await;

    // Member is strictly 403 forbidden on /admin/settings/ai*
    for (method, uri) in [
        (Method::GET, "/api/v1/admin/settings/ai"),
        (Method::PUT, "/api/v1/admin/settings/ai"),
        (Method::POST, "/api/v1/admin/settings/ai/test"),
    ] {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(COOKIE, &h.member_cookie)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    // Admin saves global AI config -> encrypted with AES-256-GCM in DB, masked in API
    configure_global_ai(&h, "sk-global-live-secret-9876").await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get("/api/v1/admin/settings/ai")
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let dto = read_json(resp).await;
    assert_eq!(dto["configured"], true);
    assert_eq!(dto["has_api_key"], true);
    assert_eq!(dto["api_key_masked"], "sk-g****9876");
    assert_eq!(dto["prompt_version"], 1);

    let raw_row = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("global"))
        .one(&h.state.db)
        .await
        .unwrap()
        .unwrap();
    assert!(raw_row.api_key_encrypted.starts_with("v1:"));
    assert!(!raw_row.api_key_encrypted.contains("sk-global"));

    // Updating system_prompt bumps prompt_version without losing API key
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/admin/settings/ai")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "base_url": "https://api.example.com/v1",
                        "translate_model": "deepseek-chat",
                        "system_prompt": "Use literary Chinese prose."
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let dto2 = read_json(resp).await;
    assert_eq!(dto2["prompt_version"], 2);
    assert_eq!(dto2["api_key_masked"], "sk-g****9876");

    // Test connection via FakeLlmAdapter
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/settings/ai/test")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let test_res = read_json(resp).await;
    assert_eq!(test_res["ok"], true);
    assert_eq!(test_res["model"], "deepseek-chat");

    // Member inherits global by default, then enables & disables personal override
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get("/api/v1/settings/ai")
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let uai = read_json(resp).await;
    assert_eq!(uai["effective_source"], "global");
    assert_eq!(uai["use_personal_override"], false);
    assert_eq!(uai["global_translate_model"], "deepseek-chat");

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/settings/ai")
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "enabled": true,
                        "base_url": "http://localhost:11434/v1",
                        "api_key": "sk-personal-key-4321",
                        "translate_model": "qwen2.5:14b"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let uai2 = read_json(resp).await;
    assert_eq!(uai2["effective_source"], "personal");
    assert_eq!(uai2["personal"]["api_key_masked"], "sk-p****4321");

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/settings/ai/test")
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read_json(resp).await["ok"], true);

    // Disable personal override -> reverts to global
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/settings/ai")
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"enabled": false}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(read_json(resp).await["effective_source"], "global");
}

#[tokio::test]
async fn m3_sse_chapter_translation_glossary_locking_cache_coalescing_bisection_and_lookup() {
    let h = boot_harness(FakeLlmBehavior {
        wrap_with_think_and_fences: true,
        truncate_multi_block_batches: true,
        degenerate_without_penalty: true,
        drift_locked_terms_on_first_pass: true,
        rate_limit_failures_remaining: 1,
        ..Default::default()
    })
    .await;
    configure_global_ai(&h, "sk-test-key-1111").await;

    let epub = build_multi_chapter_epub(
        "Chronicles of Solis",
        "Clara Vance",
        "en",
        &[
            (
                "text/ch01.xhtml",
                "Chapter 1: Opening",
                &[
                    "Before dawn broke over Solis Basin, Mira greeted Master Vaelen.",
                    "Master Vaelen carried the brass instrument across Solis Basin.",
                    "The stone veranda overlooked the pale ridge in silence.",
                ],
            ),
            (
                "text/ch02.xhtml",
                "Chapter 2: Convergence",
                &[
                    "At noon the caravans departed Solis Basin toward the east.",
                    "Mira checked the barometer and wrote two quiet notes.",
                ],
            ),
        ],
    );
    let book_id = upload_epub(&h, "chronicles.epub", &epub).await;

    // 1. Glossary pre-extraction (admin only; member gets 403)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/glossary/extract"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/glossary/extract"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let extracted = read_json(resp).await;
    let terms = extracted.as_array().unwrap();
    assert!(!terms.is_empty(), "should extract proposed proper nouns");
    assert!(terms.iter().all(|t| t["status"] == "proposed"));

    // Promote Solis Basin to locked with exact target term
    let solis = terms
        .iter()
        .find(|t| t["source_term"] == "Solis Basin")
        .expect("Solis Basin extracted");
    let solis_id = solis["id"].as_str().unwrap().to_string();

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/books/{book_id}/glossary/{solis_id}"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"target_term": "索利斯盆地", "status": "locked"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["status"], "locked");

    // 2. Old foreground endpoint removed (404) and admin chapter translate forbids members (403)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Admin SSE Chapter 1 translation under full fault injection (think + truncation + degeneration + 429 + locked drift)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let sse_text = read_text(resp).await;
    let events = parse_sse_events(&sse_text);
    assert!(events.iter().any(|(e, _)| e == "cached_blocks"));
    assert!(events.iter().any(|(e, _)| e == "batch_translated"));
    let done = events
        .iter()
        .find(|(e, _)| e == "done")
        .expect("expected done SSE event");
    assert_eq!(done.1["total_blocks"], 4);
    assert_eq!(done.1["completed_blocks"], 4);
    assert_eq!(done.1["failed_blocks"], 0);

    // Member read-only fetch sees persisted translations with zero LLM calls, zero <think> leaks, and repaired locked glossary!
    let calls_before = h.fake_llm.translate_call_count();
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"
            ))
            .header(COOKIE, &h.member_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ch1_tr = read_json(resp).await;
    assert_eq!(ch1_tr["complete"], true);
    let blocks = ch1_tr["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 4);
    for b in blocks {
        let txt = b["translated_text"].as_str().unwrap();
        assert!(!txt.contains("<think>"), "think tag leaked: {txt}");
    }
    assert!(blocks[1]["translated_text"]
        .as_str()
        .unwrap()
        .contains("索利斯盆地"));
    assert_eq!(h.fake_llm.translate_call_count(), calls_before);

    // 3. Cache hit on admin re-request makes ZERO new LLM calls!
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cached_sse = parse_sse_events(&read_text(resp).await);
    let done_cached = cached_sse.iter().find(|(e, _)| e == "done").unwrap();
    assert_eq!(done_cached.1["from_cache_only"], true);
    assert_eq!(h.fake_llm.translate_call_count(), calls_before);

    // 4. InFlightRegistry concurrent coalescing on Chapter 2
    h.fake_llm.set_behavior(FakeLlmBehavior {
        delay_ms: 80,
        ..Default::default()
    });
    let calls_before_coalesce = h.fake_llm.translate_call_count();
    let req1 = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
        .header(COOKIE, &h.admin_cookie)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"spine_href": "text/ch02.xhtml"}).to_string(),
        ))
        .unwrap();
    let req2 = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
        .header(COOKIE, &h.admin_cookie)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"spine_href": "text/ch02.xhtml"}).to_string(),
        ))
        .unwrap();
    let (r1, r2) = tokio::join!(h.app.clone().oneshot(req1), h.app.clone().oneshot(req2));
    let (s1, s2) = tokio::join!(read_text(r1.unwrap()), read_text(r2.unwrap()));
    let ev1 = parse_sse_events(&s1);
    let ev2 = parse_sse_events(&s2);
    assert!(ev1.iter().any(|(e, _)| e == "done"));
    assert!(ev2.iter().any(|(e, _)| e == "done"));
    assert_eq!(
        h.fake_llm.translate_call_count() - calls_before_coalesce,
        1,
        "concurrent requests for same chapter must coalesce into 1 LLM call"
    );

    // 5. Force retranslate after updating glossary term (admin only)
    h.fake_llm.set_behavior(FakeLlmBehavior::default());
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/v1/books/{book_id}/glossary/{solis_id}"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"target_term": "日光盆地"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch02.xhtml", "force_retranslate": true}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let re_sse = read_text(resp).await;
    assert!(re_sse.contains("日光盆地"));

    // 6. Streaming contextual AI lookup (word & long sentence)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/lookup"))
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "selected_text": "meridian",
                        "sentence_context": "Mira aligned the meridian lens toward the northern ridge.",
                        "book_title": "Chronicles of Solis"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let lookup_evs = parse_sse_events(&read_text(resp).await);
    assert!(lookup_evs.iter().any(|(e, _)| e == "delta"));
    let lookup_done = lookup_evs.iter().find(|(e, _)| e == "done").unwrap();
    assert_eq!(lookup_done.1["kind"], "word_or_phrase");

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{book_id}/lookup"))
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "selected_text": "Before dawn broke over Solis Basin, the wind carried a faint mineral scent across the stone veranda.",
                        "sentence_context": "Opening paragraph."
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let sent_evs = parse_sse_events(&read_text(resp).await);
    assert_eq!(
        sent_evs.iter().find(|(e, _)| e == "done").unwrap().1["kind"],
        "sentence"
    );
}

#[tokio::test]
async fn m4_background_jobs_same_lang_guard_quota_circuit_break_checkpoint_resume_and_retry_failed()
{
    let h = boot_harness(FakeLlmBehavior {
        fail_insufficient_quota: true,
        ..Default::default()
    })
    .await;
    configure_global_ai(&h, "sk-bg-job-key-7777").await;

    // Member is 403 forbidden on GET & POST /admin/translation-jobs
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.member_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"book_id": "any"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Chinese book with wrong OPF language="en" is blocked by same-language preflight guard
    let zh_epub = build_multi_chapter_epub(
        "冬日旅人笔记",
        "林清远",
        "en",
        &[(
            "text/ch01.xhtml",
            "第一章",
            &[
                "清晨六点半的古道最安静，青石板上还浮着昨夜山岚凝成的一层薄润，每一步都能听见溪水在竹林深处转弯的声响。",
                "窗外雪落无声，案头台灯将旧地图照得一片暖黄，茶壶里的热水正轻轻冒着白气，让人只想安安静静地读完这一卷。",
            ],
        )],
    );
    let zh_book_id = upload_epub(&h, "winter.epub", &zh_epub).await;
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"book_id": zh_book_id}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // 3-chapter English EPUB with 1 block that triggers content_filter
    let en_epub = build_multi_chapter_epub(
        "Salt and Stars",
        "Clara Vance",
        "en",
        &[
            (
                "text/ch01.xhtml",
                "Chapter 1",
                &[
                    "The morning light reached the courtyard of the observatory.",
                    "Mira opened the copper shutter and watched the clouds drift.",
                ],
            ),
            (
                "text/ch02.xhtml",
                "Chapter 2",
                &[
                    "This paragraph contains SENSITIVE_BLOCK to simulate upstream safety filtering.",
                    "After the storm cleared, the valley shone like hammered silver.",
                ],
            ),
            (
                "text/ch03.xhtml",
                "Chapter 3",
                &["At dusk they sealed the ledger and stepped onto the pier."],
            ),
        ],
    );
    let en_book_id = upload_epub(&h, "salt_stars.epub", &en_epub).await;

    // 1. Start background job while quota is exhausted -> immediately circuit-breaks into `paused`!
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"book_id": en_book_id}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let job = read_json(resp).await;
    let job_id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["total_chapters"], 3);

    let paused_job = wait_for_job_status(&h, &job_id, &["paused"]).await;
    assert!(
        paused_job["pause_reason"]
            .as_str()
            .unwrap_or("")
            .contains("熔断"),
        "expected circuit-break pause reason, got: {paused_job}"
    );
    assert_eq!(
        h.fake_llm.translate_call_count(),
        1,
        "insufficient_quota must circuit-break on first call with zero retries"
    );

    // 2. Fix quota, inject content filter on SENSITIVE_BLOCK, and resume job
    h.fake_llm.set_behavior(FakeLlmBehavior {
        content_filter_keyword: Some("SENSITIVE_BLOCK".to_string()),
        ..Default::default()
    });
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/translation-jobs/{job_id}/resume"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let partial_done = wait_for_job_status(&h, &job_id, &["completed_with_errors"]).await;
    assert_eq!(partial_done["completed_chapters"], 3);
    assert_eq!(partial_done["failed_blocks_count"], 1);
    assert!(partial_done["actual_input_tokens"].as_i64().unwrap() > 0);

    // Regular member sees active_translation_job progress on book detail without admin access
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{en_book_id}"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let detail = read_json(resp).await;
    assert_eq!(detail["active_translation_job"]["id"], job_id);
    assert_eq!(
        detail["active_translation_job"]["status"],
        "completed_with_errors"
    );
    assert_eq!(detail["active_translation_job"]["failed_blocks_count"], 1);

    // 3. Clear content filter & call retry-failed -> ONLY translates the 1 missing block!
    h.fake_llm.set_behavior(FakeLlmBehavior::default());
    let calls_before_retry = h.fake_llm.translate_call_count();

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/admin/translation-jobs/{job_id}/retry-failed"
                ))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let finished = wait_for_job_status(&h, &job_id, &["completed"]).await;
    assert_eq!(finished["completed_chapters"], 3);
    assert_eq!(finished["failed_blocks_count"], 0);
    assert_eq!(
        h.fake_llm.translate_call_count() - calls_before_retry,
        1,
        "retry-failed must skip cached chapters/blocks and only translate the 1 previously failed block"
    );

    // 3b. Admin adds a locked glossary term and triggers whole-book `force_retranslate: true`
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/books/{en_book_id}/glossary"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "source_term": "observatory",
                        "target_term": "天文观测台",
                        "status": "locked"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let calls_before_force = h.fake_llm.translate_call_count();
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"book_id": en_book_id, "force_retranslate": true}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let retranslate_job_id = read_json(resp).await["id"].as_str().unwrap().to_string();
    let retranslated = wait_for_job_status(&h, &retranslate_job_id, &["completed"]).await;
    assert_eq!(retranslated["completed_chapters"], 3);
    assert_eq!(
        h.fake_llm.translate_call_count() - calls_before_force,
        3,
        "force_retranslate must clear cached blocks and re-translate all 3 chapters"
    );

    // Member read-only fetch immediately reflects the newly retranslated locked term
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/books/{en_book_id}/chapters/translations?href=text/ch01.xhtml"
            ))
            .header(COOKIE, &h.member_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ch1_after = read_json(resp).await;
    assert!(ch1_after["blocks"][1]["translated_text"]
        .as_str()
        .unwrap()
        .contains("天文观测台"));

    // 4. Verify manual pause & cancel lifecycle
    let epub2 = build_multi_chapter_epub(
        "Slow Voyage",
        "Clara Vance",
        "en",
        &[
            ("text/ch01.xhtml", "Chapter 1", &["Slow chapter one paragraph text here."]),
            ("text/ch02.xhtml", "Chapter 2", &["Slow chapter two paragraph text here."]),
        ],
    );
    let slow_book_id = upload_epub(&h, "slow.epub", &epub2).await;
    h.fake_llm.set_behavior(FakeLlmBehavior {
        delay_ms: 120,
        ..Default::default()
    });

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"book_id": slow_book_id}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let slow_job_id = read_json(resp).await["id"].as_str().unwrap().to_string();

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/translation-jobs/{slow_job_id}/pause"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["status"], "paused");

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/admin/translation-jobs/{slow_job_id}/cancel"
                ))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(read_json(resp).await["status"], "cancelled");
}

#[tokio::test]
async fn m4_live_block_progress_previews_and_book_summary_fields() {
    let h = boot_harness(FakeLlmBehavior {
        delay_ms: 80,
        ..Default::default()
    })
    .await;
    configure_global_ai(&h, "sk-live-progress-5555").await;

    let long_para = format!(
        "This is a deliberately long literary paragraph to verify 240-char preview truncation: {}",
        "Solis Basin winds whisper across ancient stones. ".repeat(8)
    );
    let epub = build_multi_chapter_epub(
        "Meridian Atlas",
        "Clara Vance",
        "en",
        &[
            (
                "text/ch01.xhtml",
                "Chapter 1: Departure",
                &[
                    "Dawn lifted gently over the salt marsh.",
                    long_para.as_str(),
                    "Mira recorded the compass bearing in ink.",
                ],
            ),
            (
                "text/ch02.xhtml",
                "Chapter 2: Arrival",
                &[
                    "Evening bells echoed down the stone quay.",
                    "Lanterns flickered above the quiet harbor.",
                ],
            ),
        ],
    );
    let book_id = upload_epub(&h, "atlas.epub", &epub).await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({"book_id": book_id}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let job_id = read_json(resp).await["id"].as_str().unwrap().to_string();

    // Poll while running so we observe live `BookTranslationProgressDto` fields for a regular member
    let mut saw_running_book_live = false;
    for _ in 0..40 {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/books/{book_id}"))
                    .header(COOKIE, &h.member_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail = read_json(resp).await;
        if let Some(active) = detail["active_translation_job"].as_object() {
            if active.get("total_blocks").and_then(|v| v.as_i64()) == Some(7)
                && active
                    .get("current_chapter_href")
                    .and_then(|v| v.as_str())
                    .is_some()
                && active
                    .get("current_chapter_title")
                    .and_then(|v| v.as_str())
                    .is_some()
            {
                saw_running_book_live = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        saw_running_book_live,
        "expected BookDetailDto.active_translation_job to expose live block & chapter fields while running"
    );

    // Wait for completion and inspect `live` snapshot retained on GET /api/v1/admin/translation-jobs
    let finished = wait_for_job_status(&h, &job_id, &["completed"]).await;
    let live = finished["live"]
        .as_object()
        .expect("expected live snapshot on completed job");
    assert_eq!(live["total_blocks"], 7);
    assert_eq!(live["completed_blocks"], 7);
    assert!(live["last_activity_at"].as_str().is_some());

    let chapters = live["chapters"].as_array().unwrap();
    assert_eq!(chapters.len(), 2);
    assert_eq!(chapters[0]["spine_href"], "text/ch01.xhtml");
    assert_eq!(chapters[0]["title"], "Chapter 1: Departure");
    assert_eq!(chapters[0]["status"], "completed");
    assert_eq!(chapters[0]["total_blocks"], 4);
    assert_eq!(chapters[0]["completed_blocks"], 4);
    assert_eq!(chapters[1]["spine_href"], "text/ch02.xhtml");
    assert_eq!(chapters[1]["title"], "Chapter 2: Arrival");
    assert_eq!(chapters[1]["status"], "completed");
    assert_eq!(chapters[1]["total_blocks"], 3);
    assert_eq!(chapters[1]["completed_blocks"], 3);

    let previews = live["recent_previews"].as_array().unwrap();
    assert!(!previews.is_empty() && previews.len() <= 4);
    for pair in previews {
        let src = pair["source"].as_str().unwrap();
        let tr = pair["translated"].as_str().unwrap();
        assert!(src.chars().count() <= 240);
        assert!(tr.chars().count() <= 240);
        assert!(!tr.is_empty());
    }
}

#[tokio::test]
async fn m4_book_file_etag_304_cache_control_and_fast_chapter_translations() {
    let h = boot_harness(FakeLlmBehavior::default()).await;
    configure_global_ai(&h, "sk-cache-test-9999").await;

    let epub = build_multi_chapter_epub(
        "Fast Open Book",
        "Clara Vance",
        "en",
        &[(
            "text/ch01.xhtml",
            "Chapter 1",
            &[
                "First paragraph for fast open verification.",
                "Second paragraph for fast open verification.",
            ],
        )],
    );
    let book_id = upload_epub(&h, "fast-open.epub", &epub).await;

    // 1. GET /api/v1/books/{id}/file returns ETag and immutable Cache-Control
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let etag = resp
        .headers()
        .get(ETAG)
        .expect("expected ETag header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"') && etag.len() > 10);
    let cache_ctrl = resp
        .headers()
        .get(CACHE_CONTROL)
        .expect("expected Cache-Control header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        cache_ctrl.contains("immutable"),
        "expected Cache-Control to include immutable, got: {cache_ctrl}"
    );
    let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(body_bytes.as_ref(), epub.as_slice());

    // 2. Range 206 response also carries ETag and immutable Cache-Control
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &h.member_cookie)
                .header(RANGE, "bytes=0-19")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers().get(ETAG).and_then(|v| v.to_str().ok()),
        Some(etag.as_str())
    );
    assert!(resp
        .headers()
        .get(CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .contains("immutable"));
    let slice = resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(slice.len(), 20);
    assert_eq!(slice.as_ref(), &epub[..20]);

    // 3. Conditional If-None-Match hits return 304 Not Modified with empty body
    let weak_etag = format!("W/{etag}");
    let comma_etags = format!("\"other-sha\", {etag}");
    for inm in [etag.as_str(), weak_etag.as_str(), comma_etags.as_str(), "*"] {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/books/{book_id}/file"))
                    .header(COOKIE, &h.member_cookie)
                    .header(IF_NONE_MATCH, inm)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED, "inm={inm}");
        assert_eq!(
            resp.headers().get(ETAG).and_then(|v| v.to_str().ok()),
            Some(etag.as_str())
        );
        assert!(resp
            .headers()
            .get(CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("immutable"));
        let empty = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(empty.is_empty());
    }

    // Mismatched If-None-Match returns 200 OK
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &h.member_cookie)
                .header(IF_NONE_MATCH, "\"not-matching\"")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 4. Untranslated chapter returns 200 with empty blocks & complete=false
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"
            ))
            .header(COOKIE, &h.member_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let empty_tr = read_json(resp).await;
    assert_eq!(empty_tr["complete"], false);
    assert_eq!(empty_tr["total_blocks"], 0);
    assert_eq!(empty_tr["completed_blocks"], 0);
    assert_eq!(empty_tr["blocks"].as_array().unwrap().len(), 0);

    // Translate ch01 via admin SSE
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/translate"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let _ = read_text(resp).await;

    // Verify list_books DISTINCT cached_chapters query reports 1 cached chapter
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get("/api/v1/books")
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let books_list = read_json(resp).await;
    let listed = books_list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"].as_str() == Some(book_id.as_str()))
        .expect("uploaded book in library list");
    assert_eq!(listed["cached_chapters_count"], 1);

    // 5. Remove EPUB blob from storage to prove ZERO disk/blob reads on 304 and get_chapter_translations!
    let book_row = books::Entity::find_by_id(&book_id)
        .one(&h.state.db)
        .await
        .unwrap()
        .unwrap();
    h.state
        .storage
        .delete(BlobKind::Book, &format!("{}.epub", book_row.sha256))
        .await
        .unwrap();

    // Without If-None-Match, blob absence yields 404
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // With matching If-None-Match, still returns 304 without touching blob storage
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/books/{book_id}/file"))
                .header(COOKIE, &h.member_cookie)
                .header(IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);

    // get_chapter_translations still succeeds purely from DB without opening EPUB
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"
            ))
            .header(COOKIE, &h.member_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let tr = read_json(resp).await;
    assert_eq!(tr["complete"], true);
    assert_eq!(tr["total_blocks"], 3);
    assert_eq!(tr["completed_blocks"], 3);
    assert_eq!(tr["blocks"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn m5_admin_workbench_proof_target_chapters_single_job_and_contextual_retry() {
    let h = boot_harness(FakeLlmBehavior::default()).await;
    configure_global_ai(&h, "sk-workbench-test-8888").await;

    let epub = build_multi_chapter_epub(
        "Workbench Novel",
        "Clara Vance",
        "en",
        &[
            (
                "text/ch01.xhtml",
                "Chapter 1: Dawn",
                &[
                    "Before dawn broke over Solis Basin, the wind rose.",
                    "Mira set her brass caliper beside the ledger.",
                    "Master Vaelen checked the meridian lens twice.",
                ],
            ),
            (
                "text/ch02.xhtml",
                "Chapter 2: Noon",
                &[
                    "By noon the vault air smelled of iron gall.",
                    "She folded the northern coast chart gently.",
                ],
            ),
        ],
    );
    let book_id = upload_epub(&h, "workbench.epub", &epub).await;

    // 1. Non-admin member gets 403 on admin workbench endpoint
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/books/{book_id}/translation-workbench"))
                .header(COOKIE, &h.member_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 2. Admin workbench starts untranslated with exact positional block_states
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/books/{book_id}/translation-workbench"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let wb = read_json(resp).await;
    assert_eq!(wb["status"], "untranslated");
    assert_eq!(wb["total_body_chapters"], 2);
    assert_eq!(wb["completed_chapters"], 0);
    assert_eq!(wb["total_blocks"], 7);
    assert_eq!(wb["completed_blocks"], 0);
    let ch1 = wb["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["spine_href"] == "text/ch01.xhtml")
        .unwrap();
    let ch2 = wb["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["spine_href"] == "text/ch02.xhtml")
        .unwrap();
    assert_eq!(ch1["block_states"], json!([0, 0, 0, 0]));
    assert_eq!(ch2["block_states"], json!([0, 0, 0]));

    // 3. Trial-translate ONLY ch01 via explicit `target_chapters`
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "book_id": book_id,
                        "target_chapters": ["text/ch01.xhtml"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let job1_id = read_json(resp).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_job_status(&h, &job1_id, &["completed"]).await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/books/{book_id}/translation-workbench"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let wb_partial = read_json(resp).await;
    assert_eq!(wb_partial["status"], "partial");
    assert_eq!(wb_partial["completed_chapters"], 1);
    assert_eq!(wb_partial["completed_blocks"], 4);
    let ch1_p = wb_partial["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["spine_href"] == "text/ch01.xhtml")
        .unwrap();
    let ch2_p = wb_partial["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["spine_href"] == "text/ch02.xhtml")
        .unwrap();
    assert_eq!(ch1_p["block_states"], json!([1, 1, 1, 1]));
    assert_eq!(ch2_p["block_states"], json!([0, 0, 0]));

    // 4. Proof ch01 returns paired source & translated paragraphs
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/admin/books/{book_id}/chapters/proof?href=text/ch01.xhtml"
            ))
            .header(COOKIE, &h.admin_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let proof = read_json(resp).await;
    assert_eq!(proof["total_blocks"], 4);
    assert_eq!(proof["completed_blocks"], 4);
    assert_eq!(proof["paragraphs"][1]["status"], "translated");
    assert!(proof["paragraphs"][1]["translated"].as_str().is_some());

    // 5. Contextual single-block retry succeeds cleanly
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/admin/books/{book_id}/chapters/retry-block"))
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({"spine_href": "text/ch01.xhtml", "block_index": 2}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let retried = read_json(resp).await;
    assert_eq!(retried["block_index"], 2);
    assert_eq!(retried["status"], "translated");
    assert!(retried["translated"].as_str().is_some());

    // 6. Translate remaining ch02 -> prunes old completed job (1 book = 1 job!)
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "book_id": book_id,
                        "target_chapters": ["text/ch02.xhtml"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let job2_id = read_json(resp).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_job_status(&h, &job2_id, &["completed"]).await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/translation-jobs?book_id={book_id}"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let jobs = read_json(resp).await;
    assert_eq!(
        jobs.as_array().unwrap().len(),
        1,
        "1 book = 1 job: prior completed job must be pruned"
    );

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/books/{book_id}/translation-workbench"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let wb_ready = read_json(resp).await;
    assert_eq!(wb_ready["status"], "ready");
    assert_eq!(wb_ready["completed_chapters"], 2);
    assert_eq!(wb_ready["completed_blocks"], 7);

    // 7. Stale source_hash (e.g. after EPUB pagebreak extractor cleanup) surfaces as missing in workbench,
    //    and incremental fill (`force_retranslate: false`) retranslates ONLY the stale block and evicts the old row.
    let stale_row = chapter_translations::Entity::find()
        .filter(chapter_translations::Column::BookId.eq(&book_id))
        .filter(chapter_translations::Column::SpineHref.eq("text/ch01.xhtml"))
        .filter(chapter_translations::Column::BlockIndex.eq(1))
        .one(&h.state.db)
        .await
        .unwrap()
        .expect("ch01 block 1 row");
    let mut am: chapter_translations::ActiveModel = stale_row.into();
    am.source_hash = Set("stale_old_hash00".to_string());
    am.update(&h.state.db).await.unwrap();

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/admin/books/{book_id}/translation-workbench"))
                .header(COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let wb_stale = read_json(resp).await;
    assert_eq!(wb_stale["completed_blocks"], 6);
    assert_eq!(wb_stale["completed_chapters"], 1);
    let ch01_stale = wb_stale["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["spine_href"] == "text/ch01.xhtml")
        .unwrap();
    assert_eq!(ch01_stale["status"], "partial");
    assert_eq!(ch01_stale["block_states"], json!([1, 0, 1, 1]));

    let calls_before = h.fake_llm.translate_call_count();
    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/admin/translation-jobs")
                .header(COOKIE, &h.admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "book_id": book_id,
                        "target_chapters": ["text/ch01.xhtml"],
                        "force_retranslate": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let fill_job_id = read_json(resp).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_job_status(&h, &fill_job_id, &["completed"]).await;
    assert_eq!(
        h.fake_llm.translate_call_count(),
        calls_before + 1,
        "incremental fill should only issue 1 call for the single stale block"
    );

    let ch01_rows = chapter_translations::Entity::find()
        .filter(chapter_translations::Column::BookId.eq(&book_id))
        .filter(chapter_translations::Column::SpineHref.eq("text/ch01.xhtml"))
        .all(&h.state.db)
        .await
        .unwrap();
    assert_eq!(
        ch01_rows.len(),
        4,
        "stale source_hash row must be evicted on incremental upsert"
    );
    assert!(
        ch01_rows.iter().all(|r| r.source_hash != "stale_old_hash00"),
        "no stale source_hash row may remain"
    );
}

async fn wait_for_job_status(h: &TestHarness, job_id: &str, targets: &[&str]) -> Value {
    for _ in 0..80 {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::get("/api/v1/admin/translation-jobs")
                    .header(COOKIE, &h.admin_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list = read_json(resp).await;
        if let Some(found) = list
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["id"].as_str() == Some(job_id))
        {
            let st = found["status"].as_str().unwrap_or("");
            if targets.contains(&st) {
                return found.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for job {job_id} to reach {:?}", targets);
}
