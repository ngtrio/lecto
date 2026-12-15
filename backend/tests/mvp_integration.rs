use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, ETAG, IF_NONE_MATCH, RANGE, SET_COOKIE,
};
use axum::http::{Method, Request, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use lecto_backend::build_router;
use lecto_backend::config::AppConfig;
use lecto_backend::db::init_db;
use lecto_backend::epub::{extract_blocks_from_html, TranslatableBlock};
use lecto_backend::llm::BisectionOptions;
use lecto_backend::state::AppState;
use lecto_backend::storage::{BlobKind, LocalFsStore};
use serde_json::{json, Value};
use tower::ServiceExt;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

#[test]
fn golden_block_extraction_matches_all_fixtures() {
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("fixtures/block-extraction-golden");
    let mut xhtml_files: Vec<PathBuf> = std::fs::read_dir(&fixtures_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("xhtml"))
        .collect();
    xhtml_files.sort();
    assert!(xhtml_files.len() >= 3);

    for xhtml_path in xhtml_files {
        let stem = xhtml_path.file_stem().unwrap().to_str().unwrap();
        let html = std::fs::read_to_string(&xhtml_path).unwrap();
        let expected: Vec<TranslatableBlock> =
            serde_json::from_str(&std::fs::read_to_string(fixtures_dir.join(format!("{stem}.expected.json"))).unwrap()).unwrap();
        assert_eq!(extract_blocks_from_html(&html), expected, "golden mismatch: {}", xhtml_path.display());
    }
}

// ============================================================================
// Local OpenAI-Compatible Mock HTTP Server (Tests Real LlmClient End-to-End)
// ============================================================================

#[derive(Debug, Default, Clone)]
struct MockBehavior {
    wrap_with_think_and_fences: bool,
    truncate_multi_block_batches: bool,
    degenerate_without_penalty: bool,
    rate_limit_failures_remaining: usize,
    fail_insufficient_quota: bool,
    content_filter_keyword: Option<String>,
    drift_locked_terms_on_first_pass: bool,
    delay_ms: u64,
}

#[derive(Default)]
struct MockLlm {
    behavior: Mutex<MockBehavior>,
    translate_calls: AtomicUsize,
}

impl MockLlm {
    fn set_behavior(&self, b: MockBehavior) { *self.behavior.lock().unwrap() = b; }
    fn translate_call_count(&self) -> usize { self.translate_calls.load(Ordering::SeqCst) }
}

async fn start_mock_llm(initial: MockBehavior) -> (String, Arc<MockLlm>) {
    let mock = Arc::new(MockLlm { behavior: Mutex::new(initial), translate_calls: AtomicUsize::new(0) });
    let m = Arc::clone(&mock);
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let m = Arc::clone(&m);
            async move { handle_mock_chat(m, body).await }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap(); });
    (format!("http://{addr}/v1"), mock)
}

async fn handle_mock_chat(mock: Arc<MockLlm>, body: Value) -> axum::response::Response {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let sys = messages.first().and_then(|m| m["content"].as_str()).unwrap_or("");
    let user = messages.last().and_then(|m| m["content"].as_str()).unwrap_or("");
    let is_stream = body["stream"].as_bool().unwrap_or(false);

    // Connection test
    if user == "Reply with OK only." {
        return Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": "OK"}}]})).into_response();
    }

    // Streaming contextual lookup
    if is_stream {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"<thi\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"nk>internal</think>**语境释义**：\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"结合上下文的精准解析。\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        return ([(CONTENT_TYPE, "text/event-stream")], sse).into_response();
    }

    // Glossary extraction
    if sys.contains("preparing a book glossary") {
        let mut out = String::new();
        for line in user.lines().filter_map(|l| l.strip_prefix("- ")) {
            if let Some(term) = line.split(" (count:").next() {
                out.push_str(&format!("<term source=\"{term}\" target=\"译名_{term}\" note=\"自动候选\"/>\n"));
            }
        }
        return Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": out}}], "usage": {"prompt_tokens": 30, "completion_tokens": 20}})).into_response();
    }

    // Translation batch
    mock.translate_calls.fetch_add(1, Ordering::SeqCst);
    let (delay, rate_limited, b) = {
        let mut g = mock.behavior.lock().unwrap();
        if g.rate_limit_failures_remaining > 0 {
            g.rate_limit_failures_remaining -= 1;
            (0, true, g.clone())
        } else {
            (g.delay_ms, false, g.clone())
        }
    };
    if rate_limited {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "1")],
            Json(json!({"error": {"code": "rate_limit_exceeded", "message": "mock 429"}})),
        )
            .into_response();
    }
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }

    if b.fail_insufficient_quota {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": {"code": "insufficient_quota", "message": "mock quota exhausted"}})),
        )
            .into_response();
    }

    // Parse `<t id="N">...</t>` blocks from user message
    let mut blocks = Vec::new();
    let mut rest = user;
    while let Some(i) = rest.find("<t id=\"") {
        rest = &rest[i + 7..];
        let id_end = rest.find('"').unwrap();
        let id: i32 = rest[..id_end].parse().unwrap();
        let gt = rest.find('>').unwrap();
        let close = rest.find("</t>").unwrap();
        blocks.push((id, rest[gt + 1..close].to_string()));
        rest = &rest[close + 4..];
    }

    if let Some(kw) = &b.content_filter_keyword {
        if blocks.iter().any(|(_, t)| t.contains(kw)) {
            return Json(json!({"choices": [{"finish_reason": "content_filter", "message": {"content": ""}}]})).into_response();
        }
    }

    // Parse locked glossary pairs from system message
    let mut locked_terms: Vec<(String, String)> = Vec::new();
    for line in sys.lines() {
        if let Some(body_line) = line.strip_prefix("- ").filter(|l| l.contains("[LOCKED")) {
            if let Some((src, rhs)) = body_line.split_once(" => ") {
                let tgt = rhs.split(" (").next().unwrap_or(rhs).split(" [LOCKED").next().unwrap_or(rhs).trim();
                locked_terms.push((src.trim().into(), tgt.into()));
            }
        }
    }

    let is_repair = user.contains("CRITICAL CORRECTION");
    let has_penalty = body.get("frequency_penalty").is_some();
    let (emit, finish) = if b.truncate_multi_block_batches && blocks.len() > 1 {
        (&blocks[..blocks.len() / 2], "length")
    } else {
        (&blocks[..], "stop")
    };

    let mut xml = String::new();
    if b.wrap_with_think_and_fences {
        xml.push_str("<think>reasoning step</think>\n```xml\n");
    }
    for (id, text) in emit {
        let mut tr = if b.degenerate_without_penalty && !has_penalty && *id == 1 {
            "退化复读幻觉。".repeat(12)
        } else {
            let mut s = format!("译文：{text}");
            for (src, tgt) in &locked_terms {
                if text.to_lowercase().contains(&src.to_lowercase()) {
                    if b.drift_locked_terms_on_first_pass && !is_repair {
                        s.push_str("（漂移译名）");
                    } else {
                        s.push_str(&format!(" [{tgt}]"));
                    }
                }
            }
            s
        };
        if tr.is_empty() { tr = "译文".into(); }
        xml.push_str(&format!("<t id=\"{id}\">{tr}</t>\n"));
    }
    if b.wrap_with_think_and_fences && finish == "stop" {
        xml.push_str("```");
    }

    Json(json!({
        "choices": [{"finish_reason": finish, "message": {"content": xml}}],
        "usage": {"prompt_tokens": 60, "completion_tokens": 45}
    }))
    .into_response()
}

// ============================================================================
// Test Helpers & Harness
// ============================================================================

fn build_multi_chapter_epub(title: &str, author: &str, opf_lang: &str, chapters: &[(&str, &str, &[&str])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", opts).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();

        let mut manifest = String::from(r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="cover-page" href="cover.xhtml" media-type="application/xhtml+xml"/>"#);
        let mut spine = String::from(r#"<itemref idref="cover-page"/>"#);
        let mut nav_items = String::from(r#"<li><a href="cover.xhtml">Cover</a></li>"#);
        for (i, (href, ch_title, _)) in chapters.iter().enumerate() {
            let id = format!("ch{}", i + 1);
            manifest.push_str(&format!("\n<item id=\"{id}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>"));
            spine.push_str(&format!("\n<itemref idref=\"{id}\"/>"));
            nav_items.push_str(&format!("\n<li><a href=\"{href}\">{ch_title}</a></li>"));
        }
        let opf = format!(r#"<?xml version="1.0" encoding="UTF-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator><dc:language>{opf_lang}</dc:language><dc:description>Integration test book.</dc:description></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#);
        zip.start_file("OEBPS/content.opf", opts).unwrap();
        zip.write_all(opf.as_bytes()).unwrap();
        zip.start_file("OEBPS/nav.xhtml", opts).unwrap();
        zip.write_all(format!(r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{nav_items}</ol></nav></body></html>"#).as_bytes()).unwrap();
        zip.start_file("OEBPS/cover.xhtml", opts).unwrap();
        zip.write_all(br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body epub:type="cover"><img src="cover.png" alt="cover"/></body></html>"#).unwrap();

        for (href, ch_title, paras) in chapters {
            let mut body = format!("<h1>{ch_title}</h1>\n");
            for p in *paras { body.push_str(&format!("<p>{p}</p>\n")); }
            zip.start_file(format!("OEBPS/{href}"), opts).unwrap();
            zip.write_all(format!(r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body>{body}</body></html>"#).as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn build_multipart_body(boundary: &str, field_name: &str, filename: &str, content_type: &str, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write!(body, "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n").unwrap();
    body.extend_from_slice(data);
    write!(body, "\r\n--{boundary}--\r\n").unwrap();
    body
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("invalid json ({e}): {}", String::from_utf8_lossy(&bytes)))
}

async fn read_text(resp: axum::response::Response) -> String {
    String::from_utf8(resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap()
}

fn extract_session_cookie(resp: &axum::response::Response) -> String {
    resp.headers().get_all(SET_COOKIE).iter().filter_map(|v| v.to_str().ok())
        .find(|s| s.starts_with("lecto_session=")).unwrap().split(';').next().unwrap().into()
}

fn parse_sse_events(raw: &str) -> Vec<(String, Value)> {
    let (mut events, mut name, mut data_lines) = (Vec::new(), "message".to_string(), Vec::new());
    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if !data_lines.is_empty() {
                let s = data_lines.join("\n");
                events.push((name, serde_json::from_str(&s).unwrap_or(Value::String(s))));
                data_lines.clear();
            }
            name = "message".into();
        } else if let Some(ev) = line.strip_prefix("event:") { name = ev.trim().into(); }
        else if let Some(d) = line.strip_prefix("data:") { data_lines.push(d.trim()); }
    }
    if !data_lines.is_empty() {
        let s = data_lines.join("\n");
        events.push((name, serde_json::from_str(&s).unwrap_or(Value::String(s))));
    }
    events
}

struct TestHarness {
    app: axum::Router,
    state: AppState,
    mock_url: String,
    mock_llm: Arc<MockLlm>,
    admin_cookie: String,
    member_cookie: String,
    _tmp: tempfile::TempDir,
}

impl TestHarness {
    async fn req(&self, method: Method, uri: &str, cookie: &str, body: Option<Value>) -> axum::response::Response {
        let mut b = Request::builder().method(method).uri(uri).header(COOKIE, cookie);
        let body = if let Some(v) = body {
            b = b.header(CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        } else {
            Body::empty()
        };
        self.app.clone().oneshot(b.body(body).unwrap()).await.unwrap()
    }
}

async fn boot_harness(behavior: MockBehavior) -> TestHarness {
    let tmp = tempfile::tempdir().unwrap();
    let db = init_db("sqlite::memory:").await.unwrap();
    let storage = Arc::new(LocalFsStore::new(tmp.path()));
    let config = AppConfig::for_test(tmp.path().to_path_buf(), "sqlite::memory:".into());
    let (mock_url, mock_llm) = start_mock_llm(behavior).await;
    let opts = BisectionOptions { retry_base_delay_ms: 5, ..Default::default() };
    let state = AppState::with_options(db, storage, config, 2, opts);
    let app = build_router(state.clone());

    let r = app.clone().oneshot(Request::builder().method(Method::POST).uri("/api/v1/auth/setup").header(CONTENT_TYPE, "application/json").body(Body::from(json!({"username":"admin","display_name":"Admin","password":"password123"}).to_string())).unwrap()).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let admin_cookie = extract_session_cookie(&r);

    let r = app.clone().oneshot(Request::builder().method(Method::POST).uri("/api/v1/admin/users").header(COOKIE, &admin_cookie).header(CONTENT_TYPE, "application/json").body(Body::from(json!({"username":"alice","display_name":"Alice","password":"password123","role":"member"}).to_string())).unwrap()).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    let r = app.clone().oneshot(Request::builder().method(Method::POST).uri("/api/v1/auth/login").header(CONTENT_TYPE, "application/json").body(Body::from(json!({"username":"alice","password":"password123"}).to_string())).unwrap()).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let member_cookie = extract_session_cookie(&r);

    TestHarness { app, state, mock_url, mock_llm, admin_cookie, member_cookie, _tmp: tmp }
}

async fn upload_epub(h: &TestHarness, filename: &str, bytes: &[u8]) -> String {
    let boundary = "----LectoMvpBoundary";
    let mp = build_multipart_body(boundary, "files", filename, "application/epub+zip", bytes);
    let resp = h.app.clone().oneshot(
        Request::builder().method(Method::POST).uri("/api/v1/admin/books/upload")
            .header(COOKIE, &h.admin_cookie).header(CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .body(Body::from(mp)).unwrap(),
    ).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    read_json(resp).await["results"][0]["book"]["id"].as_str().unwrap().into()
}

async fn configure_global_ai(h: &TestHarness, api_key: &str) {
    let resp = h.req(Method::PUT, "/api/v1/admin/settings/ai", &h.admin_cookie, Some(json!({
        "base_url": h.mock_url, "api_key": api_key,
        "translate_model": "deepseek-chat", "lookup_model": "gpt-4o-mini", "target_lang": "zh-CN"
    }))).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

async fn wait_for_book_job(h: &TestHarness, book_id: &str, job_id: &str, targets: &[&str]) -> Value {
    for _ in 0..100 {
        let resp = h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await;
        let wb = read_json(resp).await;
        if let Some(job) = wb["active_job"].as_object() {
            if job.get("id").and_then(|v| v.as_str()) == Some(job_id) {
                let st = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if targets.contains(&st) {
                    return wb["active_job"].clone();
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out waiting for job {job_id} to reach {targets:?}");
}

// ============================================================================
// Integration Tests
// ============================================================================

#[tokio::test]
async fn m2_highlights_crud_user_isolation_and_obsidian_markdown_export() {
    let h = boot_harness(MockBehavior::default()).await;
    let epub = build_multi_chapter_epub("The Glass Meridian", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Opening", &["Before dawn broke over Solis Basin, the wind carried mineral salt."]),
        ("text/ch02.xhtml", "Chapter 2: The Ridge", &["Mira aligned the brass meridian lens toward the northern ridge."]),
    ]);
    let book_id = upload_epub(&h, "meridian.epub", &epub).await;

    let r = h.req(Method::GET, &format!("/api/v1/books/{book_id}/state"), &h.member_cookie, None).await;
    assert_eq!(read_json(r).await["status"], "unread");

    let r1 = h.req(Method::POST, &format!("/api/v1/books/{book_id}/highlights"), &h.admin_cookie, Some(json!({
        "spine_href": "text/ch02.xhtml", "cfi": "epubcfi(/6/6!/4/2)", "block_index": 1,
        "quoted_text": "Mira aligned the brass meridian lens toward the northern ridge.",
        "color": "blue", "note": "第二章关键观察"
    }))).await;
    assert_eq!(r1.status(), StatusCode::OK);
    let hl2_id = read_json(r1).await["id"].as_str().unwrap().to_string();

    let r2 = h.req(Method::POST, &format!("/api/v1/books/{book_id}/highlights"), &h.admin_cookie, Some(json!({
        "spine_href": "text/ch01.xhtml", "cfi": "epubcfi(/6/4!/4/2)", "block_index": 1,
        "quoted_text": "Before dawn broke over Solis Basin, the wind carried mineral salt.",
        "color": "yellow", "note": "开篇意象"
    }))).await;
    assert_eq!(r2.status(), StatusCode::OK);

    // User isolation: member sees 0 highlights and cannot modify/delete admin's highlight
    let member_list = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights"), &h.member_cookie, None).await).await;
    assert_eq!(member_list.as_array().unwrap().len(), 0);
    assert_eq!(h.req(Method::PATCH, &format!("/api/v1/highlights/{hl2_id}"), &h.member_cookie, Some(json!({"color":"pink"}))).await.status(), StatusCode::NOT_FOUND);

    // Admin updates highlight color + filters by color
    let upd = h.req(Method::PATCH, &format!("/api/v1/highlights/{hl2_id}"), &h.admin_cookie, Some(json!({"color":"green","note":"更新批注"}))).await;
    assert_eq!(read_json(upd).await["color"], "green");
    let filtered = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights?color=green"), &h.admin_cookie, None).await).await;
    assert_eq!(filtered.as_array().unwrap().len(), 1);

    // Obsidian Markdown export ordered by TOC (Ch1 before Ch2)
    let exp = h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights/export.md"), &h.admin_cookie, None).await;
    assert_eq!(exp.status(), StatusCode::OK);
    assert!(exp.headers().get(CONTENT_DISPOSITION).unwrap().to_str().unwrap().contains("highlights.md"));
    let md = read_text(exp).await;
    assert!(md.contains("title: \"The Glass Meridian\"") && md.find("## Chapter 1: Opening").unwrap() < md.find("## Chapter 2: The Ridge").unwrap());

    assert_eq!(h.req(Method::DELETE, &format!("/api/v1/highlights/{hl2_id}"), &h.admin_cookie, None).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn m3_ai_config_aes_gcm_encryption_permissions_and_personal_override() {
    let h = boot_harness(MockBehavior::default()).await;

    for (m, uri) in [(Method::GET, "/api/v1/admin/settings/ai"), (Method::PUT, "/api/v1/admin/settings/ai"), (Method::POST, "/api/v1/admin/settings/ai/test")] {
        assert_eq!(h.req(m, uri, &h.member_cookie, Some(json!({}))).await.status(), StatusCode::FORBIDDEN);
    }

    configure_global_ai(&h, "sk-global-live-secret-9876").await;
    let dto = read_json(h.req(Method::GET, "/api/v1/admin/settings/ai", &h.admin_cookie, None).await).await;
    assert_eq!((&dto["configured"], &dto["api_key_masked"], &dto["prompt_version"]), (&json!(true), &json!("sk-g****9876"), &json!(1)));

    let enc: String = sqlx::query_scalar("SELECT api_key_encrypted FROM ai_configs WHERE scope = 'global'")
        .fetch_one(&h.state.db).await.unwrap();
    assert!(enc.starts_with("v1:") && !enc.contains("sk-global"));

    let dto2 = read_json(h.req(Method::PUT, "/api/v1/admin/settings/ai", &h.admin_cookie, Some(json!({
        "base_url": h.mock_url, "translate_model": "deepseek-chat", "system_prompt": "Use literary Chinese prose."
    }))).await).await;
    assert_eq!((&dto2["prompt_version"], &dto2["api_key_masked"]), (&json!(2), &json!("sk-g****9876")));

    let test_res = read_json(h.req(Method::POST, "/api/v1/admin/settings/ai/test", &h.admin_cookie, Some(json!({}))).await).await;
    assert_eq!((&test_res["ok"], &test_res["model"]), (&json!(true), &json!("deepseek-chat")));

    let uai = read_json(h.req(Method::GET, "/api/v1/settings/ai", &h.member_cookie, None).await).await;
    assert_eq!(uai["effective_source"], "global");

    let uai2 = read_json(h.req(Method::PUT, "/api/v1/settings/ai", &h.member_cookie, Some(json!({
        "enabled": true, "base_url": h.mock_url, "api_key": "sk-personal-key-4321", "translate_model": "qwen2.5:14b"
    }))).await).await;
    assert_eq!((&uai2["effective_source"], &uai2["personal"]["api_key_masked"]), (&json!("personal"), &json!("sk-p****4321")));
    assert_eq!(read_json(h.req(Method::POST, "/api/v1/settings/ai/test", &h.member_cookie, Some(json!({}))).await).await["ok"], true);

    let uai3 = read_json(h.req(Method::PUT, "/api/v1/settings/ai", &h.member_cookie, Some(json!({"enabled": false}))).await).await;
    assert_eq!(uai3["effective_source"], "global");
}

#[tokio::test]
async fn m3_glossary_extraction_locking_bisection_and_streaming_lookup() {
    let h = boot_harness(MockBehavior {
        wrap_with_think_and_fences: true,
        truncate_multi_block_batches: true,
        degenerate_without_penalty: true,
        drift_locked_terms_on_first_pass: true,
        rate_limit_failures_remaining: 1,
        ..Default::default()
    }).await;
    configure_global_ai(&h, "sk-test-key-1111").await;

    let epub = build_multi_chapter_epub("Chronicles of Solis", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Opening", &[
            "Before dawn broke over Solis Basin, Mira greeted Master Vaelen.",
            "Master Vaelen carried the brass instrument across Solis Basin.",
            "The stone veranda overlooked the pale ridge in silence.",
        ]),
    ]);
    let book_id = upload_epub(&h, "chronicles.epub", &epub).await;

    // Glossary pre-extraction (admin only)
    assert_eq!(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/glossary/extract"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    let terms = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/glossary/extract"), &h.admin_cookie, None).await).await;
    let solis_id = terms.as_array().unwrap().iter().find(|t| t["source_term"] == "Solis Basin").unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(
        read_json(h.req(Method::PATCH, &format!("/api/v1/books/{book_id}/glossary/{solis_id}"), &h.admin_cookie, Some(json!({"target_term": "索利斯盆地", "status": "locked"}))).await).await["status"],
        "locked"
    );

    // Background translation under full fault injection (think + truncation + degeneration + 429 + locked drift)
    let job_id = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await).await["id"].as_str().unwrap().to_string();
    let done = wait_for_book_job(&h, &book_id, &job_id, &["completed"]).await;
    assert_eq!(done["failed_blocks_count"], 0);

    // Member read-only fetch sees persisted translations, zero <think> leaks, and repaired locked term
    let calls_before = h.mock_llm.translate_call_count();
    let ch1 = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(ch1["complete"], true);
    let blocks = ch1["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 4);
    for b in blocks { assert!(!b["translated_text"].as_str().unwrap().contains("<think>")); }
    assert!(blocks[1]["translated_text"].as_str().unwrap().contains("索利斯盆地"));
    assert_eq!(h.mock_llm.translate_call_count(), calls_before);

    // Streaming contextual AI lookup (word & long sentence; verifies real StreamingThinkFilter strips <think>)
    let r = h.req(Method::POST, &format!("/api/v1/books/{book_id}/lookup"), &h.member_cookie, Some(json!({
        "selected_text": "meridian", "sentence_context": "Mira aligned the meridian lens."
    }))).await;
    let evs = parse_sse_events(&read_text(r).await);
    assert!(evs.iter().any(|(e, _)| e == "delta"));
    let done_ev = evs.iter().find(|(e, _)| e == "done").unwrap();
    assert_eq!(done_ev.1["kind"], "word_or_phrase");
    assert!(!done_ev.1["full_text"].as_str().unwrap().contains("<think>"));

    let r2 = h.req(Method::POST, &format!("/api/v1/books/{book_id}/lookup"), &h.member_cookie, Some(json!({
        "selected_text": "Before dawn broke over Solis Basin, the wind carried a faint mineral scent across the stone veranda.",
        "sentence_context": "Opening paragraph."
    }))).await;
    let evs2 = parse_sse_events(&read_text(r2).await);
    assert_eq!(evs2.iter().find(|(e, _)| e == "done").unwrap().1["kind"], "sentence");
}

#[tokio::test]
async fn m4_background_jobs_same_lang_guard_quota_circuit_break_checkpoint_resume_and_retry_failed() {
    let h = boot_harness(MockBehavior { fail_insufficient_quota: true, ..Default::default() }).await;
    configure_global_ai(&h, "sk-bg-job-key-7777").await;

    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.member_cookie, Some(json!({"book_id": "any"}))).await.status(), StatusCode::FORBIDDEN);

    let zh_epub = build_multi_chapter_epub("冬日旅人笔记", "林清远", "en", &[(
        "text/ch01.xhtml", "第一章",
        &["清晨六点半的古道最安静，青石板上还浮着昨夜山岚凝成的一层薄润，每一步都能听见溪水在竹林深处转弯的声响。",
          "窗外雪落无声，案头台灯将旧地图照得一片暖黄，茶壶里的热水正轻轻冒着白气，让人只想安安静静地读完这一卷。"],
    )]);
    let zh_book_id = upload_epub(&h, "winter.epub", &zh_epub).await;
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": zh_book_id}))).await.status(), StatusCode::BAD_REQUEST);

    let en_epub = build_multi_chapter_epub("Salt and Stars", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1", &["The morning light reached the courtyard of the observatory.", "Mira opened the copper shutter and watched the clouds drift."]),
        ("text/ch02.xhtml", "Chapter 2", &["This paragraph contains SENSITIVE_BLOCK to simulate upstream safety filtering.", "After the storm cleared, the valley shone like hammered silver."]),
        ("text/ch03.xhtml", "Chapter 3", &["At dusk they sealed the ledger and stepped onto the pier."]),
    ]);
    let en_book_id = upload_epub(&h, "salt_stars.epub", &en_epub).await;

    // 1. Quota exhausted -> circuit-breaks immediately with 1 call (0 retries)
    let job = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id}))).await).await;
    let job_id = job["id"].as_str().unwrap().to_string();
    let paused = wait_for_book_job(&h, &en_book_id, &job_id, &["paused"]).await;
    assert!(paused["pause_reason"].as_str().unwrap_or("").contains("熔断"));
    assert_eq!(h.mock_llm.translate_call_count(), 1);

    // 2. Fix quota, trigger content_filter on 1 block, resume -> completed_with_errors
    h.mock_llm.set_behavior(MockBehavior { content_filter_keyword: Some("SENSITIVE_BLOCK".into()), ..Default::default() });
    assert_eq!(h.req(Method::POST, &format!("/api/v1/admin/translation-jobs/{job_id}/resume"), &h.admin_cookie, None).await.status(), StatusCode::OK);
    let partial = wait_for_book_job(&h, &en_book_id, &job_id, &["completed_with_errors"]).await;
    assert_eq!((&partial["completed_chapters"], &partial["failed_blocks_count"]), (&json!(3), &json!(1)));

    let detail = read_json(h.req(Method::GET, &format!("/api/v1/books/{en_book_id}"), &h.member_cookie, None).await).await;
    assert_eq!(detail["active_translation_job"]["status"], "completed_with_errors");

    // 3. Clear content_filter & retry-failed -> translates ONLY the 1 failed block
    h.mock_llm.set_behavior(MockBehavior::default());
    let calls_before = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, &format!("/api/v1/admin/translation-jobs/{job_id}/retry-failed"), &h.admin_cookie, None).await.status(), StatusCode::OK);
    let done = wait_for_book_job(&h, &en_book_id, &job_id, &["completed"]).await;
    assert_eq!(done["failed_blocks_count"], 0);
    assert_eq!(h.mock_llm.translate_call_count() - calls_before, 1);

    // 4. Add locked glossary + force_retranslate -> updates ch01
    assert_eq!(h.req(Method::POST, &format!("/api/v1/books/{en_book_id}/glossary"), &h.admin_cookie, Some(json!({"source_term":"observatory","target_term":"天文观测台","status":"locked"}))).await.status(), StatusCode::OK);
    let calls_before_force = h.mock_llm.translate_call_count();
    let j2 = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id, "force_retranslate": true}))).await).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_book_job(&h, &en_book_id, &j2, &["completed"]).await;
    assert_eq!(h.mock_llm.translate_call_count() - calls_before_force, 3);
    let ch1 = read_json(h.req(Method::GET, &format!("/api/v1/books/{en_book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert!(ch1["blocks"][1]["translated_text"].as_str().unwrap().contains("天文观测台"));

    // 5. Pause & cancel lifecycle
    let epub2 = build_multi_chapter_epub("Slow Voyage", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1", &["Slow chapter one paragraph text here."]),
        ("text/ch02.xhtml", "Chapter 2", &["Slow chapter two paragraph text here."]),
    ]);
    let slow_id = upload_epub(&h, "slow.epub", &epub2).await;
    h.mock_llm.set_behavior(MockBehavior { delay_ms: 120, ..Default::default() });
    let sj = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": slow_id}))).await).await["id"].as_str().unwrap().to_string();
    assert_eq!(read_json(h.req(Method::POST, &format!("/api/v1/admin/translation-jobs/{sj}/pause"), &h.admin_cookie, None).await).await["status"], "paused");
    assert_eq!(read_json(h.req(Method::POST, &format!("/api/v1/admin/translation-jobs/{sj}/cancel"), &h.admin_cookie, None).await).await["status"], "cancelled");
}

#[tokio::test]
async fn m4_live_block_progress_and_book_summary_fields() {
    let h = boot_harness(MockBehavior { delay_ms: 80, ..Default::default() }).await;
    configure_global_ai(&h, "sk-live-progress-5555").await;
    let epub = build_multi_chapter_epub("Meridian Atlas", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Departure", &["Dawn lifted gently.", "Mira recorded the bearing."]),
        ("text/ch02.xhtml", "Chapter 2: Arrival", &["Evening bells echoed.", "Lanterns flickered."]),
    ]);
    let book_id = upload_epub(&h, "atlas.epub", &epub).await;
    let job_id = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await).await["id"].as_str().unwrap().to_string();

    let mut saw_live = false;
    for _ in 0..40 {
        let detail = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}"), &h.member_cookie, None).await).await;
        if let Some(a) = detail["active_translation_job"].as_object() {
            if a.get("total_blocks").and_then(|v| v.as_i64()) == Some(6) && a.get("current_chapter_href").and_then(|v| v.as_str()).is_some() {
                saw_live = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(saw_live);
    let finished = wait_for_book_job(&h, &book_id, &job_id, &["completed"]).await;
    assert_eq!((&finished["live"]["total_blocks"], &finished["live"]["completed_blocks"]), (&json!(6), &json!(6)));
}

#[tokio::test]
async fn m4_book_file_etag_304_cache_control_and_fast_chapter_translations() {
    let h = boot_harness(MockBehavior::default()).await;
    configure_global_ai(&h, "sk-cache-test-9999").await;
    let epub = build_multi_chapter_epub("Fast Open Book", "Clara Vance", "en", &[(
        "text/ch01.xhtml", "Chapter 1", &["First paragraph.", "Second paragraph."],
    )]);
    let book_id = upload_epub(&h, "fast-open.epub", &epub).await;

    let resp = h.req(Method::GET, &format!("/api/v1/books/{book_id}/file"), &h.member_cookie, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let etag = resp.headers().get(ETAG).unwrap().to_str().unwrap().to_string();
    assert!(resp.headers().get(CACHE_CONTROL).unwrap().to_str().unwrap().contains("immutable"));
    assert_eq!(resp.into_body().collect().await.unwrap().to_bytes().as_ref(), epub.as_slice());

    let r206 = h.app.clone().oneshot(Request::get(format!("/api/v1/books/{book_id}/file")).header(COOKIE, &h.member_cookie).header(RANGE, "bytes=0-19").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(r206.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(r206.into_body().collect().await.unwrap().to_bytes().as_ref(), &epub[..20]);

    for inm in [etag.as_str(), &format!("W/{etag}"), "*"] {
        let r304 = h.app.clone().oneshot(Request::get(format!("/api/v1/books/{book_id}/file")).header(COOKIE, &h.member_cookie).header(IF_NONE_MATCH, inm).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r304.status(), StatusCode::NOT_MODIFIED);
        assert!(r304.into_body().collect().await.unwrap().to_bytes().is_empty());
    }

    // Translate ch01 via background job
    let jid = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_book_job(&h, &book_id, &jid, &["completed"]).await;

    let sha: String = sqlx::query_scalar("SELECT sha256 FROM books WHERE id = ?").bind(&book_id).fetch_one(&h.state.db).await.unwrap();
    h.state.storage.delete(BlobKind::Book, &format!("{sha}.epub")).await.unwrap();

    // Without If-None-Match -> 404; with ETag -> 304; chapter translations -> 200 pure DB
    assert_eq!(h.req(Method::GET, &format!("/api/v1/books/{book_id}/file"), &h.member_cookie, None).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(h.app.clone().oneshot(Request::get(format!("/api/v1/books/{book_id}/file")).header(COOKIE, &h.member_cookie).header(IF_NONE_MATCH, &etag).body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::NOT_MODIFIED);
    let tr = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!((&tr["complete"], &tr["completed_blocks"]), (&json!(true), &json!(3)));
}

#[tokio::test]
async fn m5_admin_workbench_proof_target_chapters_single_job_and_contextual_retry() {
    let h = boot_harness(MockBehavior::default()).await;
    configure_global_ai(&h, "sk-workbench-test-8888").await;
    let epub = build_multi_chapter_epub("Workbench Novel", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Dawn", &[
            "Before dawn broke over Solis Basin, the wind rose.",
            "Mira set her brass caliper beside the ledger.",
            "Master Vaelen checked the meridian lens twice.",
        ]),
        ("text/ch02.xhtml", "Chapter 2: Noon", &[
            "By noon the vault air smelled of iron gall.",
            "She folded the northern coast chart gently.",
        ]),
    ]);
    let book_id = upload_epub(&h, "workbench.epub", &epub).await;

    assert_eq!(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    let wb = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb["status"], &wb["total_body_chapters"], &wb["total_blocks"]), (&json!("untranslated"), &json!(2), &json!(7)));

    // Trial-translate ch01 only
    let j1 = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"]}))).await).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_book_job(&h, &book_id, &j1, &["completed"]).await;

    let wb_p = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_p["status"], &wb_p["completed_chapters"], &wb_p["completed_blocks"]), (&json!("partial"), &json!(1), &json!(4)));

    let proof = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/chapters/proof?href=text/ch01.xhtml"), &h.admin_cookie, None).await).await;
    assert_eq!((&proof["total_blocks"], &proof["completed_blocks"]), (&json!(4), &json!(4)));

    let retried = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/chapters/retry-block"), &h.admin_cookie, Some(json!({"spine_href":"text/ch01.xhtml","block_index":2}))).await).await;
    assert_eq!((&retried["block_index"], &retried["status"]), (&json!(2), &json!("translated")));

    // Translate remaining ch02 -> 1 book = 1 job
    let j2 = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch02.xhtml"]}))).await).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_book_job(&h, &book_id, &j2, &["completed"]).await;
    let job_cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM translation_jobs WHERE book_id = ?").bind(&book_id).fetch_one(&h.state.db).await.unwrap();
    assert_eq!(job_cnt, 1);

    let wb_r = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_r["status"], &wb_r["completed_blocks"]), (&json!("ready"), &json!(7)));

    // Stale source_hash surfaces as missing & incremental fill translates only 1 block and evicts stale row
    sqlx::query("UPDATE chapter_translations SET source_hash = 'stale_old_hash00' WHERE book_id = ? AND spine_href = 'text/ch01.xhtml' AND block_index = 1")
        .bind(&book_id).execute(&h.state.db).await.unwrap();
    let wb_s = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!(wb_s["completed_blocks"], 6);

    let calls_before = h.mock_llm.translate_call_count();
    let jf = read_json(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"], "force_retranslate": false}))).await).await["id"].as_str().unwrap().to_string();
    let _ = wait_for_book_job(&h, &book_id, &jf, &["completed"]).await;
    assert_eq!(h.mock_llm.translate_call_count(), calls_before + 1);
    let ch01_cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chapter_translations WHERE book_id = ? AND spine_href = 'text/ch01.xhtml'").bind(&book_id).fetch_one(&h.state.db).await.unwrap();
    assert_eq!(ch01_cnt, 4);
}
