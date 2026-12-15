//! OpenAI-Compatible LLM client, AES-256-GCM API key crypto, XML `<t id="N">` batch protocol,
//! `<think>` sanitizer (batch & streaming), degeneration detection, bisection retry,
//! locked-glossary drift repair, 429/quota classification, and AI Settings API.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chrono::{DateTime, Utc};
use futures_util::{Stream, StreamExt};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser};
use crate::db::DbPool;
use crate::epub::{normalize_whitespace, TranslatableBlock};
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const ENC_PREFIX: &str = "v1:";
const DEFAULT_TARGET_LANG: &str = "zh-CN";
const MAX_RETRY_AFTER_SECS: u64 = 120;
const STATIC_GLOSSARY_PREFIX_LIMIT: usize = 150;

pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
    )
}

// ============================================================================
// AES-256-GCM API Key Encryption & Masking
// ============================================================================

fn aes_cipher(master_secret: &[u8; 32]) -> AppResult<Aes256Gcm> {
    let mut h = Sha256::new();
    h.update(b"lecto-ai-api-key-aes256gcm-v1:");
    h.update(master_secret);
    Aes256Gcm::new_from_slice(&h.finalize())
        .map_err(|e| AppError::internal(format!("初始化 AES-GCM 失败: {e}")))
}

pub fn encrypt_api_key(master_secret: &[u8; 32], plaintext: &str) -> AppResult<String> {
    let trimmed = plaintext.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = aes_cipher(master_secret)?
        .encrypt(Nonce::from_slice(&nonce), trimmed.as_bytes())
        .map_err(|e| AppError::internal(format!("加密 API Key 失败: {e}")))?;
    let mut payload = Vec::with_capacity(12 + ct.len());
    payload.extend_from_slice(&nonce);
    payload.extend_from_slice(&ct);
    Ok(format!("{ENC_PREFIX}{}", B64.encode(payload)))
}

pub fn decrypt_api_key(master_secret: &[u8; 32], stored: &str) -> AppResult<String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let encoded = trimmed.strip_prefix(ENC_PREFIX).ok_or_else(|| AppError::internal("不支持的 API Key 密文格式"))?;
    let payload = B64.decode(encoded).map_err(|e| AppError::internal(format!("解码 API Key 密文失败: {e}")))?;
    if payload.len() <= 12 {
        return Err(AppError::internal("API Key 密文长度非法"));
    }
    let (nonce, ct) = payload.split_at(12);
    let plain = aes_cipher(master_secret)?
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| AppError::internal("解密 API Key 失败（密钥可能已变更）"))?;
    String::from_utf8(plain).map_err(|e| AppError::internal(format!("API Key 非 UTF-8: {e}")))
}

pub fn mask_api_key(plaintext: &str) -> String {
    let chars: Vec<char> = plaintext.trim().chars().collect();
    if chars.is_empty() {
        String::new()
    } else if chars.len() <= 8 {
        "****".into()
    } else {
        format!(
            "{}****{}",
            chars[..4].iter().collect::<String>(),
            chars[chars.len() - 4..].iter().collect::<String>()
        )
    }
}

pub fn compute_profile_hash(target_lang: &str, translate_model: &str, prompt_version: i32) -> String {
    hex::encode(Sha256::digest(format!("{target_lang}|{translate_model}|v{prompt_version}").as_bytes()))[..16].to_string()
}

// ============================================================================
// Resolved AI Config (DB)
// ============================================================================

#[derive(Debug, Clone, FromRow)]
struct AiConfigRow {
    id: String,
    base_url: String,
    api_key_encrypted: String,
    translate_model: String,
    lookup_model: Option<String>,
    target_lang: String,
    system_prompt: Option<String>,
    prompt_version: i32,
    updated_at: DateTime<Utc>,
}

const AI_COLS: &str = "id, base_url, api_key_encrypted, translate_model, lookup_model, target_lang, system_prompt, prompt_version, updated_at";

#[derive(Debug, Clone)]
pub struct ResolvedAiConfig {
    pub base_url: String,
    pub api_key: String,
    pub translate_model: String,
    pub lookup_model: String,
    pub target_lang: String,
    pub system_prompt: Option<String>,
    pub prompt_version: i32,
    pub profile_hash: String,
}

fn row_to_resolved(m: AiConfigRow, secret_key: &[u8; 32]) -> AppResult<ResolvedAiConfig> {
    let api_key = decrypt_api_key(secret_key, &m.api_key_encrypted)?;
    let target_lang: String = if m.target_lang.trim().is_empty() { DEFAULT_TARGET_LANG.into() } else { m.target_lang.trim().into() };
    let lookup_model = m.lookup_model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| m.translate_model.clone());
    let profile_hash = compute_profile_hash(&target_lang, &m.translate_model, m.prompt_version);
    Ok(ResolvedAiConfig {
        base_url: m.base_url,
        api_key,
        translate_model: m.translate_model,
        lookup_model,
        target_lang,
        system_prompt: m.system_prompt,
        prompt_version: m.prompt_version,
        profile_hash,
    })
}

async fn load_ai_row(db: &DbPool, scope: &str, user_id: Option<&str>) -> AppResult<Option<AiConfigRow>> {
    let row = match user_id {
        Some(uid) => {
            sqlx::query_as(&format!("SELECT {AI_COLS} FROM ai_configs WHERE scope = ? AND user_id = ?"))
                .bind(scope)
                .bind(uid)
                .fetch_optional(db)
                .await?
        }
        None => {
            sqlx::query_as(&format!("SELECT {AI_COLS} FROM ai_configs WHERE scope = ?"))
                .bind(scope)
                .fetch_optional(db)
                .await?
        }
    };
    Ok(row)
}

pub async fn resolve_global_ai_config(db: &DbPool, secret_key: &[u8; 32]) -> AppResult<Option<ResolvedAiConfig>> {
    load_ai_row(db, "global", None).await?.map(|r| row_to_resolved(r, secret_key)).transpose()
}

pub async fn resolve_effective_ai_config(
    db: &DbPool,
    secret_key: &[u8; 32],
    user_id: Option<&str>,
) -> AppResult<Option<ResolvedAiConfig>> {
    if let Some(uid) = user_id {
        if let Some(personal) = load_ai_row(db, "user", Some(uid)).await? {
            return Ok(Some(row_to_resolved(personal, secret_key)?));
        }
    }
    resolve_global_ai_config(db, secret_key).await
}

// ============================================================================
// Structured Error Taxonomy & HTTP 429 / Quota Classification
// ============================================================================

#[derive(Debug, Clone, thiserror::Error)]
pub enum LlmError {
    #[error("API 余额或配额不足: {message}")]
    InsufficientQuota { message: String },
    #[error("API 鉴权失败或模型不可用 (HTTP {status}): {message}")]
    AuthOrModelError { status: u16, message: String },
    #[error("触发上游限流 (429): {message}")]
    RateLimited { retry_after_secs: Option<u64>, message: String },
    #[error("上游服务暂时异常 (HTTP {status}): {message}")]
    Transient { status: u16, message: String },
    #[error("网络请求失败: {0}")]
    Network(String),
    #[error("内容触发上游安全过滤")]
    ContentFiltered,
    #[error("模型响应异常: {0}")]
    InvalidResponse(String),
}

impl LlmError {
    pub fn is_fatal_circuit_break(&self) -> bool {
        matches!(self, Self::InsufficientQuota { .. } | Self::AuthOrModelError { .. })
    }

    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::RateLimited { .. } | Self::Transient { .. } | Self::Network(_))
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::InsufficientQuota { .. } => "INSUFFICIENT_QUOTA",
            Self::AuthOrModelError { .. } => "AUTH_OR_MODEL_ERROR",
            Self::RateLimited { .. } => "RATE_LIMITED",
            Self::Transient { .. } => "UPSTREAM_TRANSIENT",
            Self::Network(_) => "NETWORK_ERROR",
            Self::ContentFiltered => "CONTENT_FILTERED",
            Self::InvalidResponse(_) => "INVALID_RESPONSE",
        }
    }
}

pub fn parse_retry_after_header(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim();
    raw.parse::<u64>()
        .ok()
        .or_else(|| raw.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(|v| v.ceil() as u64))
        .map(|s| s.clamp(1, MAX_RETRY_AFTER_SECS))
}

#[derive(Deserialize, Default)]
struct OpenAiErrDetail {
    #[serde(default)]
    code: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiErrEnvelope {
    error: Option<OpenAiErrDetail>,
    #[serde(flatten)]
    flat: OpenAiErrDetail,
}

pub fn classify_http_error(status: u16, body: &str, retry_after_header: Option<&str>) -> LlmError {
    let detail = serde_json::from_str::<OpenAiErrEnvelope>(body)
        .map(|e| e.error.unwrap_or(e.flat))
        .unwrap_or_default();
    let code = detail.code.unwrap_or_default();
    let kind = detail.kind.unwrap_or_default();
    let msg = detail.message.unwrap_or_default();
    let combined = format!("{code} {kind} {msg}").to_ascii_lowercase();
    let summary = if msg.trim().is_empty() { body.chars().take(240).collect() } else { msg };

    if status == 402 {
        return LlmError::InsufficientQuota { message: summary };
    }
    if status == 429 {
        const QUOTA_MARKERS: &[&str] = &[
            "insufficient_quota", "credit_balance", "insufficient balance",
            "billing_hard_limit", "quota_exceeded", "exceeded your current quota", "out of credits",
        ];
        return if QUOTA_MARKERS.iter().any(|m| combined.contains(m)) {
            LlmError::InsufficientQuota { message: summary }
        } else {
            LlmError::RateLimited { retry_after_secs: parse_retry_after_header(retry_after_header), message: summary }
        };
    }
    if matches!(status, 401 | 403 | 404) {
        return LlmError::AuthOrModelError { status, message: summary };
    }
    if status == 408 || status >= 500 {
        return LlmError::Transient { status, message: summary };
    }
    if combined.contains("content_filter") || combined.contains("safety") {
        return LlmError::ContentFiltered;
    }
    LlmError::InvalidResponse(format!("HTTP {status}: {summary}"))
}

// ============================================================================
// Output Sanitizer, XML `<t id="N">` Parser & Degeneration Detector
// ============================================================================

pub fn sanitize_llm_output(raw: &str) -> String {
    let mut cleaned = strip_think_tags(raw);
    let trimmed = cleaned.trim();
    if trimmed.starts_with("```") {
        if let Some(nl) = trimmed.find('\n') {
            let after = &trimmed[nl + 1..];
            cleaned = after.rfind("```").map_or(after, |i| &after[..i]).to_string();
        }
    }
    cleaned.trim().to_string()
}

fn strip_think_tags(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cur = 0usize;
    while cur < input.len() {
        let Some(rel) = lower[cur..].find("<think") else {
            out.push_str(&input[cur..]);
            break;
        };
        let start = cur + rel;
        if let Some(gt) = lower[start..].find('>') {
            let slice = &lower[start + 6..start + gt];
            if slice.is_empty() || slice.starts_with(|c: char| c.is_ascii_whitespace()) {
                out.push_str(&input[cur..start]);
                let after = start + gt + 1;
                cur = lower[after..].find("</think>").map_or(input.len(), |e| after + e + 8);
                continue;
            }
        }
        out.push_str(&input[cur..start + 6]);
        cur = start + 6;
    }
    out
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') { return s.into(); }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn extract_xml_attr(attrs: &str, name: &str, allow_unquoted: bool) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut offset = 0usize;
    while let Some(pos) = lower[offset..].find(name) {
        let abs = offset + pos;
        let left_ok = abs == 0 || attrs[..abs].chars().next_back().is_some_and(|c| c.is_ascii_whitespace());
        let after_name = attrs[abs + name.len()..].trim_start();
        if left_ok {
            if let Some(rest) = after_name.strip_prefix('=').map(str::trim_start) {
                if let Some(q) = rest.strip_prefix('"') { return q.split('"').next().map(str::to_string); }
                if let Some(q) = rest.strip_prefix('\'') { return q.split('\'').next().map(str::to_string); }
                if allow_unquoted {
                    return rest.split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').next().map(str::to_string);
                }
            }
        }
        offset = abs + name.len();
    }
    None
}

pub fn parse_xml_translation_tags(raw: &str, expected_ids: &HashSet<i32>) -> HashMap<i32, String> {
    let cleaned = sanitize_llm_output(raw);
    let lower = cleaned.to_ascii_lowercase();
    let bytes = cleaned.as_bytes();
    let (mut results, mut pos) = (HashMap::new(), 0usize);

    while let Some(rel) = lower[pos..].find("<t") {
        let after = pos + rel + 2;
        if after >= bytes.len() || !bytes[after].is_ascii_whitespace() {
            pos = after;
            continue;
        }
        let Some(gt) = cleaned[after..].find('>') else { break };
        let content_start = after + gt + 1;
        let Some(id) = extract_xml_attr(&cleaned[after..after + gt], "id", true).and_then(|v| v.trim().parse().ok()) else {
            pos = content_start;
            continue;
        };
        let Some(rel_close) = lower[content_start..].find("</t>") else { break };
        pos = content_start + rel_close + 4;
        if expected_ids.contains(&id) {
            let body = unescape_xml(cleaned[content_start..content_start + rel_close].trim());
            if !body.is_empty() {
                results.insert(id, body);
            }
        }
    }
    results
}

pub fn detect_degeneration(source: &str, translated: &str) -> bool {
    let src_len = source.chars().count();
    let chars: Vec<char> = translated.chars().collect();
    let tr_len = chars.len();
    if tr_len == 0 || (src_len >= 12 && tr_len > src_len.saturating_mul(4).saturating_add(140)) {
        return true;
    }
    if tr_len < 48 {
        return false;
    }
    for n in [6usize, 7, 8, 10, 12, 16] {
        if tr_len < n * 4 { continue; }
        let (mut consec, mut i) = (1usize, n);
        while i + n <= tr_len {
            if chars[i - n..i] == chars[i..i + n] {
                consec += 1;
                if consec >= 4 { return true; }
                i += n;
            } else {
                consec = 1;
                i += 1;
            }
        }
        let mut counts: HashMap<&[char], usize> = HashMap::new();
        let mut max_c = 0usize;
        for chunk in chars.chunks_exact(n) {
            if !chunk.iter().all(|c| c.is_whitespace()) {
                let c = counts.entry(chunk).or_insert(0);
                *c += 1;
                max_c = max_c.max(*c);
            }
        }
        if max_c >= 6 && max_c * 100 >= (tr_len / n).max(1) * 45 {
            return true;
        }
    }
    false
}

pub fn is_untranslated_echo(source: &str, translated: &str, target_lang: &str) -> bool {
    if !target_lang.to_ascii_lowercase().starts_with("zh") || source.trim().chars().count() < 40 || translated.chars().any(is_cjk) {
        return false;
    }
    normalize_whitespace(source).eq_ignore_ascii_case(&normalize_whitespace(translated))
}

// ============================================================================
// Glossary Filtering, Locked Drift Check & Extraction Parser
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryPromptEntry {
    pub source_term: String,
    pub target_term: String,
    pub note: String,
    pub locked: bool,
}

pub fn text_contains_term(text: &str, term: &str) -> bool {
    let needle = term.trim().to_lowercase();
    if needle.is_empty() { return false; }
    let hay = text.to_lowercase();
    let is_ascii = needle.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let mut offset = 0usize;
    while let Some(pos) = hay[offset..].find(&needle) {
        let start = offset + pos;
        let end = start + needle.len();
        if !is_ascii { return true; }
        let left_ok = hay[..start].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric());
        let right_ok = hay[end..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric());
        if left_ok && right_ok { return true; }
        offset = start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub fn filter_matching_glossary(blocks: &[TranslatableBlock], glossary: &[GlossaryPromptEntry]) -> Vec<GlossaryPromptEntry> {
    glossary.iter().filter(|g| blocks.iter().any(|b| text_contains_term(&b.text, &g.source_term))).cloned().collect()
}

pub fn find_locked_glossary_drifts<'a>(
    source: &str,
    translated: &str,
    glossary: &'a [GlossaryPromptEntry],
) -> Vec<&'a GlossaryPromptEntry> {
    glossary
        .iter()
        .filter(|g| g.locked && !g.target_term.trim().is_empty() && text_contains_term(source, &g.source_term) && !translated.contains(g.target_term.trim()))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedTerm {
    pub source_term: String,
    pub target_term: String,
    pub note: String,
}

pub fn parse_glossary_extraction_output(raw: &str) -> Vec<ExtractedTerm> {
    let cleaned = sanitize_llm_output(raw);
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    fn push_term(out: &mut Vec<ExtractedTerm>, seen: &mut HashSet<String>, source: &str, target: &str, note: &str) {
        let (s, t, n) = (unescape_xml(source.trim()), unescape_xml(target.trim()), unescape_xml(note.trim()));
        if !s.is_empty() && !t.is_empty() && seen.insert(s.to_lowercase()) {
            out.push(ExtractedTerm { source_term: s, target_term: t, note: n });
        }
    }

    // 1. XML `<term source="..." target="..." note="..."/>`
    let lower = cleaned.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<term") {
        let after = pos + rel + 5;
        if after >= cleaned.len() || !cleaned.as_bytes()[after].is_ascii_whitespace() { pos = after; continue; }
        let Some(gt) = cleaned[after..].find('>') else { break };
        let attrs = &cleaned[after..after + gt];
        pos = after + gt + 1;
        let src = extract_xml_attr(attrs, "source", false).or_else(|| extract_xml_attr(attrs, "src", false)).unwrap_or_default();
        let tgt = extract_xml_attr(attrs, "target", false).or_else(|| extract_xml_attr(attrs, "translation", false)).unwrap_or_default();
        let note = extract_xml_attr(attrs, "note", false).unwrap_or_default();
        push_term(&mut out, &mut seen, &src, &tgt, &note);
    }
    if !out.is_empty() { return out; }

    // 2. JSON array fallback
    if let (Some(l), Some(r)) = (cleaned.find('['), cleaned.rfind(']')) {
        if l < r {
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&cleaned[l..=r]) {
                for item in arr {
                    let s = item.get("source_term").or_else(|| item.get("source")).and_then(|v| v.as_str()).unwrap_or("");
                    let t = item.get("target_term").or_else(|| item.get("target")).and_then(|v| v.as_str()).unwrap_or("");
                    let n = item.get("note").and_then(|v| v.as_str()).unwrap_or("");
                    push_term(&mut out, &mut seen, s, t, n);
                }
            }
        }
    }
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
    pub chapter_reference: Option<String>,
    pub readonly_context: Vec<ReadonlyContextPair>,
    pub lookahead_sources: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct GlossaryCandidate {
    pub term: String,
    pub count: usize,
    pub sample_sentence: String,
}

#[derive(Debug, Clone)]
pub struct LookupLlmRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub book_title: String,
    pub chapter_title: String,
    pub target_lang: String,
    pub is_sentence: bool,
}

pub type TextDeltaStream = Pin<Box<dyn Stream<Item = Result<String, LlmError>> + Send>>;

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: &'static str,
    content: String,
}

#[derive(Deserialize)]
struct ChatCompletionResp {
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: ChatUsage,
}

#[derive(Deserialize)]
struct ChatChoice {
    #[serde(default)]
    finish_reason: Option<String>,
    #[serde(default)]
    message: ChatMsgContent,
}

#[derive(Deserialize, Default)]
struct ChatMsgContent {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize, Default)]
struct ChatUsage {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
}

#[derive(Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
}

#[derive(Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: ChatMsgContent,
}

fn build_translation_messages(
    blocks: &[TranslatableBlock],
    target_lang: &str,
    glossary: &[GlossaryPromptEntry],
    ctx: &BatchContext,
    custom_system_prompt: Option<&str>,
    repair_instruction: Option<&str>,
) -> Vec<ChatMessage> {
    let mut system = format!(
        "You are a professional literary and technical book translator translating into {target_lang}.\n\
         Output ONLY XML numbered tags in the exact format:\n\
         <t id=\"N\">translated text</t>\n\
         Strict rules:\n\
         1. Translate ONLY the <t id=\"...\"> target blocks in the user message; preserve every input id exactly once (never merge, split, skip, or invent ids).\n\
         2. Keep code identifiers, URLs, and mathematical symbols intact.\n\
         3. Produce natural, idiomatic prose matching the author's tone and full-chapter context.\n\
         4. Do NOT output explanations, markdown fences, or commentary outside <t> tags."
    );
    if let Some(custom) = custom_system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        system.push_str("\n\nAdditional user style instructions:\n");
        system.push_str(custom);
    }

    let bt = ctx.book_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let bd = ctx.book_description.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let ct = ctx.chapter_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if bt.is_some() || bd.is_some() || ct.is_some() {
        system.push_str("\n\n<book_context>\n");
        if let Some(t) = bt { system.push_str(&format!("Title: {t}\n")); }
        if let Some(c) = ct { system.push_str(&format!("Chapter: {c}\n")); }
        if let Some(d) = bd { system.push_str(&format!("Brief: {}\n", d.chars().take(400).collect::<String>())); }
        system.push_str("</book_context>");
    }
    if !glossary.is_empty() {
        system.push_str("\n\n<glossary>\n");
        for g in glossary {
            let lock = if g.locked { " [LOCKED - MUST USE EXACTLY]" } else { "" };
            if g.note.trim().is_empty() {
                system.push_str(&format!("- {} => {}{lock}\n", g.source_term, g.target_term));
            } else {
                system.push_str(&format!("- {} => {} ({}){lock}\n", g.source_term, g.target_term, g.note));
            }
        }
        system.push_str("</glossary>");
    }
    if let Some(ch_ref) = ctx.chapter_reference.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        system.push_str("\n\n<chapter_reference_readonly note=\"Full chapter source for global tone, foreshadowing, and pronoun consistency ONLY. DO NOT translate this section.\">\n");
        system.push_str(ch_ref);
        system.push_str("\n</chapter_reference_readonly>");
    }

    let mut user = String::new();
    if !ctx.readonly_context.is_empty() {
        user.push_str("<context_readonly note=\"Immediately preceding translated paragraphs for pronoun, voice & rhythm continuity only. DO NOT repeat or translate these lines.\">\n");
        for p in &ctx.readonly_context {
            user.push_str(&format!("SRC: {}\nTR: {}\n", p.source, p.translated));
        }
        user.push_str("</context_readonly>\n\n");
    }
    user.push_str("Translate ONLY the following blocks:\n");
    for b in blocks {
        user.push_str(&format!("<t id=\"{}\">{}</t>\n", b.block_index, b.text));
    }
    if !ctx.lookahead_sources.is_empty() {
        user.push_str("\n<lookahead_readonly note=\"Following paragraph(s) for continuity only. DO NOT translate or output tags for these.\">\n");
        for s in &ctx.lookahead_sources { user.push_str(s); user.push('\n'); }
        user.push_str("</lookahead_readonly>\n");
    }
    if let Some(rep) = repair_instruction.map(str::trim).filter(|s| !s.is_empty()) {
        user.push_str("\nCRITICAL CORRECTION REQUIREMENT:\n");
        user.push_str(rep);
        user.push('\n');
    }
    vec![ChatMessage { role: "system", content: system }, ChatMessage { role: "user", content: user }]
}

pub struct LlmClient {
    http: reqwest::Client,
}

impl LlmClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .build()
            .expect("build reqwest rustls client");
        Self { http }
    }

    fn completions_url(base_url: &str) -> String {
        let t = base_url.trim().trim_end_matches('/');
        if t.ends_with("/chat/completions") { t.into() } else { format!("{t}/chat/completions") }
    }

    async fn send_chat(&self, base_url: &str, api_key: &str, body: &serde_json::Value) -> Result<reqwest::Response, LlmError> {
        let mut req = self.http.post(Self::completions_url(base_url)).json(body);
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }
        let resp = req.send().await.map_err(|e| LlmError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
            let text = resp.text().await.unwrap_or_default();
            return Err(classify_http_error(status, &text, retry_after.as_deref()));
        }
        Ok(resp)
    }

    async fn post_completion(&self, base_url: &str, api_key: &str, body: &serde_json::Value) -> Result<(String, String, u32, u32), LlmError> {
        let text = self.send_chat(base_url, api_key, body).await?.text().await.map_err(|e| LlmError::Network(e.to_string()))?;
        let parsed: ChatCompletionResp = serde_json::from_str(&text).map_err(|e| LlmError::InvalidResponse(format!("解析 JSON 失败: {e}")))?;
        let choice = parsed.choices.into_iter().next().ok_or_else(|| LlmError::InvalidResponse("响应缺少 choices[0]".into()))?;
        Ok((
            choice.message.content.unwrap_or_default(),
            choice.finish_reason.unwrap_or_else(|| "stop".into()),
            parsed.usage.prompt_tokens,
            parsed.usage.completion_tokens,
        ))
    }

    pub async fn extract_glossary(
        &self,
        cfg: &ResolvedAiConfig,
        book_title: &str,
        book_description: &str,
        candidates: &[GlossaryCandidate],
    ) -> Result<String, LlmError> {
        let system = format!(
            "You are an expert literary editor preparing a book glossary for translation into {}.\n\
             Select only genuine proper nouns (characters, places, organizations, key domain concepts) \
             from the candidate list and propose consistent, natural translations.\n\
             Output ONLY XML elements of the form:\n\
             <term source=\"Original\" target=\"译名\" note=\"简短说明\"/>\n\
             Skip ordinary common words.",
            cfg.target_lang
        );
        let mut user = format!(
            "Book Title: {book_title}\nDescription: {}\n\nCandidates:\n",
            if book_description.is_empty() { "(none)" } else { book_description }
        );
        for c in candidates {
            user.push_str(&format!("- {} (count: {}) | example: {}\n", c.term, c.count, c.sample_sentence));
        }
        let payload = serde_json::json!({
            "model": cfg.translate_model,
            "messages": [ChatMessage { role: "system", content: system }, ChatMessage { role: "user", content: user }],
            "temperature": 0.2,
        });
        let (raw, _, _, _) = self.post_completion(&cfg.base_url, &cfg.api_key, &payload).await?;
        Ok(raw)
    }

    pub async fn stream_lookup(&self, cfg: &ResolvedAiConfig, req: LookupLlmRequest) -> Result<TextDeltaStream, LlmError> {
        let system = if req.is_sentence {
            format!(
                "你是精读助手，用简洁清晰的 Markdown（目标语言：{}）解析英文长难句：\n\
                 1. **语境意译**：结合上下文给出自然流畅的译文；\n\
                 2. **结构与短语拆解**：用 2–4 条要点点明从句结构、核心短语或文化隐喻。\n\
                 保持精炼，直接输出内容，不要寒暄。",
                req.target_lang
            )
        } else {
            format!(
                "你是精读词典助手，用简洁清晰的 Markdown（目标语言：{}）解释英文单词或短语在当前语境中的含义：\n\
                 1. **音标与词性**（若为词组标明搭配结构）；\n\
                 2. **当前语境释义**（加粗给出最贴切的一句中文义）；\n\
                 3. **简明语境解析 / 常见用法**（1–2 句点到为止）。\n\
                 直接输出内容，不要寒暄。",
                req.target_lang
            )
        };
        let mut user = String::new();
        if !req.book_title.trim().is_empty() { user.push_str(&format!("书籍：{}\n", req.book_title.trim())); }
        if !req.chapter_title.trim().is_empty() { user.push_str(&format!("章节：{}\n", req.chapter_title.trim())); }
        user.push_str(&format!("选中文本：{}\n", req.selected_text.trim()));
        if !req.sentence_context.trim().is_empty() { user.push_str(&format!("所在语境：{}\n", req.sentence_context.trim())); }

        let payload = serde_json::json!({
            "model": cfg.lookup_model,
            "messages": [ChatMessage { role: "system", content: system }, ChatMessage { role: "user", content: user }],
            "temperature": 0.3,
            "stream": true,
        });
        let resp = self.send_chat(&cfg.base_url, &cfg.api_key, &payload).await?;
        let byte_stream = resp.bytes_stream();
        let stream = async_stream::stream! {
            let (mut line_buf, mut think_filter) = (String::new(), StreamingThinkFilter::default());
            tokio::pin!(byte_stream);
            while let Some(chunk) = byte_stream.next().await {
                let bytes = match chunk {
                    Ok(b) => b,
                    Err(e) => { yield Err(LlmError::Network(e.to_string())); return; }
                };
                line_buf.push_str(&String::from_utf8_lossy(&bytes));
                while let Some(nl) = line_buf.find('\n') {
                    let line = line_buf[..nl].trim().to_string();
                    line_buf.drain(..=nl);
                    let Some(data) = line.strip_prefix("data:").map(str::trim).filter(|d| !d.is_empty() && *d != "[DONE]") else { continue };
                    if let Ok(chunk) = serde_json::from_str::<StreamChunk>(data) {
                        if let Some(delta) = chunk.choices.into_iter().next().and_then(|c| c.delta.content) {
                            let filtered = think_filter.push(&delta);
                            if !filtered.is_empty() { yield Ok(filtered); }
                        }
                    }
                }
            }
            let tail = think_filter.finish();
            if !tail.is_empty() { yield Ok(tail); }
        };
        Ok(Box::pin(stream))
    }

    pub async fn test_connection(&self, base_url: &str, api_key: &str, model: &str) -> Result<String, LlmError> {
        let payload = serde_json::json!({
            "model": model,
            "messages": [{"role": "user", "content": "Reply with OK only."}],
            "max_tokens": 16,
            "temperature": 0.0,
        });
        let (raw, _, _, _) = self.post_completion(base_url, api_key, &payload).await?;
        Ok(sanitize_llm_output(if raw.is_empty() { "OK" } else { &raw }))
    }
}

#[derive(Default)]
struct StreamingThinkFilter {
    in_think: bool,
    pending: String,
}

impl StreamingThinkFilter {
    fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            let lower = self.pending.to_ascii_lowercase();
            if self.in_think {
                if let Some(end) = lower.find("</think>") {
                    self.pending.drain(..end + 8);
                    self.in_think = false;
                } else {
                    if self.pending.len() > 8 {
                        let cut = self.pending.floor_char_boundary(self.pending.len() - 8);
                        self.pending.drain(..cut);
                    }
                    break;
                }
            } else if let Some(start) = lower.find("<think>") {
                out.push_str(&self.pending[..start]);
                self.pending.drain(..start + 7);
                self.in_think = true;
            } else {
                if self.pending.len() > 7 {
                    let cut = self.pending.floor_char_boundary(self.pending.len() - 7);
                    out.push_str(&self.pending[..cut]);
                    self.pending.drain(..cut);
                }
                break;
            }
        }
        out
    }

    fn finish(mut self) -> String {
        if self.in_think { String::new() } else { std::mem::take(&mut self.pending) }
    }
}

// ============================================================================
// Bisection Retry + Locked Glossary Mechanical Verification
// ============================================================================

#[derive(Debug, Clone)]
pub struct FailedBlock {
    pub block_index: i32,
    pub reason: String,
}

#[derive(Debug, Default, Clone)]
pub struct BisectedBatchOutcome {
    pub translated: HashMap<i32, String>,
    pub failed: Vec<FailedBlock>,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub bisection_splits: usize,
    pub locked_repairs: usize,
}

#[derive(Debug, Clone)]
pub struct BisectionOptions {
    pub max_bisect_depth: usize,
    pub max_single_retries: usize,
    pub max_transient_retries: usize,
    pub retry_base_delay_ms: u64,
}

impl Default for BisectionOptions {
    fn default() -> Self {
        Self { max_bisect_depth: 4, max_single_retries: 2, max_transient_retries: 3, retry_base_delay_ms: 400 }
    }
}

struct BatchRunner<'a> {
    client: &'a LlmClient,
    cfg: &'a ResolvedAiConfig,
    book_glossary: &'a [GlossaryPromptEntry],
    ctx: &'a BatchContext,
    opts: &'a BisectionOptions,
}

impl<'a> BatchRunner<'a> {
    fn select_prompt_glossary<'b>(&'a self, matched: &'b [GlossaryPromptEntry]) -> &'b [GlossaryPromptEntry]
    where
        'a: 'b,
    {
        if self.book_glossary.len() <= STATIC_GLOSSARY_PREFIX_LIMIT { self.book_glossary } else { matched }
    }

    async fn call_batch(
        &self,
        blocks: &[TranslatableBlock],
        glossary: &[GlossaryPromptEntry],
        frequency_penalty: Option<f32>,
        repair_instruction: Option<&str>,
    ) -> Result<(String, String, u32, u32), LlmError> {
        let messages = build_translation_messages(
            blocks,
            &self.cfg.target_lang,
            glossary,
            self.ctx,
            self.cfg.system_prompt.as_deref(),
            repair_instruction,
        );
        let mut payload = serde_json::json!({
            "model": self.cfg.translate_model,
            "messages": messages,
            "temperature": 0.3,
        });
        if let Some(fp) = frequency_penalty {
            payload["frequency_penalty"] = serde_json::json!(fp);
        }

        let mut attempt = 0usize;
        loop {
            match self.client.post_completion(&self.cfg.base_url, &self.cfg.api_key, &payload).await {
                Ok((raw, finish, inp, out)) => {
                    if finish == "content_filter" && raw.trim().is_empty() {
                        return Err(LlmError::ContentFiltered);
                    }
                    return Ok((raw, finish, inp, out));
                }
                Err(e) if e.is_fatal_circuit_break() || matches!(e, LlmError::ContentFiltered) => return Err(e),
                Err(e) if e.is_retryable() && attempt < self.opts.max_transient_retries => {
                    attempt += 1;
                    let delay_ms = match &e {
                        LlmError::RateLimited { retry_after_secs: Some(secs), .. } if self.opts.retry_base_delay_ms > 20 => {
                            secs.saturating_mul(1000)
                        }
                        LlmError::RateLimited { .. } => self.opts.retry_base_delay_ms.saturating_mul(1u64 << attempt.min(5)),
                        _ => self.opts.retry_base_delay_ms.saturating_mul(1u64 << attempt.min(4)),
                    };
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn run_slice<'b>(
        &'b self,
        blocks: &'b [TranslatableBlock],
        depth: usize,
        single_attempt: usize,
        frequency_penalty: Option<f32>,
        outcome: &'b mut BisectedBatchOutcome,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'b>> {
        Box::pin(async move {
            if blocks.is_empty() { return Ok(()); }
            let matched = filter_matching_glossary(blocks, self.book_glossary);
            let prompt_glossary = self.select_prompt_glossary(&matched);

            let (raw, finish_reason, inp, out) = match self.call_batch(blocks, prompt_glossary, frequency_penalty, None).await {
                Err(LlmError::ContentFiltered) => {
                    if blocks.len() == 1 {
                        outcome.failed.push(FailedBlock { block_index: blocks[0].block_index, reason: "内容触发上游安全过滤 (content_filter)".into() });
                        return Ok(());
                    }
                    return self.bisect(blocks, depth, frequency_penalty, outcome).await;
                }
                Err(e) => return Err(e),
                Ok(r) => r,
            };
            outcome.input_tokens = outcome.input_tokens.saturating_add(inp);
            outcome.output_tokens = outcome.output_tokens.saturating_add(out);

            if finish_reason == "content_filter" && blocks.len() == 1 {
                outcome.failed.push(FailedBlock { block_index: blocks[0].block_index, reason: "内容触发上游安全过滤 (content_filter)".into() });
                return Ok(());
            }

            let expected_ids: HashSet<i32> = blocks.iter().map(|b| b.block_index).collect();
            let parsed = parse_xml_translation_tags(&raw, &expected_ids);
            let (mut saw_degen, mut missing) = (false, Vec::new());

            for block in blocks {
                let Some(tr_text) = parsed.get(&block.block_index) else {
                    missing.push(block.clone());
                    continue;
                };
                if detect_degeneration(&block.text, tr_text) {
                    saw_degen = true;
                    missing.push(block.clone());
                    continue;
                }
                if is_untranslated_echo(&block.text, tr_text, &self.cfg.target_lang) {
                    missing.push(block.clone());
                    continue;
                }

                let mut final_text = tr_text.clone();
                let drifts = find_locked_glossary_drifts(&block.text, &final_text, &matched);
                if !drifts.is_empty() {
                    let enforced = drifts
                        .iter()
                        .map(|g| format!("\"{}\" MUST be translated verbatim as \"{}\"", g.source_term, g.target_term))
                        .collect::<Vec<_>>()
                        .join("; ");
                    let repair = format!("Previous draft violated locked glossary terms. Re-translate block {} strictly using: {enforced}.", block.block_index);
                    // Preserve static prompt_glossary prefix for prompt cache hits during repair!
                    match self.call_batch(std::slice::from_ref(block), prompt_glossary, frequency_penalty, Some(&repair)).await {
                        Ok((r_raw, _, r_in, r_out)) => {
                            outcome.input_tokens = outcome.input_tokens.saturating_add(r_in);
                            outcome.output_tokens = outcome.output_tokens.saturating_add(r_out);
                            let one: HashSet<i32> = [block.block_index].into();
                            if let Some(fixed) = parse_xml_translation_tags(&r_raw, &one).remove(&block.block_index) {
                                if !detect_degeneration(&block.text, &fixed) {
                                    final_text = fixed;
                                    outcome.locked_repairs += 1;
                                }
                            }
                        }
                        Err(e) if e.is_fatal_circuit_break() => return Err(e),
                        Err(_) => {}
                    }
                }
                outcome.translated.insert(block.block_index, final_text);
            }

            if missing.is_empty() { return Ok(()); }

            let next_fp = if saw_degen {
                Some(match frequency_penalty { None => 0.25, Some(p) if p < 0.4 => 0.5, Some(p) => (p + 0.2).min(1.0) })
            } else {
                frequency_penalty
            };

            if missing.len() == 1 {
                if single_attempt < self.opts.max_single_retries {
                    return self.run_slice(&missing, depth, single_attempt + 1, next_fp, outcome).await;
                }
                let reason = if saw_degen {
                    "译文退化复读，重试后仍未恢复"
                } else if finish_reason == "content_filter" {
                    "内容触发上游安全过滤 (content_filter)"
                } else if finish_reason == "length" {
                    "单段输出超长截断 (length)"
                } else {
                    "模型未能按 <t id> 格式输出有效译文"
                };
                outcome.failed.push(FailedBlock { block_index: missing[0].block_index, reason: reason.into() });
                return Ok(());
            }

            if depth >= self.opts.max_bisect_depth {
                for b in missing {
                    outcome.failed.push(FailedBlock { block_index: b.block_index, reason: "超过最大拆批重试深度".into() });
                }
                return Ok(());
            }
            self.bisect(&missing, depth, next_fp, outcome).await
        })
    }

    async fn bisect(
        &self,
        blocks: &[TranslatableBlock],
        depth: usize,
        fp: Option<f32>,
        outcome: &mut BisectedBatchOutcome,
    ) -> Result<(), LlmError> {
        outcome.bisection_splits += 1;
        let mid = blocks.len() / 2;
        self.run_slice(&blocks[..mid], depth + 1, 0, fp, outcome).await?;
        self.run_slice(&blocks[mid..], depth + 1, 0, fp, outcome).await
    }
}

pub async fn translate_batch_with_bisection(
    client: &LlmClient,
    cfg: &ResolvedAiConfig,
    blocks: &[TranslatableBlock],
    book_glossary: &[GlossaryPromptEntry],
    ctx: &BatchContext,
    opts: &BisectionOptions,
) -> Result<BisectedBatchOutcome, LlmError> {
    let mut outcome = BisectedBatchOutcome::default();
    let runner = BatchRunner { client, cfg, book_glossary, ctx, opts };
    runner.run_slice(blocks, 0, 0, None, &mut outcome).await?;
    Ok(outcome)
}

// ============================================================================
// AI Settings HTTP API (Admin Global & Per-User Personal Override)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfigDto {
    pub configured: bool,
    pub base_url: String,
    pub api_key_masked: String,
    pub has_api_key: bool,
    pub translate_model: String,
    pub lookup_model: Option<String>,
    pub target_lang: String,
    pub system_prompt: Option<String>,
    pub prompt_version: i32,
    pub updated_at: Option<DateTime<Utc>>,
}

impl AiConfigDto {
    fn unconfigured() -> Self {
        Self {
            configured: false,
            base_url: "https://api.openai.com/v1".into(),
            api_key_masked: String::new(),
            has_api_key: false,
            translate_model: "gpt-4o-mini".into(),
            lookup_model: None,
            target_lang: DEFAULT_TARGET_LANG.into(),
            system_prompt: None,
            prompt_version: 1,
            updated_at: None,
        }
    }

    fn from_row(m: AiConfigRow, secret_key: &[u8; 32]) -> AppResult<Self> {
        let plain = decrypt_api_key(secret_key, &m.api_key_encrypted)?;
        Ok(Self {
            configured: true,
            base_url: m.base_url,
            api_key_masked: mask_api_key(&plain),
            has_api_key: !plain.is_empty(),
            translate_model: m.translate_model,
            lookup_model: m.lookup_model,
            target_lang: m.target_lang,
            system_prompt: m.system_prompt,
            prompt_version: m.prompt_version,
            updated_at: Some(m.updated_at),
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct AiConfigPatch {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub translate_model: Option<String>,
    pub lookup_model: Option<String>,
    pub target_lang: Option<String>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserAiConfigRequest {
    pub enabled: bool,
    #[serde(flatten)]
    pub patch: AiConfigPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserAiSettingsResponse {
    pub use_personal_override: bool,
    pub personal: Option<AiConfigDto>,
    pub global_configured: bool,
    pub global_translate_model: Option<String>,
    pub global_lookup_model: Option<String>,
    pub global_target_lang: String,
    pub effective_source: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct TestAiConfigRequest {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TestAiConnectionResponse {
    pub ok: bool,
    pub latency_ms: u64,
    pub model: String,
    pub reply_preview: String,
    pub error: Option<String>,
}

fn validate_base_url(url: &str) -> AppResult<String> {
    let t = url.trim().trim_end_matches('/');
    if t.is_empty() || (!t.starts_with("http://") && !t.starts_with("https://")) {
        return Err(AppError::BadRequest("Base URL 必须以 http:// 或 https:// 开头".into()));
    }
    Ok(t.into())
}

async fn upsert_ai_config(
    state: &AppState,
    scope: &str,
    user_id: Option<&str>,
    req: AiConfigPatch,
    allow_fallback: bool,
) -> AppResult<AiConfigRow> {
    let existing = load_ai_row(&state.db, scope, user_id).await?;
    let raw_url = req
        .base_url
        .as_deref()
        .or_else(|| allow_fallback.then(|| existing.as_ref().map(|e| e.base_url.as_str())).flatten())
        .unwrap_or("");
    let base_url = validate_base_url(raw_url)?;
    let translate_model = req
        .translate_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| allow_fallback.then(|| existing.as_ref().map(|e| e.translate_model.as_str())).flatten())
        .ok_or_else(|| AppError::BadRequest("翻译模型名称不能为空".into()))?
        .to_string();
    let lookup_model = req.lookup_model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let target_lang = req.target_lang.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DEFAULT_TARGET_LANG).to_string();
    let system_prompt = req.system_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let now = Utc::now();

    let (id, prompt_version, api_key_encrypted) = match &existing {
        Some(ex) => {
            let ver = if ex.system_prompt != system_prompt { ex.prompt_version + 1 } else { ex.prompt_version };
            let enc = if req.clear_api_key {
                String::new()
            } else if let Some(k) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                encrypt_api_key(&state.config.secret_key, k)?
            } else {
                ex.api_key_encrypted.clone()
            };
            sqlx::query(
                "UPDATE ai_configs SET base_url = ?, api_key_encrypted = ?, translate_model = ?, lookup_model = ?, target_lang = ?, system_prompt = ?, prompt_version = ?, updated_at = ? WHERE id = ?",
            )
            .bind(&base_url).bind(&enc).bind(&translate_model).bind(&lookup_model).bind(&target_lang).bind(&system_prompt).bind(ver).bind(now).bind(&ex.id)
            .execute(&state.db)
            .await?;
            (ex.id.clone(), ver, enc)
        }
        None => {
            let id = Uuid::now_v7().to_string();
            let enc = if req.clear_api_key { String::new() } else { encrypt_api_key(&state.config.secret_key, req.api_key.as_deref().unwrap_or(""))? };
            sqlx::query(
                "INSERT INTO ai_configs (id, scope, user_id, base_url, api_key_encrypted, translate_model, lookup_model, target_lang, system_prompt, prompt_version, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?)",
            )
            .bind(&id).bind(scope).bind(user_id).bind(&base_url).bind(&enc).bind(&translate_model).bind(&lookup_model).bind(&target_lang).bind(&system_prompt).bind(now)
            .execute(&state.db)
            .await?;
            (id, 1, enc)
        }
    };

    Ok(AiConfigRow { id, base_url, api_key_encrypted, translate_model, lookup_model, target_lang, system_prompt, prompt_version, updated_at: now })
}

pub async fn get_admin_ai_config(State(state): State<AppState>, AdminUser(_): AdminUser) -> AppResult<Json<AiConfigDto>> {
    let dto = match load_ai_row(&state.db, "global", None).await? {
        Some(r) => AiConfigDto::from_row(r, &state.config.secret_key)?,
        None => AiConfigDto::unconfigured(),
    };
    Ok(Json(dto))
}

pub async fn update_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<AiConfigPatch>,
) -> AppResult<Json<AiConfigDto>> {
    let saved = upsert_ai_config(&state, "global", None, req, false).await?;
    Ok(Json(AiConfigDto::from_row(saved, &state.config.secret_key)?))
}

pub async fn test_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<TestAiConfigRequest>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let saved = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    run_connection_test(&state, req, saved).await
}

async fn build_user_ai_settings_response(state: &AppState, user_id: &str) -> AppResult<UserAiSettingsResponse> {
    let personal_row = load_ai_row(&state.db, "user", Some(user_id)).await?;
    let global_row = load_ai_row(&state.db, "global", None).await?;
    let personal = personal_row.map(|m| AiConfigDto::from_row(m, &state.config.secret_key)).transpose()?;
    let use_personal_override = personal.is_some();
    let global_configured = global_row.is_some();
    let effective_source = if use_personal_override { "personal" } else if global_configured { "global" } else { "none" }.into();
    Ok(UserAiSettingsResponse {
        use_personal_override,
        personal,
        global_configured,
        global_translate_model: global_row.as_ref().map(|g| g.translate_model.clone()),
        global_lookup_model: global_row.as_ref().and_then(|g| g.lookup_model.clone()),
        global_target_lang: global_row.map_or_else(|| DEFAULT_TARGET_LANG.into(), |g| g.target_lang),
        effective_source,
    })
}

pub async fn get_user_ai_config(State(state): State<AppState>, AuthUser(user): AuthUser) -> AppResult<Json<UserAiSettingsResponse>> {
    Ok(Json(build_user_ai_settings_response(&state, &user.id).await?))
}

pub async fn update_user_ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpdateUserAiConfigRequest>,
) -> AppResult<Json<UserAiSettingsResponse>> {
    if !req.enabled {
        sqlx::query("DELETE FROM ai_configs WHERE scope = 'user' AND user_id = ?")
            .bind(&user.id)
            .execute(&state.db)
            .await?;
    } else {
        upsert_ai_config(&state, "user", Some(&user.id), req.patch, true).await?;
    }
    Ok(Json(build_user_ai_settings_response(&state, &user.id).await?))
}

pub async fn test_user_ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<TestAiConfigRequest>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let saved = resolve_effective_ai_config(&state.db, &state.config.secret_key, Some(&user.id)).await?;
    run_connection_test(&state, req, saved).await
}

async fn run_connection_test(
    state: &AppState,
    req: TestAiConfigRequest,
    saved: Option<ResolvedAiConfig>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let base_url = match req.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => validate_base_url(u)?,
        None => saved.as_ref().map(|c| c.base_url.clone()).ok_or_else(|| AppError::BadRequest("请提供 Base URL 或先保存 AI 配置".into()))?,
    };
    let model = req
        .model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        .or_else(|| saved.as_ref().map(|c| c.translate_model.clone()))
        .ok_or_else(|| AppError::BadRequest("请提供测试模型名称".into()))?;
    let api_key = req
        .api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        .or_else(|| saved.map(|c| c.api_key))
        .unwrap_or_default();

    let start = Instant::now();
    let res = state.llm.test_connection(&base_url, &api_key, &model).await;
    let latency_ms = start.elapsed().as_millis() as u64;
    Ok(Json(match res {
        Ok(reply) => TestAiConnectionResponse { ok: true, latency_ms, model, reply_preview: reply.chars().take(120).collect(), error: None },
        Err(e) => TestAiConnectionResponse { ok: false, latency_ms, model, reply_preview: String::new(), error: Some(e.to_string()) },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_api_key_roundtrip_and_masking() {
        let key = [7u8; 32];
        let raw = "sk-proj-1234567890abcdef";
        let (enc1, enc2) = (encrypt_api_key(&key, raw).unwrap(), encrypt_api_key(&key, raw).unwrap());
        assert_ne!(enc1, enc2);
        assert!(enc1.starts_with("v1:") && !enc1.contains("sk-proj"));
        assert_eq!(decrypt_api_key(&key, &enc1).unwrap(), raw);
        assert!(decrypt_api_key(&[8u8; 32], &enc1).is_err());
        assert_eq!(encrypt_api_key(&key, "").unwrap(), "");
        assert_eq!(mask_api_key(raw), "sk-p****cdef");
        assert_eq!(mask_api_key("short"), "****");
        assert_eq!(mask_api_key(""), "");
    }

    #[test]
    fn strips_think_tags_fences_and_parses_xml_tags_with_partial_salvage() {
        let raw = "<think>\nThinking...\n</think>\n```xml\n<t id=\"0\">第一章 —— 盐渍地平线</t>\n<t id=\"1\">黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&amp;D 味道。</t>\n<t id=\"999\">幻觉段</t>\n<t id=\"2\">被截断...";
        let expected: HashSet<i32> = [0, 1, 2].into();
        let parsed = parse_xml_translation_tags(raw, &expected);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[&0], "第一章 —— 盐渍地平线");
        assert_eq!(parsed[&1], "黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&D 味道。");
        assert!(!parsed.contains_key(&999) && !parsed.contains_key(&2));
    }

    #[test]
    fn detects_degeneration_and_classifies_429_vs_quota() {
        assert!(detect_degeneration("Short sentence here.", &"重复的幻觉片段。".repeat(12)));
        assert!(!detect_degeneration("Before dawn broke over Solis Basin, the wind carried a faint mineral scent.", "黎明前，索利斯盆地上空的风携着淡淡的矿石气息掠过石廊。"));
        let rl = classify_http_error(429, r#"{"error":{"code":"rate_limit_exceeded","message":"Too many requests"}}"#, Some("15"));
        assert!(matches!(rl, LlmError::RateLimited { retry_after_secs: Some(15), .. }) && rl.is_retryable() && !rl.is_fatal_circuit_break());
        let quota = classify_http_error(429, r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#, None);
        assert!(matches!(quota, LlmError::InsufficientQuota { .. }) && quota.is_fatal_circuit_break() && !quota.is_retryable());
    }

    #[test]
    fn streaming_think_filter_strips_across_chunk_boundaries() {
        let mut f = StreamingThinkFilter::default();
        let mut acc = String::new();
        for p in ["<thi", "nk>secret ", "thoughts</th", "ink>Hello ", "world!"] { acc.push_str(&f.push(p)); }
        acc.push_str(&f.finish());
        assert_eq!(acc, "Hello world!");
    }

    #[tokio::test]
    async fn bisection_handles_truncation_degeneration_and_locked_glossary_repair() {
        use axum::{routing::post, Router};
        let app = Router::new().route("/chat/completions", post(|Json(body): Json<serde_json::Value>| async move {
            let user_msg = body["messages"][1]["content"].as_str().unwrap_or("");
            let is_repair = user_msg.contains("CRITICAL CORRECTION");
            let has_penalty = body.get("frequency_penalty").is_some();
            let mut blocks = Vec::new();
            let mut rest = user_msg;
            while let Some(i) = rest.find("<t id=\"") {
                rest = &rest[i + 7..];
                let id_end = rest.find('"').unwrap();
                let id: i32 = rest[..id_end].parse().unwrap();
                let gt = rest.find('>').unwrap();
                let close = rest.find("</t>").unwrap();
                blocks.push((id, rest[gt + 1..close].to_string()));
                rest = &rest[close + 4..];
            }
            let (out_blocks, finish) = if blocks.len() > 1 { (&blocks[..blocks.len() / 2], "length") } else { (&blocks[..], "stop") };
            let mut xml = String::from("<think>ok</think>\n```xml\n");
            for (id, text) in out_blocks {
                let tr = if !has_penalty && *id == 1 {
                    "退化复读片段。".repeat(12)
                } else if !is_repair && text.contains("Solis Basin") {
                    format!("译文：{text}（漂移译名）")
                } else {
                    format!("译文：{}", text.replace("Solis Basin", "索利斯盆地"))
                };
                xml.push_str(&format!("<t id=\"{id}\">{tr}</t>\n"));
            }
            if finish == "stop" { xml.push_str("```"); }
            Json(serde_json::json!({
                "choices": [{"finish_reason": finish, "message": {"content": xml}}],
                "usage": {"prompt_tokens": 50, "completion_tokens": 40}
            }))
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap(); });

        let client = LlmClient::new();
        let cfg = ResolvedAiConfig {
            base_url: format!("http://{addr}"), api_key: String::new(),
            translate_model: "mock".into(), lookup_model: "mock".into(),
            target_lang: "zh-CN".into(), system_prompt: None, prompt_version: 1, profile_hash: "0123456789abcdef".into(),
        };
        let blocks = vec![
            TranslatableBlock { block_index: 0, source_hash: "h0".into(), text: "Mira arrived at Solis Basin.".into() },
            TranslatableBlock { block_index: 1, source_hash: "h1".into(), text: "Master Vaelen checked the lens.".into() },
            TranslatableBlock { block_index: 2, source_hash: "h2".into(), text: "The desert night grew quiet.".into() },
        ];
        let glossary = vec![GlossaryPromptEntry { source_term: "Solis Basin".into(), target_term: "索利斯盆地".into(), note: "地名".into(), locked: true }];
        let opts = BisectionOptions { retry_base_delay_ms: 5, ..Default::default() };

        let out = translate_batch_with_bisection(&client, &cfg, &blocks, &glossary, &BatchContext::default(), &opts).await.unwrap();
        assert_eq!(out.failed.len(), 0);
        assert_eq!(out.translated.len(), 3);
        assert!(out.bisection_splits >= 1);
        assert_eq!(out.locked_repairs, 1);
        assert!(out.translated[&0].contains("索利斯盆地"));
    }

    #[test]
    fn translation_messages_include_book_context_sliding_window_and_lookahead() {
        let blocks = vec![TranslatableBlock { block_index: 5, source_hash: "h5".into(), text: "Mira checked the lens.".into() }];
        let glossary = vec![GlossaryPromptEntry { source_term: "lens".into(), target_term: "镜片".into(), note: String::new(), locked: true }];
        let ctx = BatchContext {
            book_title: Some("The Glass Meridian".into()),
            book_description: Some("A quiet astronomical novel.".into()),
            chapter_title: Some("Chapter 1 · The Salt Horizon".into()),
            chapter_reference: Some("Before dawn. Mira checked the lens. The bell struck four.".into()),
            readonly_context: vec![ReadonlyContextPair { source: "Before dawn.".into(), translated: "黎明前。".into() }],
            lookahead_sources: vec!["The bell struck four.".into()],
        };
        let msgs = build_translation_messages(&blocks, "zh-CN", &glossary, &ctx, Some("文学克制风格"), None);
        assert!(msgs[0].content.contains("文学克制风格") && msgs[0].content.contains("<book_context>") && msgs[0].content.contains("<glossary>") && msgs[0].content.contains("<chapter_reference_readonly"));
        assert!(msgs[1].content.contains("<context_readonly") && msgs[1].content.contains("<lookahead_readonly") && msgs[1].content.contains("The bell struck four."));
    }
}
