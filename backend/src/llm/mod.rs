//! OpenAI-Compatible LLM HTTP/SSE client, XML `<t id="N">` batch protocol,
//! `<think>` sanitizer, runaway detection, single-shot batch translation, and AI config settings.

mod settings;

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::time::Duration;

use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};

use crate::epub::TranslatableBlock;
use crate::storage::GlossaryEntry;

pub use settings::{
    get_admin_ai_config, load_ai_workbench_meta, require_global_ai_config, resolve_target_lang,
    test_admin_ai_config, update_admin_ai_config, ResolvedAiConfig,
};

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct LlmError(pub String);

fn format_http_error(status: u16, body: &str) -> LlmError {
    let msg = serde_json::from_str::<Value>(body).ok()
        .and_then(|v| v["error"]["message"].as_str().or_else(|| v["message"].as_str()).map(str::to_string))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| body.chars().take(240).collect());
    LlmError(format!("HTTP {status}: {msg}"))
}

// ============================================================================
// Output Sanitizer, Tolerant XML `<t>` / `<term>` Parsers & Degeneration Check
// ============================================================================

#[derive(Default)]
struct StreamingThinkFilter { in_think: bool, pending: String }

impl StreamingThinkFilter {
    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            let (tag, keep) = if self.in_think { ("</think>", 8) } else { ("<think>", 7) };
            if let Some(idx) = self.pending.to_ascii_lowercase().find(tag) {
                if !self.in_think { out.push_str(&self.pending[..idx]); }
                self.pending.drain(..idx + keep);
                self.in_think = !self.in_think;
            } else {
                if self.pending.len() > keep {
                    let cut = self.pending.floor_char_boundary(self.pending.len() - keep);
                    if !self.in_think { out.push_str(&self.pending[..cut]); }
                    self.pending.drain(..cut);
                }
                break;
            }
        }
        out
    }

    fn finish(mut self) -> String { if self.in_think { String::new() } else { std::mem::take(&mut self.pending) } }
}

fn sanitize_llm_output(raw: &str) -> String {
    let mut filter = StreamingThinkFilter::default();
    let mut cleaned = filter.push(raw);
    cleaned.push_str(&filter.finish());
    let t = cleaned.trim();
    if t.starts_with("```") && let Some(nl) = t.find('\n') {
        let after = &t[nl + 1..];
        cleaned = after.rfind("```").map_or(after, |i| &after[..i]).into();
    }
    cleaned.trim().into()
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') { return s.into(); }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn extract_xml_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut off = 0;
    while let Some(pos) = lower[off..].find(name) {
        let abs = off + pos;
        let left_ok = abs == 0 || attrs[..abs].chars().next_back().is_some_and(|c| c.is_ascii_whitespace());
        if left_ok && let Some(rest) = attrs[abs + name.len()..].trim_start().strip_prefix('=').map(str::trim_start) {
            if let Some(q) = rest.strip_prefix('"') { return q.split('"').next().map(str::to_string); }
            if let Some(q) = rest.strip_prefix('\'') { return q.split('\'').next().map(str::to_string); }
            return rest.split(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>')).next().filter(|s| !s.is_empty()).map(str::to_string);
        }
        off = abs + name.len();
    }
    None
}

/// Tolerant scanner over `<tag ...>` headers in LLM output (survives partial/truncated responses).
fn scan_open_tags<'a>(cleaned: &'a str, lower: &str, prefix: &str, mut f: impl FnMut(&'a str, usize) -> Option<usize>) {
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(prefix) {
        let after = pos + rel + prefix.len();
        if after >= cleaned.len() || !cleaned.as_bytes()[after].is_ascii_whitespace() { pos = after; continue; }
        let Some(gt) = cleaned[after..].find('>') else { break };
        match f(&cleaned[after..after + gt], after + gt + 1) { Some(next) => pos = next, None => break }
    }
}

fn parse_xml_translation_tags(raw: &str, expected_ids: &HashSet<i32>) -> HashMap<i32, String> {
    let cleaned = sanitize_llm_output(raw);
    let lower = cleaned.to_ascii_lowercase();
    let mut results = HashMap::new();
    scan_open_tags(&cleaned, &lower, "<t", |attrs, start| {
        let Some(id) = extract_xml_attr(attrs, "id").and_then(|v| v.trim().parse().ok()) else { return Some(start); };
        let rel_close = lower[start..].find("</t>")?;
        if expected_ids.contains(&id) {
            let body = unescape_xml(cleaned[start..start + rel_close].trim());
            if !body.is_empty() { results.insert(id, body); }
        }
        Some(start + rel_close + 4)
    });
    results
}

fn detect_degeneration(source: &str, translated: &str) -> bool {
    let (src_len, tr_len) = (source.chars().count(), translated.chars().count());
    tr_len == 0 || (src_len >= 12 && tr_len > src_len.saturating_mul(6).saturating_add(300))
}

fn text_contains_term(text: &str, term: &str) -> bool {
    let needle = term.trim().to_lowercase();
    if needle.is_empty() { return false; }
    let hay = text.to_lowercase();
    let is_ascii = needle.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let mut off = 0;
    while let Some(pos) = hay[off..].find(&needle) {
        let (s, e) = (off + pos, off + pos + needle.len());
        if !is_ascii || (hay[..s].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric())
            && hay[e..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric()))
        { return true; }
        off = s + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub fn parse_glossary_extraction_output(raw: &str) -> Vec<GlossaryEntry> {
    let cleaned = sanitize_llm_output(raw);
    let lower = cleaned.to_ascii_lowercase();
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    scan_open_tags(&cleaned, &lower, "<term", |attrs, start| {
        let attr = |k| unescape_xml(extract_xml_attr(attrs, k).unwrap_or_default().trim());
        let (s, t, n) = (attr("source"), attr("target"), attr("note"));
        if !s.is_empty() && !t.is_empty() && seen.insert(s.to_lowercase()) {
            out.push(GlossaryEntry { id: String::new(), source_term: s, target_term: t, note: n });
        }
        Some(start)
    });
    out
}

// ============================================================================
// Prompts & Concrete OpenAI-Compatible HTTP Client
// ============================================================================

#[derive(Debug, Clone)]
pub struct ReadonlyContextPair {
    pub source: String,
    pub translated: String,
}

#[derive(Debug, Clone, Default)]
pub struct BatchContext {
    pub book_title: Option<String>,
    pub book_description: Option<String>,
    pub chapter_title: Option<String>,
    pub readonly_context: Vec<ReadonlyContextPair>,
    pub lookahead_sources: Vec<String>,
}

fn build_translation_messages(
    blocks: &[TranslatableBlock],
    target_lang: &str,
    glossary: &[GlossaryEntry],
    ctx: &BatchContext,
    custom_system_prompt: Option<&str>,
) -> Value {
    let mut system = format!(
        "You are a professional literary and technical book translator translating into {target_lang}.\n\
         Output ONLY XML numbered tags in the exact format:\n\
         <t id=\"N\">translated text</t>\n\
         Strict rules:\n\
         1. Translate ONLY the <t id=\"...\"> target blocks in the user message; preserve every input id exactly once (never merge, split, skip, or invent ids).\n\
         2. Keep code identifiers, URLs, and mathematical symbols intact.\n\
         3. Produce natural, idiomatic prose matching the author's tone and context.\n\
         4. Do NOT output explanations, markdown fences, or commentary outside <t> tags."
    );
    if let Some(custom) = custom_system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = write!(system, "\n\nAdditional user style instructions:\n{custom}");
    }
    let bt = ctx.book_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let bd = ctx.book_description.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let ct = ctx.chapter_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if bt.is_some() || bd.is_some() || ct.is_some() {
        system.push_str("\n\n<book_context>\n");
        if let Some(t) = bt { let _ = writeln!(system, "Title: {t}"); }
        if let Some(c) = ct { let _ = writeln!(system, "Chapter: {c}"); }
        if let Some(d) = bd { let _ = writeln!(system, "Brief: {}", d.chars().take(400).collect::<String>()); }
        system.push_str("</book_context>");
    }
    if !glossary.is_empty() {
        system.push_str("\n\n<glossary>\n");
        for g in glossary {
            if g.note.trim().is_empty() { let _ = writeln!(system, "- {} => {}", g.source_term, g.target_term); }
            else { let _ = writeln!(system, "- {} => {} ({})", g.source_term, g.target_term, g.note); }
        }
        system.push_str("</glossary>");
    }

    let mut user = String::new();
    if !ctx.readonly_context.is_empty() {
        user.push_str("<context_readonly note=\"Immediately preceding translated paragraphs for pronoun, voice & rhythm continuity only. DO NOT repeat or translate these lines.\">\n");
        for p in &ctx.readonly_context { let _ = writeln!(user, "SRC: {}\nTR: {}", p.source, p.translated); }
        user.push_str("</context_readonly>\n\n");
    }
    user.push_str("Translate ONLY the following blocks:\n");
    for b in blocks { let _ = writeln!(user, "<t id=\"{}\">{}</t>", b.block_index, b.text); }
    if !ctx.lookahead_sources.is_empty() {
        user.push_str("\n<lookahead_readonly note=\"Following paragraph(s) for continuity only. DO NOT translate or output tags for these.\">\n");
        for s in &ctx.lookahead_sources { let _ = writeln!(user, "{s}"); }
        user.push_str("</lookahead_readonly>\n");
    }
    json!([{ "role": "system", "content": system }, { "role": "user", "content": user }])
}

#[derive(Clone)]
pub struct LlmClient { http: reqwest::Client }

impl LlmClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .build()
            .expect("build reqwest rustls client");
        Self { http }
    }

    async fn send_chat(&self, base_url: &str, api_key: &str, body: &Value) -> Result<reqwest::Response, LlmError> {
        let t = base_url.trim().trim_end_matches('/');
        let url = if t.ends_with("/chat/completions") { t.to_string() } else { format!("{t}/chat/completions") };
        let mut req = self.http.post(url).json(body);
        if !api_key.trim().is_empty() { req = req.bearer_auth(api_key.trim()); }
        let resp = req.send().await.map_err(|e| LlmError(format!("网络请求失败: {e}")))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format_http_error(status, &resp.text().await.unwrap_or_default()));
        }
        Ok(resp)
    }

    async fn post_completion(&self, base_url: &str, api_key: &str, body: &Value) -> Result<(String, String, u32, u32), LlmError> {
        let text = self.send_chat(base_url, api_key, body).await?.text().await.map_err(|e| LlmError(format!("网络请求失败: {e}")))?;
        let v: Value = serde_json::from_str(&text).map_err(|e| LlmError(format!("解析 JSON 失败: {e}")))?;
        let choice = v["choices"].as_array().and_then(|a| a.first()).ok_or_else(|| LlmError("响应缺少 choices[0]".into()))?;
        Ok((
            choice["message"]["content"].as_str().unwrap_or_default().into(),
            choice["finish_reason"].as_str().unwrap_or("stop").into(),
            v["usage"]["prompt_tokens"].as_u64().unwrap_or(0) as u32,
            v["usage"]["completion_tokens"].as_u64().unwrap_or(0) as u32,
        ))
    }

    pub async fn extract_glossary(&self, cfg: &ResolvedAiConfig, title: &str, desc: &str, excerpt: &str) -> Result<String, LlmError> {
        let system = format!(
            "You are an expert literary editor preparing a book glossary for translation into {}.\n\
             Identify recurring proper nouns (characters, places, organizations, key domain concepts) \
             from the book excerpt and propose consistent, natural translations.\n\
             Output ONLY XML elements of the form:\n\
             <term source=\"Original\" target=\"译名\" note=\"简短说明\"/>\n\
             Skip ordinary common words.",
            cfg.target_lang
        );
        let desc = if desc.is_empty() { "(none)" } else { desc };
        let payload = json!({
            "model": cfg.translate_model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": format!("Book Title: {title}\nDescription: {desc}\n\nBook Excerpt:\n{excerpt}") }
            ],
        });
        Ok(self.post_completion(&cfg.base_url, &cfg.api_key, &payload).await?.0)
    }

    pub async fn stream_lookup(
        &self, cfg: &ResolvedAiConfig, selected_text: &str, sentence_context: &str, book_title: &str, chapter_title: &str,
    ) -> Result<impl Stream<Item = Result<String, LlmError>> + Send + use<>, LlmError> {
        let is_sentence = selected_text.split_whitespace().count() > 4 || selected_text.chars().count() > 60;
        let system = if is_sentence {
            format!(
                "你是精读助手，用简洁清晰的 Markdown（目标语言：{}）解析英文长难句：\n\
                 1. **语境意译**：结合上下文给出自然流畅的译文；\n\
                 2. **结构与短语拆解**：用 2–4 条要点点明从句结构、核心短语或文化隐喻。\n\
                 保持精炼，直接输出内容，不要寒暄。", cfg.target_lang
            )
        } else {
            format!(
                "你是精读词典助手，用简洁清晰的 Markdown（目标语言：{}）解释英文单词或短语在当前语境中的含义：\n\
                 1. **音标与词性**（若为词组标明搭配结构）；\n\
                 2. **当前语境释义**（加粗给出最贴切的一句中文义）；\n\
                 3. **简明语境解析 / 常见用法**（1–2 句点到为止）。\n\
                 直接输出内容，不要寒暄。", cfg.target_lang
            )
        };
        let mut user = String::new();
        for (k, v) in [("书籍", book_title), ("章节", chapter_title), ("选中文本", selected_text), ("所在语境", sentence_context)] {
            if !v.trim().is_empty() { let _ = writeln!(user, "{k}：{}", v.trim()); }
        }
        let payload = json!({
            "model": cfg.lookup_model,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
            "stream": true,
        });
        let byte_stream = self.send_chat(&cfg.base_url, &cfg.api_key, &payload).await?.bytes_stream();
        Ok(async_stream::stream! {
            let (mut line_buf, mut think) = (String::new(), StreamingThinkFilter::default());
            tokio::pin!(byte_stream);
            while let Some(chunk) = byte_stream.next().await {
                let bytes = match chunk { Ok(b) => b, Err(e) => { yield Err(LlmError(format!("网络请求失败: {e}"))); return; } };
                line_buf.push_str(&String::from_utf8_lossy(&bytes));
                while let Some(nl) = line_buf.find('\n') {
                    let line = line_buf[..nl].trim().to_string();
                    line_buf.drain(..=nl);
                    let Some(data) = line.strip_prefix("data:").map(str::trim).filter(|d| !d.is_empty() && *d != "[DONE]") else { continue };
                    if let Ok(v) = serde_json::from_str::<Value>(data) && let Some(delta) = v["choices"][0]["delta"]["content"].as_str() {
                        let out = think.push(delta);
                        if !out.is_empty() { yield Ok(out); }
                    }
                }
            }
            let tail = think.finish();
            if !tail.is_empty() { yield Ok(tail); }
        })
    }

    pub async fn test_connection(&self, base_url: &str, api_key: &str, model: &str) -> Result<String, LlmError> {
        let payload = json!({ "model": model, "messages": [{ "role": "user", "content": "Reply with OK only." }] });
        let (raw, ..) = self.post_completion(base_url, api_key, &payload).await?;
        Ok(sanitize_llm_output(if raw.is_empty() { "OK" } else { &raw }))
    }
}

// ============================================================================
// Single-Shot Batch Translation
// ============================================================================

#[derive(Debug, Clone)]
pub struct FailedBlock {
    pub block_index: i32,
    pub reason: String,
}

#[derive(Debug, Default, Clone)]
pub struct BatchOutcome {
    pub translated: HashMap<i32, String>,
    pub failed: Vec<FailedBlock>,
    pub input_tokens: u32,
    pub output_tokens: u32,
}

pub async fn translate_batch(
    client: &LlmClient, cfg: &ResolvedAiConfig, blocks: &[TranslatableBlock], glossary: &[GlossaryEntry], ctx: &BatchContext,
) -> Result<BatchOutcome, LlmError> {
    let mut outcome = BatchOutcome::default();
    if blocks.is_empty() { return Ok(outcome); }
    let matched: Vec<GlossaryEntry> = glossary.iter()
        .filter(|g| blocks.iter().any(|b| text_contains_term(&b.text, &g.source_term))).cloned().collect();
    let payload = json!({
        "model": cfg.translate_model,
        "messages": build_translation_messages(blocks, &cfg.target_lang, &matched, ctx, cfg.system_prompt.as_deref()),
    });
    let (raw, finish_reason, inp, out) = client.post_completion(&cfg.base_url, &cfg.api_key, &payload).await?;
    (outcome.input_tokens, outcome.output_tokens) = (inp, out);

    let parsed = parse_xml_translation_tags(&raw, &blocks.iter().map(|b| b.block_index).collect());
    for block in blocks {
        match parsed.get(&block.block_index) {
            Some(tr) if !detect_degeneration(&block.text, tr) => { outcome.translated.insert(block.block_index, tr.clone()); }
            tr_opt => {
                let reason = if tr_opt.is_some() { "译文退化复读，请手动重试" }
                    else if finish_reason == "content_filter" { "内容触发上游安全过滤 (content_filter)" }
                    else if finish_reason == "length" { "模型输出超长截断 (length)" }
                    else { "模型未能按 <t id> 格式输出有效译文" };
                outcome.failed.push(FailedBlock { block_index: block.block_index, reason: reason.into() });
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use axum::Json;
    use super::*;

    #[test]
    fn strips_think_tags_fences_and_parses_xml_tags_with_partial_salvage() {
        let raw = "<think>\nThinking...\n</think>\n```xml\n<t id=\"0\">第一章 —— 盐渍地平线</t>\n<t id=\"1\">黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&amp;D 味道。</t>\n<t id=\"999\">幻觉段</t>\n<t id=\"2\">被截断...";
        let parsed = parse_xml_translation_tags(raw, &[0, 1, 2].into());
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[&0], "第一章 —— 盐渍地平线");
        assert_eq!(parsed[&1], "黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&D 味道。");
        assert!(!parsed.contains_key(&999) && !parsed.contains_key(&2));
    }

    #[test]
    fn detects_degeneration_and_formats_http_errors() {
        assert!(detect_degeneration("Short sentence here.", &"重复的幻觉片段。".repeat(60)));
        assert!(detect_degeneration("Short sentence here.", ""));
        assert!(!detect_degeneration("Before dawn broke over Solis Basin, the wind carried a faint mineral scent.", "黎明前，索利斯盆地上空的风携着淡淡的矿石气息掠过石廊。"));
        assert_eq!(format_http_error(429, r#"{"error":{"code":"rate_limit_exceeded","message":"Too many requests"}}"#).to_string(), "HTTP 429: Too many requests");
        assert_eq!(format_http_error(502, "Bad Gateway").to_string(), "HTTP 502: Bad Gateway");
    }

    #[test]
    fn streaming_think_filter_strips_across_chunk_boundaries() {
        let (mut f, mut acc) = (StreamingThinkFilter::default(), String::new());
        for p in ["<thi", "nk>secret ", "thoughts</th", "ink>Hello ", "world!"] { acc.push_str(&f.push(p)); }
        acc.push_str(&f.finish());
        assert_eq!(acc, "Hello world!");
    }

    #[tokio::test]
    async fn translate_batch_returns_partial_results_and_never_retries() {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Router};
        use std::sync::{atomic::{AtomicUsize, Ordering}, Arc};
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let app = Router::new().route("/chat/completions", post(move |Json(body): Json<Value>| {
            let calls_ref = Arc::clone(&calls_ref);
            async move {
                assert!(body.get("frequency_penalty").is_none() && body.get("temperature").is_none() && body.get("max_tokens").is_none());
                if calls_ref.fetch_add(1, Ordering::SeqCst) == 0 {
                    let xml = format!("<think>ok</think>\n```xml\n<t id=\"0\">译文：米拉抵达索利斯盆地。</t>\n<t id=\"1\">{}</t>\n", "退化复读片段。".repeat(80));
                    Json(json!({"choices": [{"finish_reason": "length", "message": {"content": xml}}], "usage": {"prompt_tokens": 50, "completion_tokens": 40}})).into_response()
                } else {
                    (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": {"code": "rate_limit_exceeded", "message": "Too many requests"}}))).into_response()
                }
            }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let (client, cfg) = (LlmClient::new(), ResolvedAiConfig {
            base_url: format!("http://{addr}"), api_key: String::new(), translate_model: "mock".into(),
            lookup_model: "mock".into(), target_lang: "zh-CN".into(), system_prompt: None,
        });
        let blocks = vec![
            TranslatableBlock { block_index: 0, source_hash: "h0".into(), text: "Mira arrived at Solis Basin.".into() },
            TranslatableBlock { block_index: 1, source_hash: "h1".into(), text: "Master Vaelen checked the lens.".into() },
            TranslatableBlock { block_index: 2, source_hash: "h2".into(), text: "The desert night grew quiet.".into() },
        ];
        let glossary = vec![GlossaryEntry { id: String::new(), source_term: "Solis Basin".into(), target_term: "索利斯盆地".into(), note: "地名".into() }];
        let out = translate_batch(&client, &cfg, &blocks, &glossary, &BatchContext::default()).await.unwrap();
        assert_eq!((calls.load(Ordering::SeqCst), out.translated.len(), out.failed.len()), (1, 1, 2));
        assert!(out.translated[&0].contains("索利斯盆地") && out.failed[0].reason.contains("退化") && out.failed[1].reason.contains("length"));
        let err = translate_batch(&client, &cfg, &blocks, &glossary, &BatchContext::default()).await.unwrap_err();
        assert_eq!((err.to_string().as_str(), calls.load(Ordering::SeqCst)), ("HTTP 429: Too many requests", 2));
    }

    #[test]
    fn translation_messages_include_book_context_sliding_window_and_lookahead() {
        let blocks = vec![TranslatableBlock { block_index: 5, source_hash: "h5".into(), text: "Mira checked the lens.".into() }];
        let glossary = vec![GlossaryEntry { id: String::new(), source_term: "lens".into(), target_term: "镜片".into(), note: String::new() }];
        let ctx = BatchContext {
            book_title: Some("The Glass Meridian".into()), book_description: Some("A quiet astronomical novel.".into()),
            chapter_title: Some("Chapter 1 · The Salt Horizon".into()),
            readonly_context: vec![ReadonlyContextPair { source: "Before dawn.".into(), translated: "黎明前。".into() }],
            lookahead_sources: vec!["The bell struck four.".into()],
        };
        let msgs = build_translation_messages(&blocks, "zh-CN", &glossary, &ctx, Some("文学克制风格"));
        let (sys, usr) = (msgs[0]["content"].as_str().unwrap(), msgs[1]["content"].as_str().unwrap());
        assert!(sys.contains("文学克制风格") && sys.contains("<book_context>") && sys.contains("<glossary>"));
        assert!(usr.contains("<context_readonly") && usr.contains("<lookahead_readonly") && usr.contains("The bell struck four."));
    }

    #[tokio::test]
    async fn accepts_verbatim_untranslatable_blocks_like_formulas_and_ciphertexts() {
        use axum::{routing::post, Router};
        let formula = "q = 3,490,529,510,847,650,949,147,849,619,903,898,133,417,764, 638,493,387,843,990,820,577";
        let cipher = "OFYRCDMO, LXROK IJCS LBO LBCMKXPV XPV CPO PYDBLK";
        let app = Router::new().route("/chat/completions", post(move || async move {
            Json(json!({"choices": [{"finish_reason": "stop", "message": {"content": format!("<t id=\"0\">{formula}</t>\n<t id=\"1\">{cipher}</t>")}}], "usage": {"prompt_tokens": 20, "completion_tokens": 20}}))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let (client, cfg) = (LlmClient::new(), ResolvedAiConfig {
            base_url: format!("http://{addr}"), api_key: String::new(), translate_model: "mock".into(),
            lookup_model: "mock".into(), target_lang: "zh-CN".into(), system_prompt: None,
        });
        let blocks = vec![
            TranslatableBlock { block_index: 0, source_hash: "h0".into(), text: formula.into() },
            TranslatableBlock { block_index: 1, source_hash: "h1".into(), text: cipher.into() },
        ];
        let out = translate_batch(&client, &cfg, &blocks, &[], &BatchContext::default()).await.unwrap();
        assert!(out.failed.is_empty() && out.translated.get(&0).map(String::as_str) == Some(formula) && out.translated.get(&1).map(String::as_str) == Some(cipher));
    }
}
