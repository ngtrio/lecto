mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::header::CONTENT_TYPE;
use axum::http::{Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use lecto_backend::epub::render::sanitize_and_annotate_chapter;
use lecto_backend::epub::{extract_blocks_from_html, TranslatableBlock};
use lecto_backend::storage::BookTranslationDoc;
use serde_json::{json, Value};

use common::{build_multi_chapter_epub, extract_session_cookie, read_json, read_text, AppClient};

#[test]
fn golden_block_extraction_matches_all_fixtures() {
    let fixtures_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("fixtures/block-extraction-golden");
    let mut xhtml_files: Vec<PathBuf> = std::fs::read_dir(&fixtures_dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("xhtml"))
        .collect();
    xhtml_files.sort();
    assert!(xhtml_files.len() >= 4);

    for xhtml_path in xhtml_files {
        let stem = xhtml_path.file_stem().unwrap().to_str().unwrap();
        let html = std::fs::read_to_string(&xhtml_path).unwrap();
        let expected: Vec<TranslatableBlock> =
            serde_json::from_str(&std::fs::read_to_string(fixtures_dir.join(format!("{stem}.expected.json"))).unwrap()).unwrap();
        assert_eq!(extract_blocks_from_html(&html), expected, "golden mismatch: {}", xhtml_path.display());

        let out = sanitize_and_annotate_chapter(&html, "golden-book", "text/ch01.xhtml");
        assert_eq!(out.blocks.len(), expected.len(), "sanitizer block count mismatch: {}", xhtml_path.display());
        for (m, e) in out.blocks.iter().zip(expected.iter()) {
            assert_eq!(m.block_index, e.block_index);
            let marker = format!("data-lecto-block=\"{}\" data-lecto-hash=\"{}\"", e.block_index, e.source_hash);
            assert!(out.html.contains(&marker), "missing {marker} in {}", xhtml_path.display());
        }
    }
}

// ============================================================================
// Local OpenAI-Compatible Mock HTTP Server (Tests Real LlmClient End-to-End)
// ============================================================================

#[derive(Debug, Default, Clone)]
struct MockBehavior {
    wrap_with_think_and_fences: bool,
    truncate_multi_block_batches: bool,
    degenerate_once_remaining: usize,
    rate_limit_failures_remaining: usize,
    fail_insufficient_quota: bool,
    content_filter_keyword: Option<String>,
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

    if user == "Reply with OK only." {
        return Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": "OK"}}]})).into_response();
    }
    if body["stream"].as_bool().unwrap_or(false) {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"<thi\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"nk>internal</think>**语境释义**：\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"结合上下文的精准解析。\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        return ([(CONTENT_TYPE, "text/event-stream")], sse).into_response();
    }
    if sys.contains("preparing a book glossary") {
        let mut out = String::new();
        for term in ["Solis Basin", "Master Vaelen", "Mira"] {
            if user.contains(term) {
                out.push_str(&format!("<term source=\"{term}\" target=\"译名_{term}\" note=\"自动候选\"/>\n"));
            }
        }
        return Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": out}}], "usage": {"prompt_tokens": 30, "completion_tokens": 20}})).into_response();
    }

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
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": {"code": "rate_limit_exceeded", "message": "mock 429"}}))).into_response();
    }
    if delay > 0 { tokio::time::sleep(Duration::from_millis(delay)).await; }
    if b.fail_insufficient_quota {
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": {"code": "insufficient_quota", "message": "mock quota exhausted"}}))).into_response();
    }

    let mut blocks = Vec::new();
    let mut rest = user;
    while let Some(i) = rest.find("<t id=\"") {
        rest = &rest[i + 7..];
        let id_end = rest.find('"').unwrap();
        let id: i32 = rest[..id_end].parse().unwrap();
        let (gt, close) = (rest.find('>').unwrap(), rest.find("</t>").unwrap());
        blocks.push((id, rest[gt + 1..close].to_string()));
        rest = &rest[close + 4..];
    }

    if let Some(kw) = &b.content_filter_keyword
        && blocks.iter().any(|(_, t)| t.contains(kw))
    {
        return Json(json!({"choices": [{"finish_reason": "content_filter", "message": {"content": ""}}]})).into_response();
    }

    let mut glossary_terms: Vec<(String, String)> = Vec::new();
    for line in sys.lines().filter_map(|l| l.strip_prefix("- ")) {
        if let Some((src, rhs)) = line.split_once(" => ") {
            glossary_terms.push((src.trim().into(), rhs.split(" (").next().unwrap_or(rhs).trim().into()));
        }
    }

    assert!(body.get("frequency_penalty").is_none() && body.get("temperature").is_none() && body.get("max_tokens").is_none());
    let (emit, finish) = if b.truncate_multi_block_batches && blocks.len() > 1 { (&blocks[..blocks.len() / 2], "length") } else { (&blocks[..], "stop") };

    let mut xml = String::new();
    if b.wrap_with_think_and_fences { xml.push_str("<think>reasoning step</think>\n```xml\n"); }
    for (id, text) in emit {
        let should_degen = *id == 1 && {
            let mut g = mock.behavior.lock().unwrap();
            if g.degenerate_once_remaining > 0 { g.degenerate_once_remaining -= 1; true } else { false }
        };
        let mut tr = if should_degen {
            "退化复读幻觉。".repeat(120)
        } else {
            let mut s = format!("译文：{text}");
            for (src, tgt) in &glossary_terms {
                if text.to_lowercase().contains(&src.to_lowercase()) { s.push_str(&format!(" [{tgt}]")); }
            }
            s
        };
        if tr.is_empty() { tr = "译文".into(); }
        xml.push_str(&format!("<t id=\"{id}\">{tr}</t>\n"));
    }
    if b.wrap_with_think_and_fences && finish == "stop" { xml.push_str("```"); }

    Json(json!({"choices": [{"finish_reason": finish, "message": {"content": xml}}], "usage": {"prompt_tokens": 60, "completion_tokens": 45}})).into_response()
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
        } else if let Some(ev) = line.strip_prefix("event:") {
            name = ev.trim().into();
        } else if let Some(d) = line.strip_prefix("data:") {
            data_lines.push(d.trim());
        }
    }
    if !data_lines.is_empty() {
        let s = data_lines.join("\n");
        events.push((name, serde_json::from_str(&s).unwrap_or(Value::String(s))));
    }
    events
}

struct TestHarness {
    c: AppClient,
    mock_url: String,
    mock_llm: Arc<MockLlm>,
    admin_cookie: String,
    member_cookie: String,
}

impl TestHarness {
    async fn req(&self, method: Method, uri: &str, cookie: &str, body: Option<Value>) -> axum::response::Response {
        self.c.req(method, uri, cookie, body).await
    }

    async fn upload(&self, filename: &str, bytes: &[u8]) -> String {
        self.c.upload_epub(&self.admin_cookie, filename, bytes).await["results"][0]["id"].as_str().unwrap().into()
    }

    async fn configure_ai(&self, api_key: &str) {
        let resp = self.req(Method::PUT, "/api/v1/admin/settings/ai", &self.admin_cookie, Some(json!({
            "base_url": self.mock_url, "api_key": api_key,
            "translate_model": "deepseek-chat", "lookup_model": "gpt-4o-mini", "target_lang": "zh-CN"
        }))).await;
        assert_eq!(resp.status(), StatusCode::OK);
    }

    async fn wait_for_job(&self, book_id: &str, targets: &[&str]) -> Value {
        for _ in 0..120 {
            let wb = read_json(self.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &self.admin_cookie, None).await).await;
            if let Some(job) = wb["active_job"].as_object() {
                let st = job.get("status").and_then(|v| v.as_str()).unwrap_or("");
                if targets.contains(&st) { return wb["active_job"].clone(); }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for job on book {book_id} to reach {targets:?}");
    }
}

async fn boot_harness(behavior: MockBehavior) -> TestHarness {
    let c = AppClient::new().await;
    let (mock_url, mock_llm) = start_mock_llm(behavior).await;

    let r = c.req(Method::POST, "/api/v1/auth/setup", "", Some(json!({"username":"admin","display_name":"Admin","password":"password123"}))).await;
    assert_eq!(r.status(), StatusCode::OK);
    let admin_cookie = extract_session_cookie(&r);

    let r = c.req(Method::POST, "/api/v1/admin/users", &admin_cookie, Some(json!({"username":"alice","display_name":"Alice","password":"password123","role":"member"}))).await;
    assert_eq!(r.status(), StatusCode::OK);

    let r = c.req(Method::POST, "/api/v1/auth/login", "", Some(json!({"username":"alice","password":"password123"}))).await;
    assert_eq!(r.status(), StatusCode::OK);
    let member_cookie = extract_session_cookie(&r);

    TestHarness { c, mock_url, mock_llm, admin_cookie, member_cookie }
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
    let book_id = h.upload("meridian.epub", &epub).await;

    let r1 = h.req(Method::POST, &format!("/api/v1/books/{book_id}/highlights"), &h.admin_cookie, Some(json!({
        "spine_href": "text/ch02.xhtml", "chapter_title": "Chapter 2: The Ridge", "anchor": "b:1:0-b:1:40", "block_index": 1,
        "quoted_text": "Mira aligned the brass meridian lens toward the northern ridge.",
        "color": "blue", "note": "第二章关键观察"
    }))).await;
    assert_eq!(r1.status(), StatusCode::OK);
    let hl2_id = read_json(r1).await["id"].as_str().unwrap().to_string();

    let r2 = h.req(Method::POST, &format!("/api/v1/books/{book_id}/highlights"), &h.admin_cookie, Some(json!({
        "spine_href": "text/ch01.xhtml", "chapter_title": "Chapter 1: Opening", "anchor": "b:1:0-b:1:36", "block_index": 1,
        "quoted_text": "Before dawn broke over Solis Basin,\nthe wind carried mineral salt.",
        "color": "yellow", "note": "开篇意象"
    }))).await;
    assert_eq!(r2.status(), StatusCode::OK);

    // User isolation: member sees 0 highlights and cannot modify admin's highlight
    let member_list = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights"), &h.member_cookie, None).await).await;
    assert_eq!(member_list.as_array().unwrap().len(), 0);
    assert_eq!(h.req(Method::PATCH, &format!("/api/v1/highlights/{hl2_id}"), &h.member_cookie, Some(json!({"color":"pink"}))).await.status(), StatusCode::NOT_FOUND);

    // Admin updates highlight color + note
    let upd = h.req(Method::PATCH, &format!("/api/v1/highlights/{hl2_id}"), &h.admin_cookie, Some(json!({"color":"green","note":"更新批注"}))).await;
    assert_eq!(read_json(upd).await["color"], "green");
    let list = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights"), &h.admin_cookie, None).await).await;
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Obsidian Markdown export ordered by TOC (Ch1 before Ch2), frontmatter, multi-line quote, note & color tag
    let exp = h.req(Method::GET, &format!("/api/v1/books/{book_id}/highlights/export.md"), &h.admin_cookie, None).await;
    assert_eq!(exp.status(), StatusCode::OK);
    let md = read_text(exp).await;
    assert!(md.contains("title: \"The Glass Meridian\"") && md.contains("highlights_count: 2"));
    assert!(md.find("## Chapter 1: Opening").unwrap() < md.find("## Chapter 2: The Ridge").unwrap());
    assert!(md.contains("> Before dawn broke over Solis Basin,\n> the wind carried mineral salt."));
    assert!(md.contains("更新批注") && md.contains("*(green · "));

    assert_eq!(h.req(Method::DELETE, &format!("/api/v1/highlights/{hl2_id}"), &h.admin_cookie, None).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn m3_ai_config_aes_gcm_encryption_permissions_and_unified_reader_prefs() {
    let h = boot_harness(MockBehavior::default()).await;

    for (m, uri) in [(Method::GET, "/api/v1/admin/settings/ai"), (Method::PUT, "/api/v1/admin/settings/ai"), (Method::POST, "/api/v1/admin/settings/ai/test")] {
        assert_eq!(h.req(m, uri, &h.member_cookie, Some(json!({}))).await.status(), StatusCode::FORBIDDEN);
    }

    h.configure_ai("sk-global-live-secret-9876").await;
    let dto = read_json(h.req(Method::GET, "/api/v1/admin/settings/ai", &h.admin_cookie, None).await).await;
    assert_eq!((&dto["configured"], &dto["api_key_masked"]), (&json!(true), &json!("sk-g****9876")));

    let enc: String = sqlx::query_scalar("SELECT api_key_encrypted FROM ai_configs LIMIT 1").fetch_one(&h.c.state.db).await.unwrap();
    assert!(enc.starts_with("v1:") && !enc.contains("sk-global"));

    let dto2 = read_json(h.req(Method::PUT, "/api/v1/admin/settings/ai", &h.admin_cookie, Some(json!({
        "base_url": h.mock_url, "translate_model": "deepseek-chat", "system_prompt": "Use literary Chinese prose."
    }))).await).await;
    assert_eq!((&dto2["system_prompt"], &dto2["api_key_masked"]), (&json!("Use literary Chinese prose."), &json!("sk-g****9876")));

    let test_res = read_json(h.req(Method::POST, "/api/v1/admin/settings/ai/test", &h.admin_cookie, Some(json!({}))).await).await;
    assert_eq!((&test_res["ok"], &test_res["model"]), (&json!(true), &json!("deepseek-chat")));

    let saved_prefs = read_json(h.req(Method::PUT, "/api/v1/settings/reader", &h.member_cookie, Some(json!({
        "theme": "night", "font": "sans", "font_size": 20, "line_height": 1.85,
        "layout": "parallel", "margin": "narrow", "default_bilingual_mode": "dual",
        "veil": false, "spotlight": false, "show_inline_notes": false, "tr_scale": 0.92, "tr_opacity": 0.75
    }))).await).await;
    assert_eq!((&saved_prefs["veil"], &saved_prefs["spotlight"], &saved_prefs["tr_scale"]), (&json!(false), &json!(false), &json!(0.92)));
    let loaded_prefs = read_json(h.req(Method::GET, "/api/v1/settings/reader", &h.member_cookie, None).await).await;
    assert_eq!((&loaded_prefs["theme"], &loaded_prefs["show_inline_notes"], &loaded_prefs["tr_opacity"]), (&json!("night"), &json!(false), &json!(0.75)));
}

#[tokio::test]
async fn m3_glossary_extraction_partial_save_and_streaming_lookup() {
    let h = boot_harness(MockBehavior {
        wrap_with_think_and_fences: true,
        truncate_multi_block_batches: true,
        degenerate_once_remaining: 1,
        rate_limit_failures_remaining: 1,
        ..Default::default()
    }).await;
    h.configure_ai("sk-test-key-1111").await;

    let epub = build_multi_chapter_epub("Chronicles of Solis", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Opening", &[
            "Before dawn broke over Solis Basin, Mira greeted Master Vaelen.",
            "Master Vaelen carried the brass instrument across Solis Basin.",
            "The stone veranda overlooked the pale ridge in silence.",
        ]),
    ]);
    let book_id = h.upload("chronicles.epub", &epub).await;

    assert_eq!(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/glossary/extract"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    let terms = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/glossary/extract"), &h.admin_cookie, None).await).await;
    let solis_id = terms.as_array().unwrap().iter().find(|t| t["source_term"] == "Solis Basin").unwrap()["id"].as_str().unwrap().to_string();

    // Members can read glossary, but create/update/delete are admin-only.
    assert_eq!(h.req(Method::GET, &format!("/api/v1/books/{book_id}/glossary"), &h.member_cookie, None).await.status(), StatusCode::OK);
    assert_eq!(h.req(Method::POST, &format!("/api/v1/books/{book_id}/glossary"), &h.member_cookie, Some(json!({"source_term": "Ridge", "target_term": "山脊"}))).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(h.req(Method::PATCH, &format!("/api/v1/books/{book_id}/glossary/{solis_id}"), &h.member_cookie, Some(json!({"target_term": "篡改"}))).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(h.req(Method::DELETE, &format!("/api/v1/books/{book_id}/glossary/{solis_id}"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);

    assert_eq!(
        read_json(h.req(Method::PATCH, &format!("/api/v1/books/{book_id}/glossary/{solis_id}"), &h.admin_cookie, Some(json!({"target_term": "索利斯盆地"}))).await).await["target_term"],
        "索利斯盆地"
    );

    // 1. Single-batch 429 marks all 4 blocks failed with raw HTTP error (below 3-batch pause cap, 0 retries).
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await.status(), StatusCode::OK);
    let err_run = h.wait_for_job(&book_id, &["completed_with_errors"]).await;
    assert_eq!(err_run["failed_blocks_count"], 4);
    assert_eq!(h.mock_llm.translate_call_count(), 1);
    let proof_err = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/chapters/proof?href=text/ch01.xhtml"), &h.admin_cookie, None).await).await;
    assert_eq!(proof_err["paragraphs"][0]["error_reason"], "HTTP 429: mock 429");

    // 2. Truncated + degenerated batch persists valid parsed blocks and marks the rest failed without retrying.
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await.status(), StatusCode::OK);
    let partial = h.wait_for_job(&book_id, &["completed_with_errors"]).await;
    assert_eq!(partial["failed_blocks_count"], 3);
    assert_eq!(h.mock_llm.translate_call_count(), 2);
    let saved_partial = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(saved_partial["blocks"].as_array().unwrap().len(), 1);

    // 3. Re-running translates only the 3 remaining missing blocks once truncation clears.
    h.mock_llm.set_behavior(MockBehavior { wrap_with_think_and_fences: true, ..Default::default() });
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await.status(), StatusCode::OK);
    let done = h.wait_for_job(&book_id, &["completed"]).await;
    assert_eq!(done["failed_blocks_count"], 0);
    assert_eq!(h.mock_llm.translate_call_count(), 3);

    // Contract 1: GET /chapters/translations returns {"blocks": [...]} from `translations/zh-CN.json` (only glossary + chapters.{i,h,t})
    let tr_file = h.c.data_dir().join("books/Clara Vance/Chronicles of Solis/translations/zh-CN.json");
    let tr_val: Value = serde_json::from_slice(&std::fs::read(&tr_file).unwrap()).unwrap();
    assert_eq!(tr_val.as_object().unwrap().len(), 2);
    let blk0 = tr_val["chapters"]["text/ch01.xhtml"][0].as_object().unwrap();
    assert!(blk0.len() == 3 && blk0.contains_key("i") && blk0.contains_key("h") && blk0.contains_key("t"));
    let calls_before = h.mock_llm.translate_call_count();
    let ch1 = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(ch1.as_object().unwrap().len(), 1);
    let blocks = ch1["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 4);
    for b in blocks { assert!(!b["translated_text"].as_str().unwrap().contains("<think>")); }
    assert!(blocks[1]["translated_text"].as_str().unwrap().contains("索利斯盆地"));
    assert_eq!(h.mock_llm.translate_call_count(), calls_before);

    // Contract 2: Streaming lookup SSE done event carries only {full_text} (no kind)
    let r = h.req(Method::POST, &format!("/api/v1/books/{book_id}/lookup"), &h.member_cookie, Some(json!({
        "selected_text": "meridian", "sentence_context": "Mira aligned the meridian lens."
    }))).await;
    let evs = parse_sse_events(&read_text(r).await);
    assert!(evs.iter().any(|(e, _)| e == "delta"));
    let done_ev = evs.iter().find(|(e, _)| e == "done").unwrap();
    assert!(done_ev.1.get("kind").is_none());
    assert!(!done_ev.1["full_text"].as_str().unwrap().contains("<think>"));
}

#[tokio::test]
async fn m4_background_jobs_same_lang_guard_quota_circuit_break_checkpoint_resume_and_retry_failed() {
    let h = boot_harness(MockBehavior { fail_insufficient_quota: true, ..Default::default() }).await;
    h.configure_ai("sk-bg-job-key-7777").await;

    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.member_cookie, Some(json!({"book_id": "any"}))).await.status(), StatusCode::FORBIDDEN);

    let zh_epub = build_multi_chapter_epub("冬日旅人笔记", "林清远", "en", &[(
        "text/ch01.xhtml", "第一章",
        &["清晨六点半的古道最安静，青石板上还浮着昨夜山岚凝成的一层薄润，每一步都能听见溪水在竹林深处转弯的声响。",
          "窗外雪落无声，案头台灯将旧地图照得一片暖黄，茶壶里的热水正轻轻冒着白气，让人只想安安静静地读完这一卷。"],
    )]);
    let zh_book_id = h.upload("winter.epub", &zh_epub).await;
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": zh_book_id}))).await.status(), StatusCode::BAD_REQUEST);

    let en_epub = build_multi_chapter_epub("Salt and Stars", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1", &["The morning light reached the courtyard of the observatory.", "Mira opened the copper shutter and watched the clouds drift."]),
        ("text/ch02.xhtml", "Chapter 2", &["This paragraph contains SENSITIVE_BLOCK to simulate upstream safety filtering.", "After the storm cleared, the valley shone like hammered silver."]),
        ("text/ch03.xhtml", "Chapter 3", &["At dusk they sealed the ledger and stepped onto the pier."]),
        ("text/ch04.xhtml", "Chapter 4", &["By midnight the harbor lantern flickered across the tide."]),
    ]);
    let en_book_id = h.upload("salt_stars.epub", &en_epub).await;

    // 1. Continuous upstream errors -> skips failed batches until 3 consecutive failures, then pauses (ch04 skipped).
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id}))).await.status(), StatusCode::OK);
    let paused = h.wait_for_job(&en_book_id, &["paused"]).await;
    let reason = paused["pause_reason"].as_str().unwrap_or("");
    assert!(reason.contains("连续 3 批失败") && reason.contains("HTTP 429: mock quota exhausted"), "unexpected pause_reason: {reason}");
    assert_eq!(h.mock_llm.translate_call_count(), 3);

    // 2. Two consecutive failures (ch01 429 + ch02 content_filter) continue to ch03/ch04 -> completed_with_errors.
    h.mock_llm.set_behavior(MockBehavior { rate_limit_failures_remaining: 1, content_filter_keyword: Some("SENSITIVE_BLOCK".into()), ..Default::default() });
    let calls_before_partial = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id}))).await.status(), StatusCode::OK);
    let partial = h.wait_for_job(&en_book_id, &["completed_with_errors"]).await;
    assert_eq!((&partial["completed_chapters"], &partial["failed_blocks_count"]), (&json!(4), &json!(6)));
    assert_eq!(h.mock_llm.translate_call_count() - calls_before_partial, 4);

    let detail = read_json(h.req(Method::GET, &format!("/api/v1/books/{en_book_id}"), &h.member_cookie, None).await).await;
    assert_eq!(detail["active_translation_job"]["status"], "completed_with_errors");

    // 3. Clear errors & restart -> translates ONLY ch01 and ch02 (2 batch calls).
    h.mock_llm.set_behavior(MockBehavior::default());
    let calls_before = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id}))).await.status(), StatusCode::OK);
    let done = h.wait_for_job(&en_book_id, &["completed"]).await;
    assert_eq!(done["failed_blocks_count"], 0);
    assert_eq!(h.mock_llm.translate_call_count() - calls_before, 2);

    // 4. Add glossary term + force_retranslate -> updates ch01 (all 4 chapters retranslated).
    assert_eq!(h.req(Method::POST, &format!("/api/v1/books/{en_book_id}/glossary"), &h.admin_cookie, Some(json!({"source_term":"observatory","target_term":"天文观测台"}))).await.status(), StatusCode::OK);
    let calls_before_force = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id, "force_retranslate": true}))).await.status(), StatusCode::OK);
    let _ = h.wait_for_job(&en_book_id, &["completed"]).await;
    assert_eq!(h.mock_llm.translate_call_count() - calls_before_force, 4);
    let ch1 = read_json(h.req(Method::GET, &format!("/api/v1/books/{en_book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert!(ch1["blocks"][1]["translated_text"].as_str().unwrap().contains("天文观测台"));

    // 5. Stop lifecycle
    let epub2 = build_multi_chapter_epub("Slow Voyage", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1", &["Slow chapter one paragraph text here."]),
        ("text/ch02.xhtml", "Chapter 2", &["Slow chapter two paragraph text here."]),
    ]);
    let slow_id = h.upload("slow.epub", &epub2).await;
    h.mock_llm.set_behavior(MockBehavior { delay_ms: 120, ..Default::default() });
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": slow_id}))).await.status(), StatusCode::OK);
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": en_book_id, "force_retranslate": true}))).await.status(), StatusCode::CONFLICT);
    let stopped = read_json(h.req(Method::POST, &format!("/api/v1/admin/translation-jobs/{slow_id}/stop"), &h.admin_cookie, None).await).await;
    assert_eq!((&stopped["status"], &stopped["pause_reason"]), (&json!("paused"), &json!("管理员手动停止")));
}

#[tokio::test]
async fn m4_live_block_progress_and_book_summary_fields() {
    let h = boot_harness(MockBehavior { delay_ms: 100, ..Default::default() }).await;
    h.configure_ai("sk-live-progress-5555").await;
    let epub = build_multi_chapter_epub("Meridian Atlas", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Departure", &["Dawn lifted gently.", "Mira recorded the bearing."]),
        ("text/ch02.xhtml", "Chapter 2: Arrival", &["Evening bells echoed.", "Lanterns flickered."]),
    ]);
    let book_id = h.upload("atlas.epub", &epub).await;
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id}))).await.status(), StatusCode::OK);

    let mut saw_live = false;
    for _ in 0..80 {
        let detail = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}"), &h.member_cookie, None).await).await;
        if let Some(a) = detail["active_translation_job"].as_object()
            && a.get("total_blocks").and_then(|v| v.as_i64()) == Some(6)
            && a.get("current_chapter_href").and_then(|v| v.as_str()).is_some()
        {
            saw_live = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(saw_live);
    let finished = h.wait_for_job(&book_id, &["completed"]).await;
    assert_eq!((&finished["total_chapters"], &finished["completed_chapters"]), (&json!(2), &json!(2)));
}

#[tokio::test]
async fn m5_admin_workbench_proof_target_chapters_single_job_and_contextual_retry() {
    let h = boot_harness(MockBehavior::default()).await;
    h.configure_ai("sk-workbench-test-8888").await;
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
    let book_id = h.upload("workbench.epub", &epub).await;

    assert_eq!(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    let wb = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb["status"], &wb["total_body_chapters"], &wb["total_blocks"]), (&json!("untranslated"), &json!(2), &json!(7)));

    // Trial-translate ch01 only
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"]}))).await.status(), StatusCode::OK);
    let _ = h.wait_for_job(&book_id, &["completed"]).await;

    let wb_p = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_p["status"], &wb_p["completed_chapters"], &wb_p["completed_blocks"]), (&json!("partial"), &json!(1), &json!(4)));
    assert!(wb_p.get("proof").is_none(), "workbench overview must not embed chapter proof HTML");

    assert_eq!(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/chapters/proof?href=text/ch01.xhtml"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    let proof_p = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/chapters/proof?href=text/ch01.xhtml"), &h.admin_cookie, None).await).await;
    assert_eq!(proof_p["spine_href"], "text/ch01.xhtml");
    assert_eq!(proof_p["paragraphs"].as_array().unwrap().len(), 4);
    assert!(proof_p["paragraphs"].as_array().unwrap().iter().all(|p| p["status"] == "translated"));

    let retried = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/chapters/retry-block"), &h.admin_cookie, Some(json!({"spine_href":"text/ch01.xhtml","block_index":2}))).await).await;
    assert_eq!((&retried["block_index"], &retried["status"]), (&json!(2), &json!("translated")));

    // Single-block retry failure & recovery must stay synchronized with `active_job.failed_blocks_count` and job status
    h.mock_llm.set_behavior(MockBehavior { degenerate_once_remaining: 1, ..Default::default() });
    let failed_retry = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/chapters/retry-block"), &h.admin_cookie, Some(json!({"spine_href":"text/ch01.xhtml","block_index":1}))).await).await;
    assert_eq!(failed_retry["status"], "failed");
    let wb_err = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_err["active_job"]["status"], &wb_err["active_job"]["failed_blocks_count"]), (&json!("completed_with_errors"), &json!(1)));

    let fixed_retry = read_json(h.req(Method::POST, &format!("/api/v1/admin/books/{book_id}/chapters/retry-block"), &h.admin_cookie, Some(json!({"spine_href":"text/ch01.xhtml","block_index":1}))).await).await;
    assert_eq!(fixed_retry["status"], "translated");
    let wb_fixed = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_fixed["active_job"]["status"], &wb_fixed["active_job"]["failed_blocks_count"]), (&json!("completed"), &json!(0)));

    // Translate remaining ch02 -> 1 book = 1 in-memory job slot (no SQLite `translation_jobs` table)
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch02.xhtml"]}))).await.status(), StatusCode::OK);
    let fin_job = h.wait_for_job(&book_id, &["completed"]).await;
    assert_eq!((&fin_job["total_chapters"], &fin_job["completed_chapters"]), (&json!(1), &json!(1)));

    let wb_r = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_r["status"], &wb_r["completed_blocks"]), (&json!("ready"), &json!(7)));

    // Stale source_hash in `translations/zh-CN.json` surfaces as missing & incremental fill translates only 1 block
    let tr_path = h.c.data_dir().join("books/Clara Vance/Workbench Novel/translations/zh-CN.json");
    let mut tr_doc: BookTranslationDoc = serde_json::from_slice(&std::fs::read(&tr_path).unwrap()).unwrap();
    tr_doc.chapters.get_mut("text/ch01.xhtml").unwrap().iter_mut().find(|b| b.i == 1).unwrap().h = "stale_old_hash00".into();
    let tmp_tr = tr_path.with_extension("json.tmp");
    std::fs::write(&tmp_tr, serde_json::to_vec_pretty(&tr_doc).unwrap()).unwrap();
    std::fs::rename(&tmp_tr, &tr_path).unwrap();

    let wb_s = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!(wb_s["completed_blocks"], 6);

    let calls_before = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"], "force_retranslate": false}))).await.status(), StatusCode::OK);
    let _ = h.wait_for_job(&book_id, &["completed"]).await;
    assert_eq!(h.mock_llm.translate_call_count(), calls_before + 1);

    // Changing translate_model and system_prompt keeps existing translations visible; force_retranslate overwrites in place
    assert_eq!(h.req(Method::PUT, "/api/v1/admin/settings/ai", &h.admin_cookie, Some(json!({
        "base_url": h.mock_url, "translate_model": "claude-sonnet", "system_prompt": "Refined literary prose."
    }))).await.status(), StatusCode::OK);
    let tr_after = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(tr_after["blocks"].as_array().unwrap().len(), 4);
    let wb_after = read_json(h.req(Method::GET, &format!("/api/v1/admin/books/{book_id}/translation-workbench"), &h.admin_cookie, None).await).await;
    assert_eq!((&wb_after["status"], &wb_after["completed_blocks"]), (&json!("ready"), &json!(7)));

    let calls_before_force = h.mock_llm.translate_call_count();
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"], "force_retranslate": true}))).await.status(), StatusCode::OK);
    let _ = h.wait_for_job(&book_id, &["completed"]).await;
    assert!(h.mock_llm.translate_call_count() > calls_before_force);

    // Chapter translations remain served from `translations/zh-CN.json` even if underlying EPUB file is absent
    std::fs::remove_file(h.c.data_dir().join("books/Clara Vance/Workbench Novel/Workbench Novel.epub")).unwrap();
    assert_eq!(h.req(Method::GET, &format!("/api/v1/books/{book_id}/file"), &h.member_cookie, None).await.status(), StatusCode::NOT_FOUND);
    let tr_sidecar = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/translations?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(tr_sidecar["blocks"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn streaming_reader_manifest_sanitized_chapter_and_safe_assets() {
    let h = boot_harness(MockBehavior::default()).await;
    let epub = build_multi_chapter_epub("The Glass Meridian", "Clara Vance", "en", &[
        ("text/ch01.xhtml", "Chapter 1: Opening", &["Before dawn broke over Solis Basin, the wind carried mineral salt.", "A quiet horizon awaited."]),
        ("text/ch02.xhtml", "Chapter 2: The Ridge", &["Mira aligned the brass meridian lens toward the northern ridge."]),
    ]);
    let book_id = h.upload("meridian.epub", &epub).await;

    let manifest = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/manifest"), &h.member_cookie, None).await).await;
    assert_eq!(manifest["spine"].as_array().unwrap().len(), 3);
    assert_eq!(manifest["spine"][1]["href"], "text/ch01.xhtml");
    assert!(manifest["total_weight"].as_u64().unwrap() > 0);

    let chapter = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/content?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!((&chapter["section_index"], &chapter["section_count"]), (&json!(1), &json!(3)));
    assert_eq!((&chapter["prev_href"], &chapter["next_href"]), (&json!("cover.xhtml"), &json!("text/ch02.xhtml")));
    assert_eq!((&chapter["blocks"].as_array().unwrap().len(), &chapter["translated_count"]), (&3, &json!(0)));
    let html = chapter["html"].as_str().unwrap();
    assert!(html.contains(r#"<div class="lecto-pair" data-lecto-pair="0" data-lecto-tag="h1" data-lecto-has-tr="0"><div class="lecto-orig" data-lecto-block="0""#));
    assert!(html.contains(r#"<div class="lecto-tr" data-lecto-tr="1" data-block-index="2" data-lecto-tag="p" data-has-text="0"></div>"#));

    // After translating ch01, GET /chapters/content returns pre-filled bilingual HTML + translated_count == 3
    h.configure_ai("sk-stream-key-1234").await;
    assert_eq!(h.req(Method::POST, "/api/v1/admin/translation-jobs", &h.admin_cookie, Some(json!({"book_id": book_id, "target_chapters": ["text/ch01.xhtml"]}))).await.status(), StatusCode::OK);
    let _ = h.wait_for_job(&book_id, &["completed"]).await;
    let tr_chapter = read_json(h.req(Method::GET, &format!("/api/v1/books/{book_id}/chapters/content?href=text/ch01.xhtml"), &h.member_cookie, None).await).await;
    assert_eq!(tr_chapter["translated_count"], 3);
    let tr_html = tr_chapter["html"].as_str().unwrap();
    assert!(tr_html.contains(r#"data-lecto-pair="0" data-lecto-tag="h1" data-lecto-has-tr="1""#));
    assert!(tr_html.contains(r#"data-block-index="1" data-lecto-tag="p" data-has-text="1">译文：Before dawn broke"#));

    let img_resp = h.req(Method::GET, &format!("/api/v1/books/{book_id}/assets/images/cover.png"), &h.member_cookie, None).await;
    assert_eq!(img_resp.status(), StatusCode::OK);
    assert_eq!(img_resp.headers().get(CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(h.req(Method::GET, &format!("/api/v1/books/{book_id}/assets/text/ch01.xhtml"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(h.req(Method::GET, &format!("/api/v1/books/{book_id}/assets/..%2Fcontent.opf"), &h.member_cookie, None).await.status(), StatusCode::FORBIDDEN);
}
