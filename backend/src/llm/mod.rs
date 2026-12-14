//! LLM Seam (`trait LlmAdapter`), OpenAI-Compatible adapter, FakeLlmAdapter for tests,
//! AES-256-GCM API key encryption, XML `<t id="N">` batch protocol, `<think>` sanitizer,
//! degeneration detection, bisection retry, 429/quota error classification, and AI Settings API.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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
use sea_orm::{ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser};
use crate::entities::ai_configs;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const ENC_PREFIX: &str = "v1:";
const DEFAULT_TARGET_LANG: &str = "zh-CN";
const MAX_RETRY_AFTER_SECS: u64 = 120;

// ============================================================================
// AES-256-GCM API Key Encryption & Masking
// ============================================================================

fn derive_aes_key(master_secret: &[u8; 32]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"lecto-ai-api-key-aes256gcm-v1:");
    hasher.update(master_secret);
    hasher.finalize().into()
}

pub fn encrypt_api_key(master_secret: &[u8; 32], plaintext: &str) -> AppResult<String> {
    let trimmed = plaintext.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let key = derive_aes_key(master_secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| AppError::internal(format!("初始化 AES-GCM 失败: {e}")))?;

    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(nonce, trimmed.as_bytes())
        .map_err(|e| AppError::internal(format!("加密 API Key 失败: {e}")))?;

    let mut payload = Vec::with_capacity(12 + ciphertext.len());
    payload.extend_from_slice(&nonce_bytes);
    payload.extend_from_slice(&ciphertext);
    Ok(format!("{ENC_PREFIX}{}", B64.encode(payload)))
}

pub fn decrypt_api_key(master_secret: &[u8; 32], stored: &str) -> AppResult<String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let encoded = trimmed
        .strip_prefix(ENC_PREFIX)
        .ok_or_else(|| AppError::internal("不支持的 API Key 密文格式"))?;
    let payload = B64
        .decode(encoded)
        .map_err(|e| AppError::internal(format!("解码 API Key 密文失败: {e}")))?;
    if payload.len() <= 12 {
        return Err(AppError::internal("API Key 密文长度非法"));
    }

    let (nonce_bytes, ciphertext) = payload.split_at(12);
    let key = derive_aes_key(master_secret);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| AppError::internal(format!("初始化 AES-GCM 失败: {e}")))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
        .map_err(|_| AppError::internal("解密 API Key 失败（密钥可能已变更）"))?;

    String::from_utf8(plain).map_err(|e| AppError::internal(format!("API Key 非 UTF-8: {e}")))
}

pub fn mask_api_key(plaintext: &str) -> String {
    let chars: Vec<char> = plaintext.trim().chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

pub fn compute_profile_hash(target_lang: &str, translate_model: &str, prompt_version: i32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("{target_lang}|{translate_model}|v{prompt_version}").as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..16].to_string()
}

// ============================================================================
// Resolved AI Config
// ============================================================================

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
    pub source: String, // "personal" | "global"
}

fn model_to_resolved(
    m: ai_configs::Model,
    secret_key: &[u8; 32],
    source: &str,
) -> AppResult<ResolvedAiConfig> {
    let api_key = decrypt_api_key(secret_key, &m.api_key_encrypted)?;
    let target_lang = if m.target_lang.trim().is_empty() {
        DEFAULT_TARGET_LANG.to_string()
    } else {
        m.target_lang.trim().to_string()
    };
    let lookup_model = m
        .lookup_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| m.translate_model.clone());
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
        source: source.to_string(),
    })
}

pub async fn resolve_global_ai_config(
    db: &DatabaseConnection,
    secret_key: &[u8; 32],
) -> AppResult<Option<ResolvedAiConfig>> {
    let global = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("global"))
        .one(db)
        .await?;
    match global {
        Some(m) => Ok(Some(model_to_resolved(m, secret_key, "global")?)),
        None => Ok(None),
    }
}

pub async fn resolve_effective_ai_config(
    db: &DatabaseConnection,
    secret_key: &[u8; 32],
    user_id: Option<&str>,
) -> AppResult<Option<ResolvedAiConfig>> {
    if let Some(uid) = user_id {
        if let Some(personal) = ai_configs::Entity::find()
            .filter(ai_configs::Column::Scope.eq("user"))
            .filter(ai_configs::Column::UserId.eq(uid))
            .one(db)
            .await?
        {
            return Ok(Some(model_to_resolved(personal, secret_key, "personal")?));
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
    RateLimited {
        retry_after_secs: Option<u64>,
        message: String,
    },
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
    /// Fatal errors that must immediately circuit-break without retrying (e.g. billing/auth).
    pub fn is_fatal_circuit_break(&self) -> bool {
        matches!(
            self,
            LlmError::InsufficientQuota { .. } | LlmError::AuthOrModelError { .. }
        )
    }

    /// Transient errors that should back off and retry.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            LlmError::RateLimited { .. } | LlmError::Transient { .. } | LlmError::Network(_)
        )
    }

    pub fn code(&self) -> &'static str {
        match self {
            LlmError::InsufficientQuota { .. } => "INSUFFICIENT_QUOTA",
            LlmError::AuthOrModelError { .. } => "AUTH_OR_MODEL_ERROR",
            LlmError::RateLimited { .. } => "RATE_LIMITED",
            LlmError::Transient { .. } => "UPSTREAM_TRANSIENT",
            LlmError::Network(_) => "NETWORK_ERROR",
            LlmError::ContentFiltered => "CONTENT_FILTERED",
            LlmError::InvalidResponse(_) => "INVALID_RESPONSE",
        }
    }
}

pub fn parse_retry_after_header(value: Option<&str>) -> Option<u64> {
    let raw = value?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs.clamp(1, MAX_RETRY_AFTER_SECS));
    }
    if let Ok(secs_f) = raw.parse::<f64>() {
        if secs_f.is_finite() && secs_f > 0.0 {
            return Some((secs_f.ceil() as u64).clamp(1, MAX_RETRY_AFTER_SECS));
        }
    }
    None
}

/// Distinguishes temporary 429 rate limits (with Retry-After) from permanent quota exhaustion
/// and auth/model errors across OpenAI, DeepSeek, Gemini, OpenRouter, and Ollama endpoints.
pub fn classify_http_error(status: u16, body: &str, retry_after_header: Option<&str>) -> LlmError {
    let (err_code, err_type, err_msg) = extract_openai_error_fields(body);
    let combined = format!(
        "{} {} {}",
        err_code.to_ascii_lowercase(),
        err_type.to_ascii_lowercase(),
        err_msg.to_ascii_lowercase()
    );
    let summary = if err_msg.trim().is_empty() {
        body.chars().take(240).collect::<String>()
    } else {
        err_msg
    };

    if status == 402 {
        return LlmError::InsufficientQuota { message: summary };
    }
    if status == 429 {
        let is_quota = combined.contains("insufficient_quota")
            || combined.contains("credit_balance")
            || combined.contains("insufficient balance")
            || combined.contains("billing_hard_limit")
            || combined.contains("quota_exceeded")
            || combined.contains("exceeded your current quota")
            || combined.contains("out of credits");
        if is_quota {
            return LlmError::InsufficientQuota { message: summary };
        }
        return LlmError::RateLimited {
            retry_after_secs: parse_retry_after_header(retry_after_header),
            message: summary,
        };
    }
    if status == 401 || status == 403 || status == 404 {
        return LlmError::AuthOrModelError {
            status,
            message: summary,
        };
    }
    if status == 408 || status >= 500 {
        return LlmError::Transient {
            status,
            message: summary,
        };
    }
    if combined.contains("content_filter") || combined.contains("safety") {
        return LlmError::ContentFiltered;
    }
    LlmError::InvalidResponse(format!("HTTP {status}: {summary}"))
}

fn extract_openai_error_fields(body: &str) -> (String, String, String) {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        let err = val.get("error").unwrap_or(&val);
        let code = err
            .get("code")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let kind = err
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        return (code, kind, msg);
    }
    (String::new(), String::new(), body.to_string())
}

// ============================================================================
// Output Sanitizer, XML `<t id="N">` Parser & Degeneration Detector
// ============================================================================

/// Strips `<think>...</think>` blocks (including unclosed trailing `<think>`),
/// as well as outer Markdown code fences (` ```xml ... ``` `).
pub fn sanitize_llm_output(raw: &str) -> String {
    let mut cleaned = strip_think_tags(raw);
    let trimmed = cleaned.trim();
    if trimmed.starts_with("```") {
        // Drop first fence line
        if let Some(first_nl) = trimmed.find('\n') {
            let after_open = &trimmed[first_nl + 1..];
            let body = if let Some(close_idx) = after_open.rfind("```") {
                &after_open[..close_idx]
            } else {
                after_open
            };
            cleaned = body.to_string();
        }
    }
    cleaned.trim().to_string()
}

fn strip_think_tags(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while cursor < input.len() {
        if let Some(rel_start) = lower[cursor..].find("<think") {
            let start = cursor + rel_start;
            // Verify `<think>` or `<think ...>`
            if let Some(rel_gt) = lower[start..].find('>') {
                let tag_slice = &lower[start + 6..start + rel_gt];
                let valid_open = tag_slice.is_empty()
                    || tag_slice.starts_with(|c: char| c.is_ascii_whitespace());
                if valid_open {
                    out.push_str(&input[cursor..start]);
                    let after_open = start + rel_gt + 1;
                    if let Some(rel_end) = lower[after_open..].find("</think>") {
                        cursor = after_open + rel_end + "</think>".len();
                    } else {
                        // Unclosed <think> truncated at end: drop everything after it
                        cursor = input.len();
                    }
                    continue;
                }
            }
            out.push_str(&input[cursor..start + 6]);
            cursor = start + 6;
        } else {
            out.push_str(&input[cursor..]);
            break;
        }
    }
    out
}

fn unescape_basic_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parses XML numbered translation blocks `<t id="N">...</t>`.
/// Tolerates quotes/backslashes/newlines inside text, strips `<think>` and Markdown fences,
/// salvages all closed tags even if output was truncated at the tail, and rejects hallucinated IDs.
pub fn parse_xml_translation_tags(
    raw: &str,
    expected_ids: &HashSet<i32>,
) -> HashMap<i32, String> {
    let cleaned = sanitize_llm_output(raw);
    let lower = cleaned.to_ascii_lowercase();
    let bytes = cleaned.as_bytes();
    let mut results = HashMap::new();
    let mut pos = 0usize;

    while pos < cleaned.len() {
        let Some(rel_open) = lower[pos..].find("<t") else {
            break;
        };
        let open_start = pos + rel_open;
        let after_lt_t = open_start + 2;
        if after_lt_t >= bytes.len()
            || !bytes[after_lt_t].is_ascii_whitespace()
        {
            pos = after_lt_t;
            continue;
        }

        let Some(rel_gt) = cleaned[after_lt_t..].find('>') else {
            break;
        };
        let attr_str = &cleaned[after_lt_t..after_lt_t + rel_gt];
        let content_start = after_lt_t + rel_gt + 1;

        let Some(block_id) = parse_id_attribute(attr_str) else {
            pos = content_start;
            continue;
        };

        let Some(rel_close) = lower[content_start..].find("</t>") else {
            // Unclosed tag (likely truncated due to max_tokens); stop without recording partial text
            break;
        };
        let content_end = content_start + rel_close;
        pos = content_end + "</t>".len();

        if !expected_ids.contains(&block_id) {
            continue;
        }

        let body = unescape_basic_xml_entities(cleaned[content_start..content_end].trim());
        if !body.is_empty() {
            results.insert(block_id, body);
        }
    }

    results
}

fn parse_id_attribute(attrs: &str) -> Option<i32> {
    let lower = attrs.to_ascii_lowercase();
    let id_pos = lower.find("id")?;
    let rest = attrs[id_pos + 2..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let val = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next()?
    } else if let Some(quoted) = rest.strip_prefix('\'') {
        quoted.split('\'').next()?
    } else {
        rest.split(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .next()?
    };
    val.trim().parse::<i32>().ok()
}

/// Detects LLM generation degeneration (infinite repetition loops / severe length explosion).
pub fn detect_degeneration(source: &str, translated: &str) -> bool {
    let src_chars = source.chars().count();
    let tr_chars: Vec<char> = translated.chars().collect();
    let tr_len = tr_chars.len();

    if tr_len == 0 {
        return true;
    }

    // 1. Length explosion guard
    if src_chars >= 12 && tr_len > src_chars.saturating_mul(4).saturating_add(140) {
        return true;
    }

    // 2. Repeated phrase / n-gram loop detection
    if tr_len >= 48 {
        for ngram in [6usize, 10, 16] {
            if tr_len < ngram * 4 {
                continue;
            }
            // Check consecutive repeats (e.g. "等等等等" / "好的好的好的好的")
            let mut consecutive = 1usize;
            let mut i = ngram;
            while i + ngram <= tr_len {
                if tr_chars[i - ngram..i] == tr_chars[i..i + ngram] {
                    consecutive += 1;
                    if consecutive >= 4 {
                        return true;
                    }
                    i += ngram;
                } else {
                    consecutive = 1;
                    i += 1;
                }
            }

            // Check high global frequency of any single n-gram
            let mut counts: HashMap<&[char], usize> = HashMap::new();
            let mut max_count = 0usize;
            let mut idx = 0usize;
            while idx + ngram <= tr_len {
                let slice = &tr_chars[idx..idx + ngram];
                // Skip all-whitespace slices
                if !slice.iter().all(|c| c.is_whitespace()) {
                    let c = counts.entry(slice).or_insert(0);
                    *c += 1;
                    if *c > max_count {
                        max_count = *c;
                    }
                }
                idx += ngram;
            }
            let total_chunks = tr_len / ngram;
            if max_count >= 6 && (max_count * 100) >= total_chunks.max(1) * 45 {
                return true;
            }
        }
    }

    false
}

/// Checks whether a long English passage was echoed verbatim without translation into Chinese.
pub fn is_untranslated_echo(source: &str, translated: &str, target_lang: &str) -> bool {
    if !target_lang.to_ascii_lowercase().starts_with("zh") {
        return false;
    }
    let src_trim = source.trim();
    let tr_trim = translated.trim();
    if src_trim.chars().count() < 40 {
        return false;
    }
    let has_cjk = tr_trim.chars().any(is_cjk_char);
    if has_cjk {
        return false;
    }
    let norm_src: String = src_trim
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let norm_tr: String = tr_trim
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    norm_src == norm_tr
}

fn is_cjk_char(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF)
}

// ============================================================================
// Glossary Prompt Filtering & Locked Term Drift Check
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryPromptEntry {
    pub source_term: String,
    pub target_term: String,
    pub note: String,
    pub locked: bool,
}

/// Case-insensitive match with word boundaries for ASCII terms (substring match for CJK).
pub fn text_contains_term(text: &str, term: &str) -> bool {
    let term_trim = term.trim();
    if term_trim.is_empty() {
        return false;
    }
    let hay = text.to_lowercase();
    let needle = term_trim.to_lowercase();
    let is_ascii_word = needle
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric());

    let mut offset = 0usize;
    while let Some(pos) = hay[offset..].find(&needle) {
        let abs_start = offset + pos;
        let abs_end = abs_start + needle.len();
        if !is_ascii_word {
            return true;
        }
        let left_ok = hay[..abs_start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let right_ok = hay[abs_end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if left_ok && right_ok {
            return true;
        }
        offset = abs_start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Filters a book's glossary to ONLY terms actually appearing in the current batch.
pub fn filter_matching_glossary(
    blocks: &[TranslateInputBlock],
    glossary: &[GlossaryPromptEntry],
) -> Vec<GlossaryPromptEntry> {
    glossary
        .iter()
        .filter(|g| blocks.iter().any(|b| text_contains_term(&b.text, &g.source_term)))
        .cloned()
        .collect()
}

/// Mechanical validator: returns locked glossary entries present in `source` whose `target_term`
/// is missing from `translated`. Zero extra LLM cost when no drift occurs.
pub fn find_locked_glossary_drifts<'a>(
    source: &str,
    translated: &str,
    glossary: &'a [GlossaryPromptEntry],
) -> Vec<&'a GlossaryPromptEntry> {
    glossary
        .iter()
        .filter(|g| {
            g.locked
                && !g.target_term.trim().is_empty()
                && text_contains_term(source, &g.source_term)
                && !translated.contains(g.target_term.trim())
        })
        .collect()
}

// ============================================================================
// Glossary Extraction Output Parser (XML + JSON fallback)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedTerm {
    pub source_term: String,
    pub target_term: String,
    pub note: String,
}

pub fn parse_glossary_extraction_output(raw: &str) -> Vec<ExtractedTerm> {
    let cleaned = sanitize_llm_output(raw);
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // 1. Parse XML `<term source="..." target="..." note="..."/>` or `<term ...>...</term>`
    let lower = cleaned.to_ascii_lowercase();
    let mut pos = 0usize;
    while pos < cleaned.len() {
        let Some(rel) = lower[pos..].find("<term") else {
            break;
        };
        let start = pos + rel;
        let after = start + 5;
        if after >= cleaned.len() || !cleaned.as_bytes()[after].is_ascii_whitespace() {
            pos = after;
            continue;
        }
        let Some(rel_gt) = cleaned[after..].find('>') else {
            break;
        };
        let attrs = &cleaned[after..after + rel_gt];
        pos = after + rel_gt + 1;

        let source = extract_xml_attr(attrs, "source")
            .or_else(|| extract_xml_attr(attrs, "src"))
            .unwrap_or_default();
        let target = extract_xml_attr(attrs, "target")
            .or_else(|| extract_xml_attr(attrs, "translation"))
            .unwrap_or_default();
        let note = extract_xml_attr(attrs, "note").unwrap_or_default();

        let source = unescape_basic_xml_entities(source.trim());
        let target = unescape_basic_xml_entities(target.trim());
        let note = unescape_basic_xml_entities(note.trim());
        if !source.is_empty() && !target.is_empty() && seen.insert(source.to_lowercase()) {
            out.push(ExtractedTerm {
                source_term: source,
                target_term: target,
                note,
            });
        }
    }

    if !out.is_empty() {
        return out;
    }

    // 2. Fallback: JSON array `[{"source_term":..., "target_term":..., "note":...}]`
    if let (Some(l), Some(r)) = (cleaned.find('['), cleaned.rfind(']')) {
        if l < r {
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&cleaned[l..=r]) {
                for item in arr {
                    let source = item
                        .get("source_term")
                        .or_else(|| item.get("source"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let target = item
                        .get("target_term")
                        .or_else(|| item.get("target"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let note = item
                        .get("note")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    if !source.is_empty()
                        && !target.is_empty()
                        && seen.insert(source.to_lowercase())
                    {
                        out.push(ExtractedTerm {
                            source_term: source,
                            target_term: target,
                            note,
                        });
                    }
                }
            }
        }
    }

    out
}

fn extract_xml_attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let needle = format!("{name}=");
    let mut offset = 0usize;
    while let Some(pos) = lower[offset..].find(&needle) {
        let abs = offset + pos;
        let left_ok = abs == 0
            || attrs[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_whitespace());
        if left_ok {
            let rest = attrs[abs + needle.len()..].trim_start();
            if let Some(q) = rest.strip_prefix('"') {
                return q.split('"').next().map(str::to_string);
            }
            if let Some(q) = rest.strip_prefix('\'') {
                return q.split('\'').next().map(str::to_string);
            }
        }
        offset = abs + needle.len();
    }
    None
}

// ============================================================================
// LlmAdapter Trait Seam & Data Structures
// ============================================================================

#[derive(Debug, Clone)]
pub struct TranslateInputBlock {
    pub block_index: i32,
    pub source_hash: String,
    pub text: String,
}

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
    /// Static full-chapter plain source text (up to cap) placed in the prompt prefix so
    /// Gemini / OpenAI / DeepSeek / Claude implicit prompt caching hits across every batch in a chapter.
    pub chapter_reference: Option<String>,
    pub readonly_context: Vec<ReadonlyContextPair>,
    pub lookahead_sources: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct BatchTranslateRequest {
    pub blocks: Vec<TranslateInputBlock>,
    pub target_lang: String,
    pub glossary: Vec<GlossaryPromptEntry>,
    pub readonly_context: Vec<ReadonlyContextPair>,
    pub lookahead_sources: Vec<String>,
    pub book_title: Option<String>,
    pub book_description: Option<String>,
    pub chapter_title: Option<String>,
    pub chapter_reference: Option<String>,
    pub custom_system_prompt: Option<String>,
    pub frequency_penalty: Option<f32>,
    pub repair_instruction: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BatchTranslateResponse {
    pub raw_content: String,
    pub finish_reason: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
}

#[derive(Debug, Clone)]
pub struct GlossaryCandidate {
    pub term: String,
    pub count: usize,
    pub sample_sentence: String,
}

#[derive(Debug, Clone)]
pub struct GlossaryExtractRequest {
    pub book_title: String,
    pub book_description: String,
    pub target_lang: String,
    pub candidates: Vec<GlossaryCandidate>,
}

#[derive(Debug, Clone)]
pub struct GlossaryExtractResponse {
    pub raw_content: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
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

/// Real Seam: `OpenAiCompatibleAdapter` in production, `FakeLlmAdapter` in integration/unit tests.
#[async_trait::async_trait]
pub trait LlmAdapter: Send + Sync {
    async fn translate_batch(
        &self,
        cfg: &ResolvedAiConfig,
        req: BatchTranslateRequest,
    ) -> Result<BatchTranslateResponse, LlmError>;

    async fn extract_glossary(
        &self,
        cfg: &ResolvedAiConfig,
        req: GlossaryExtractRequest,
    ) -> Result<GlossaryExtractResponse, LlmError>;

    async fn stream_lookup(
        &self,
        cfg: &ResolvedAiConfig,
        req: LookupLlmRequest,
    ) -> Result<TextDeltaStream, LlmError>;

    async fn test_connection(
        &self,
        base_url: &str,
        api_key: &str,
        model: &str,
    ) -> Result<String, LlmError>;
}

// ============================================================================
// Prompt Construction
// ============================================================================

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: &'static str,
    content: String,
}

const STATIC_GLOSSARY_PREFIX_LIMIT: usize = 150;

fn build_translation_messages(req: &BatchTranslateRequest) -> Vec<ChatMessage> {
    // Everything invariant across batches within a chapter lives in `system` so
    // providers with implicit Prompt Caching (Gemini, OpenAI, DeepSeek, Claude) cache the prefix.
    let mut system = format!(
        "You are a professional literary and technical book translator translating into {}.\n\
         Output ONLY XML numbered tags in the exact format:\n\
         <t id=\"N\">translated text</t>\n\
         Strict rules:\n\
         1. Translate ONLY the <t id=\"...\"> target blocks in the user message; preserve every input id exactly once (never merge, split, skip, or invent ids).\n\
         2. Keep code identifiers, URLs, and mathematical symbols intact.\n\
         3. Produce natural, idiomatic prose matching the author's tone and full-chapter context.\n\
         4. Do NOT output explanations, markdown fences, or commentary outside <t> tags.",
        req.target_lang
    );

    if let Some(custom) = req.custom_system_prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        system.push_str("\n\nAdditional user style instructions:\n");
        system.push_str(custom);
    }

    let book_title = req.book_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let book_desc = req.book_description.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let chapter_title = req.chapter_title.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if book_title.is_some() || book_desc.is_some() || chapter_title.is_some() {
        system.push_str("\n\n<book_context>\n");
        if let Some(t) = book_title {
            system.push_str(&format!("Title: {t}\n"));
        }
        if let Some(ch) = chapter_title {
            system.push_str(&format!("Chapter: {ch}\n"));
        }
        if let Some(d) = book_desc {
            let short_desc: String = d.chars().take(400).collect();
            system.push_str(&format!("Brief: {short_desc}\n"));
        }
        system.push_str("</book_context>");
    }

    if !req.glossary.is_empty() {
        system.push_str("\n\n<glossary>\n");
        for g in &req.glossary {
            let lock_mark = if g.locked { " [LOCKED - MUST USE EXACTLY]" } else { "" };
            if g.note.trim().is_empty() {
                system.push_str(&format!("- {} => {}{}\n", g.source_term, g.target_term, lock_mark));
            } else {
                system.push_str(&format!(
                    "- {} => {} ({}){}\n",
                    g.source_term, g.target_term, g.note, lock_mark
                ));
            }
        }
        system.push_str("</glossary>");
    }

    if let Some(chapter_ref) = req.chapter_reference.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        system.push_str("\n\n<chapter_reference_readonly note=\"Full chapter source for global tone, foreshadowing, and pronoun consistency ONLY. DO NOT translate this section.\">\n");
        system.push_str(chapter_ref);
        system.push_str("\n</chapter_reference_readonly>");
    }

    // Dynamic per-batch suffix in `user`
    let mut user = String::new();
    if !req.readonly_context.is_empty() {
        user.push_str("<context_readonly note=\"Immediately preceding translated paragraphs for pronoun, voice & rhythm continuity only. DO NOT repeat or translate these lines.\">\n");
        for pair in &req.readonly_context {
            user.push_str(&format!("SRC: {}\nTR: {}\n", pair.source, pair.translated));
        }
        user.push_str("</context_readonly>\n\n");
    }

    user.push_str("Translate ONLY the following blocks:\n");
    for b in &req.blocks {
        user.push_str(&format!("<t id=\"{}\">{}</t>\n", b.block_index, b.text));
    }

    if !req.lookahead_sources.is_empty() {
        user.push_str("\n<lookahead_readonly note=\"Following paragraph(s) for continuity only. DO NOT translate or output tags for these.\">\n");
        for s in &req.lookahead_sources {
            user.push_str(s);
            user.push('\n');
        }
        user.push_str("</lookahead_readonly>\n");
    }

    if let Some(repair) = req.repair_instruction.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        user.push_str("\nCRITICAL CORRECTION REQUIREMENT:\n");
        user.push_str(repair);
        user.push('\n');
    }

    vec![
        ChatMessage {
            role: "system",
            content: system,
        },
        ChatMessage {
            role: "user",
            content: user,
        },
    ]
}

fn build_glossary_messages(req: &GlossaryExtractRequest) -> Vec<ChatMessage> {
    let system = format!(
        "You are an expert literary editor preparing a book glossary for translation into {}.\n\
         Select only genuine proper nouns (characters, places, organizations, key domain concepts) \
         from the candidate list and propose consistent, natural translations.\n\
         Output ONLY XML elements of the form:\n\
         <term source=\"Original\" target=\"译名\" note=\"简短说明\"/>\n\
         Skip ordinary common words.",
        req.target_lang
    );

    let mut user = format!(
        "Book Title: {}\nDescription: {}\n\nCandidates:\n",
        req.book_title,
        if req.book_description.is_empty() {
            "(none)"
        } else {
            &req.book_description
        }
    );
    for c in &req.candidates {
        user.push_str(&format!(
            "- {} (count: {}) | example: {}\n",
            c.term, c.count, c.sample_sentence
        ));
    }

    vec![
        ChatMessage {
            role: "system",
            content: system,
        },
        ChatMessage {
            role: "user",
            content: user,
        },
    ]
}

fn build_lookup_messages(req: &LookupLlmRequest) -> Vec<ChatMessage> {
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
    if !req.book_title.trim().is_empty() {
        user.push_str(&format!("书籍：{}\n", req.book_title.trim()));
    }
    if !req.chapter_title.trim().is_empty() {
        user.push_str(&format!("章节：{}\n", req.chapter_title.trim()));
    }
    user.push_str(&format!("选中文本：{}\n", req.selected_text.trim()));
    if !req.sentence_context.trim().is_empty() {
        user.push_str(&format!("所在语境：{}\n", req.sentence_context.trim()));
    }

    vec![
        ChatMessage {
            role: "system",
            content: system,
        },
        ChatMessage {
            role: "user",
            content: user,
        },
    ]
}

// ============================================================================
// Bisection Retry + Locked Glossary Mechanical Verification Orchestrator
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
    pub rate_limited_count: usize,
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
        Self {
            max_bisect_depth: 4,
            max_single_retries: 2,
            max_transient_retries: 3,
            retry_base_delay_ms: 400,
        }
    }
}

/// Translates a batch of blocks with:
/// - `<think>` stripping & XML `<t id="N">` parsing
/// - immediate salvage of valid blocks on partial failure / truncation
/// - degeneration detection & escalating `frequency_penalty`
/// - dynamic bisection split retry down to single-block fallback
/// - mechanical locked-glossary drift detection + 1-shot targeted repair
pub async fn translate_batch_with_bisection(
    adapter: &dyn LlmAdapter,
    cfg: &ResolvedAiConfig,
    blocks: &[TranslateInputBlock],
    book_glossary: &[GlossaryPromptEntry],
    ctx: &BatchContext,
    opts: &BisectionOptions,
) -> Result<BisectedBatchOutcome, LlmError> {
    let mut outcome = BisectedBatchOutcome::default();
    if blocks.is_empty() {
        return Ok(outcome);
    }

    translate_recursive(
        adapter,
        cfg,
        blocks,
        book_glossary,
        ctx,
        opts,
        0,
        0,
        None,
        &mut outcome,
    )
    .await?;

    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
fn translate_recursive<'a>(
    adapter: &'a dyn LlmAdapter,
    cfg: &'a ResolvedAiConfig,
    blocks: &'a [TranslateInputBlock],
    book_glossary: &'a [GlossaryPromptEntry],
    ctx: &'a BatchContext,
    opts: &'a BisectionOptions,
    depth: usize,
    single_attempt: usize,
    frequency_penalty: Option<f32>,
    outcome: &'a mut BisectedBatchOutcome,
) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'a>> {
    Box::pin(async move {
        if blocks.is_empty() {
            return Ok(());
        }

        let matched_glossary = filter_matching_glossary(blocks, book_glossary);
        // Keep the glossary prefix stable across batches for Prompt Caching when <= 150 entries;
        // otherwise inject only matched terms to avoid bloating tiny-context models.
        let prompt_glossary = if book_glossary.len() <= STATIC_GLOSSARY_PREFIX_LIMIT {
            book_glossary.to_vec()
        } else {
            matched_glossary.clone()
        };
        let req = BatchTranslateRequest {
            blocks: blocks.to_vec(),
            target_lang: cfg.target_lang.clone(),
            glossary: prompt_glossary,
            readonly_context: ctx.readonly_context.clone(),
            lookahead_sources: ctx.lookahead_sources.clone(),
            book_title: ctx.book_title.clone(),
            book_description: ctx.book_description.clone(),
            chapter_title: ctx.chapter_title.clone(),
            chapter_reference: ctx.chapter_reference.clone(),
            custom_system_prompt: cfg.system_prompt.clone(),
            frequency_penalty,
            repair_instruction: None,
        };

        let call_res = call_with_transient_retries(adapter, cfg, req, opts, outcome).await;

        match call_res {
            Err(LlmError::ContentFiltered) => {
                if blocks.len() == 1 {
                    outcome.failed.push(FailedBlock {
                        block_index: blocks[0].block_index,
                        reason: "内容触发上游安全过滤 (content_filter)".to_string(),
                    });
                    return Ok(());
                }
                outcome.bisection_splits += 1;
                let mid = blocks.len() / 2;
                translate_recursive(
                    adapter,
                    cfg,
                    &blocks[..mid],
                    book_glossary,
                    ctx,
                    opts,
                    depth + 1,
                    0,
                    frequency_penalty,
                    outcome,
                )
                .await?;
                translate_recursive(
                    adapter,
                    cfg,
                    &blocks[mid..],
                    book_glossary,
                    ctx,
                    opts,
                    depth + 1,
                    0,
                    frequency_penalty,
                    outcome,
                )
                .await?;
                return Ok(());
            }
            Err(e) => return Err(e),
            Ok(resp) => {
                outcome.input_tokens = outcome.input_tokens.saturating_add(resp.input_tokens);
                outcome.output_tokens = outcome.output_tokens.saturating_add(resp.output_tokens);

                if resp.finish_reason == "content_filter" && blocks.len() == 1 {
                    outcome.failed.push(FailedBlock {
                        block_index: blocks[0].block_index,
                        reason: "内容触发上游安全过滤 (content_filter)".to_string(),
                    });
                    return Ok(());
                }

                let expected_ids: HashSet<i32> = blocks.iter().map(|b| b.block_index).collect();
                let parsed = parse_xml_translation_tags(&resp.raw_content, &expected_ids);

                let mut saw_degeneration = false;
                let mut missing = Vec::new();

                for block in blocks {
                    if let Some(tr_text) = parsed.get(&block.block_index) {
                        if detect_degeneration(&block.text, tr_text) {
                            saw_degeneration = true;
                            missing.push(block.clone());
                            continue;
                        }
                        if is_untranslated_echo(&block.text, tr_text, &cfg.target_lang) {
                            missing.push(block.clone());
                            continue;
                        }

                        // Mechanical check for locked glossary drift
                        let mut final_text = tr_text.clone();
                        let drifts =
                            find_locked_glossary_drifts(&block.text, &final_text, &matched_glossary);
                        if !drifts.is_empty() {
                            if let Some(repaired) = repair_locked_glossary_block(
                                adapter,
                                cfg,
                                block,
                                &matched_glossary,
                                ctx,
                                &drifts,
                                frequency_penalty,
                                opts,
                                outcome,
                            )
                            .await?
                            {
                                final_text = repaired;
                                outcome.locked_repairs += 1;
                            }
                        }
                        outcome.translated.insert(block.block_index, final_text);
                    } else {
                        missing.push(block.clone());
                    }
                }

                if missing.is_empty() {
                    return Ok(());
                }

                let next_penalty = if saw_degeneration {
                    Some(match frequency_penalty {
                        None => 0.25,
                        Some(p) if p < 0.4 => 0.5,
                        Some(p) => (p + 0.2).min(1.0),
                    })
                } else {
                    frequency_penalty
                };

                if missing.len() == 1 {
                    if single_attempt < opts.max_single_retries {
                        return translate_recursive(
                            adapter,
                            cfg,
                            &missing,
                            book_glossary,
                            ctx,
                            opts,
                            depth,
                            single_attempt + 1,
                            next_penalty,
                            outcome,
                        )
                        .await;
                    }
                    let reason = if saw_degeneration {
                        "译文退化复读，重试后仍未恢复"
                    } else if resp.finish_reason == "content_filter" {
                        "内容触发上游安全过滤 (content_filter)"
                    } else if resp.finish_reason == "length" {
                        "单段输出超长截断 (length)"
                    } else {
                        "模型未能按 <t id> 格式输出有效译文"
                    };
                    outcome.failed.push(FailedBlock {
                        block_index: missing[0].block_index,
                        reason: reason.to_string(),
                    });
                    return Ok(());
                }

                // Multiple missing blocks -> bisect into left & right halves
                if depth >= opts.max_bisect_depth {
                    for b in missing {
                        outcome.failed.push(FailedBlock {
                            block_index: b.block_index,
                            reason: "超过最大拆批重试深度".to_string(),
                        });
                    }
                    return Ok(());
                }

                outcome.bisection_splits += 1;
                let mid = missing.len() / 2;
                translate_recursive(
                    adapter,
                    cfg,
                    &missing[..mid],
                    book_glossary,
                    ctx,
                    opts,
                    depth + 1,
                    0,
                    next_penalty,
                    outcome,
                )
                .await?;
                translate_recursive(
                    adapter,
                    cfg,
                    &missing[mid..],
                    book_glossary,
                    ctx,
                    opts,
                    depth + 1,
                    0,
                    next_penalty,
                    outcome,
                )
                .await?;
            }
        }

        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
async fn repair_locked_glossary_block(
    adapter: &dyn LlmAdapter,
    cfg: &ResolvedAiConfig,
    block: &TranslateInputBlock,
    matched_glossary: &[GlossaryPromptEntry],
    ctx: &BatchContext,
    drifts: &[&GlossaryPromptEntry],
    frequency_penalty: Option<f32>,
    opts: &BisectionOptions,
    outcome: &mut BisectedBatchOutcome,
) -> Result<Option<String>, LlmError> {
    let enforced = drifts
        .iter()
        .map(|g| format!("\"{}\" MUST be translated verbatim as \"{}\"", g.source_term, g.target_term))
        .collect::<Vec<_>>()
        .join("; ");

    let req = BatchTranslateRequest {
        blocks: vec![block.clone()],
        target_lang: cfg.target_lang.clone(),
        glossary: matched_glossary.to_vec(),
        readonly_context: ctx.readonly_context.clone(),
        lookahead_sources: ctx.lookahead_sources.clone(),
        book_title: ctx.book_title.clone(),
        book_description: ctx.book_description.clone(),
        chapter_title: ctx.chapter_title.clone(),
        chapter_reference: ctx.chapter_reference.clone(),
        custom_system_prompt: cfg.system_prompt.clone(),
        frequency_penalty,
        repair_instruction: Some(format!(
            "Previous draft violated locked glossary terms. Re-translate block {} strictly using: {}.",
            block.block_index, enforced
        )),
    };

    let resp = match call_with_transient_retries(adapter, cfg, req, opts, outcome).await {
        Ok(r) => r,
        Err(e) if e.is_fatal_circuit_break() => return Err(e),
        Err(_) => return Ok(None),
    };
    outcome.input_tokens = outcome.input_tokens.saturating_add(resp.input_tokens);
    outcome.output_tokens = outcome.output_tokens.saturating_add(resp.output_tokens);

    let mut expected = HashSet::new();
    expected.insert(block.block_index);
    let parsed = parse_xml_translation_tags(&resp.raw_content, &expected);
    if let Some(fixed) = parsed.get(&block.block_index) {
        if !detect_degeneration(&block.text, fixed) {
            return Ok(Some(fixed.clone()));
        }
    }
    Ok(None)
}

async fn call_with_transient_retries(
    adapter: &dyn LlmAdapter,
    cfg: &ResolvedAiConfig,
    req: BatchTranslateRequest,
    opts: &BisectionOptions,
    outcome: &mut BisectedBatchOutcome,
) -> Result<BatchTranslateResponse, LlmError> {
    let mut attempt = 0usize;
    loop {
        match adapter.translate_batch(cfg, req.clone()).await {
            Ok(resp) => return Ok(resp),
            Err(e) if e.is_fatal_circuit_break() => return Err(e),
            Err(e @ LlmError::ContentFiltered) => return Err(e),
            Err(e) if e.is_retryable() && attempt < opts.max_transient_retries => {
                attempt += 1;
                let delay_ms = match &e {
                    LlmError::RateLimited {
                        retry_after_secs, ..
                    } => {
                        outcome.rate_limited_count += 1;
                        if let Some(secs) = retry_after_secs {
                            // Scale down only if base delay is tiny (fast unit tests), otherwise obey header
                            if opts.retry_base_delay_ms <= 20 {
                                opts.retry_base_delay_ms.saturating_mul(attempt as u64)
                            } else {
                                secs.saturating_mul(1000)
                            }
                        } else {
                            opts.retry_base_delay_ms
                                .saturating_mul(1u64 << attempt.min(5))
                        }
                    }
                    _ => opts
                        .retry_base_delay_ms
                        .saturating_mul(1u64 << attempt.min(4)),
                };
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

// ============================================================================
// OpenAiCompatibleAdapter (Production Implementation via reqwest + rustls)
// ============================================================================

pub struct OpenAiCompatibleAdapter {
    client: reqwest::Client,
}

impl Default for OpenAiCompatibleAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiCompatibleAdapter {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(180))
            .build()
            .expect("build reqwest rustls client");
        Self { client }
    }

    fn completions_url(base_url: &str) -> String {
        let trimmed = base_url.trim().trim_end_matches('/');
        if trimmed.ends_with("/chat/completions") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/chat/completions")
        }
    }

    async fn post_chat_json(
        &self,
        base_url: &str,
        api_key: &str,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, LlmError> {
        let url = Self::completions_url(base_url);
        let mut req = self.client.post(&url).json(&body);
        if !api_key.trim().is_empty() {
            req = req.bearer_auth(api_key.trim());
        }

        let resp = req
            .send()
            .await
            .map_err(|e| LlmError::Network(e.to_string()))?;

        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let text = resp
            .text()
            .await
            .map_err(|e| LlmError::Network(e.to_string()))?;

        if !(200..300).contains(&status) {
            return Err(classify_http_error(status, &text, retry_after.as_deref()));
        }

        serde_json::from_str(&text)
            .map_err(|e| LlmError::InvalidResponse(format!("解析 JSON 失败: {e}")))
    }
}

#[async_trait::async_trait]
impl LlmAdapter for OpenAiCompatibleAdapter {
    async fn translate_batch(
        &self,
        cfg: &ResolvedAiConfig,
        req: BatchTranslateRequest,
    ) -> Result<BatchTranslateResponse, LlmError> {
        let messages = build_translation_messages(&req);
        let mut payload = serde_json::json!({
            "model": cfg.translate_model,
            "messages": messages,
            "temperature": 0.3,
        });
        if let Some(fp) = req.frequency_penalty {
            payload["frequency_penalty"] = serde_json::json!(fp);
        }

        let json = self
            .post_chat_json(&cfg.base_url, &cfg.api_key, payload)
            .await?;

        let choice = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .ok_or_else(|| LlmError::InvalidResponse("响应缺少 choices[0]".to_string()))?;

        let finish_reason = choice
            .get("finish_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("stop")
            .to_string();

        // Explicitly read only `message.content` and ignore `reasoning_content`
        let raw_content = choice
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let input_tokens = json
            .get("usage")
            .and_then(|u| u.get("prompt_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let output_tokens = json
            .get("usage")
            .and_then(|u| u.get("completion_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        if finish_reason == "content_filter" && raw_content.trim().is_empty() {
            return Err(LlmError::ContentFiltered);
        }

        Ok(BatchTranslateResponse {
            raw_content,
            finish_reason,
            input_tokens,
            output_tokens,
        })
    }

    async fn extract_glossary(
        &self,
        cfg: &ResolvedAiConfig,
        req: GlossaryExtractRequest,
    ) -> Result<GlossaryExtractResponse, LlmError> {
        let messages = build_glossary_messages(&req);
        let payload = serde_json::json!({
            "model": cfg.translate_model,
            "messages": messages,
            "temperature": 0.2,
        });

        let json = self
            .post_chat_json(&cfg.base_url, &cfg.api_key, payload)
            .await?;

        let raw_content = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let input_tokens = json
            .get("usage")
            .and_then(|u| u.get("prompt_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let output_tokens = json
            .get("usage")
            .and_then(|u| u.get("completion_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        Ok(GlossaryExtractResponse {
            raw_content,
            input_tokens,
            output_tokens,
        })
    }

    async fn stream_lookup(
        &self,
        cfg: &ResolvedAiConfig,
        req: LookupLlmRequest,
    ) -> Result<TextDeltaStream, LlmError> {
        let url = Self::completions_url(&cfg.base_url);
        let messages = build_lookup_messages(&req);
        let payload = serde_json::json!({
            "model": cfg.lookup_model,
            "messages": messages,
            "temperature": 0.3,
            "stream": true,
        });

        let mut http_req = self.client.post(&url).json(&payload);
        if !cfg.api_key.trim().is_empty() {
            http_req = http_req.bearer_auth(cfg.api_key.trim());
        }

        let resp = http_req
            .send()
            .await
            .map_err(|e| LlmError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        if !(200..300).contains(&status) {
            let body = resp.text().await.unwrap_or_default();
            return Err(classify_http_error(status, &body, retry_after.as_deref()));
        }

        let byte_stream = resp.bytes_stream();
        let stream = async_stream::stream! {
            let mut line_buf = String::new();
            let mut think_filter = StreamingThinkFilter::default();
            tokio::pin!(byte_stream);

            while let Some(chunk_res) = byte_stream.next().await {
                let bytes = match chunk_res {
                    Ok(b) => b,
                    Err(e) => {
                        yield Err(LlmError::Network(e.to_string()));
                        return;
                    }
                };
                line_buf.push_str(&String::from_utf8_lossy(&bytes));

                while let Some(nl_idx) = line_buf.find('\n') {
                    let line = line_buf[..nl_idx].trim().to_string();
                    line_buf.drain(..=nl_idx);

                    let Some(data) = line.strip_prefix("data:") else {
                        continue;
                    };
                    let data = data.trim();
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(data) {
                        if let Some(delta) = val
                            .get("choices")
                            .and_then(|c| c.as_array())
                            .and_then(|a| a.first())
                            .and_then(|c| c.get("delta"))
                            .and_then(|d| d.get("content"))
                            .and_then(|s| s.as_str())
                        {
                            let filtered = think_filter.push(delta);
                            if !filtered.is_empty() {
                                yield Ok(filtered);
                            }
                        }
                    }
                }
            }

            let tail = think_filter.finish();
            if !tail.is_empty() {
                yield Ok(tail);
            }
        };

        Ok(Box::pin(stream))
    }

    async fn test_connection(
        &self,
        base_url: &str,
        api_key: &str,
        model: &str,
    ) -> Result<String, LlmError> {
        let payload = serde_json::json!({
            "model": model,
            "messages": [
                {"role": "user", "content": "Reply with OK only."}
            ],
            "max_tokens": 16,
            "temperature": 0.0
        });
        let json = self.post_chat_json(base_url, api_key, payload).await?;
        let raw = json
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(|v| v.as_str())
            .unwrap_or("OK");
        Ok(sanitize_llm_output(raw))
    }
}

/// Streaming `<think>...</think>` stripper so reasoning tokens never leak into SSE lookup streams.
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
                if let Some(end_idx) = lower.find("</think>") {
                    self.pending.drain(..end_idx + "</think>".len());
                    self.in_think = false;
                } else {
                    // Keep last 8 bytes in case `</think>` spans chunks
                    if self.pending.len() > 8 {
                        let cut = floor_char_boundary(&self.pending, self.pending.len() - 8);
                        self.pending.drain(..cut);
                    }
                    break;
                }
            } else if let Some(start_idx) = lower.find("<think>") {
                out.push_str(&self.pending[..start_idx]);
                self.pending.drain(..start_idx + "<think>".len());
                self.in_think = true;
            } else {
                // Keep up to 7 trailing chars in case `<think>` spans chunks
                if self.pending.len() > 7 {
                    let cut = floor_char_boundary(&self.pending, self.pending.len() - 7);
                    out.push_str(&self.pending[..cut]);
                    self.pending.drain(..cut);
                }
                break;
            }
        }
        out
    }

    fn finish(mut self) -> String {
        if self.in_think {
            String::new()
        } else {
            std::mem::take(&mut self.pending)
        }
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

// ============================================================================
// FakeLlmAdapter (Deterministic Test Double with Fault Injection)
// ============================================================================

#[derive(Debug, Default, Clone)]
pub struct FakeLlmBehavior {
    /// Wrap output with `<think>...</think>` and markdown code fences.
    pub wrap_with_think_and_fences: bool,
    /// When `blocks.len() > 1`, truncate response at half of blocks with `finish_reason = "length"`.
    pub truncate_multi_block_batches: bool,
    /// Emit repetitive degeneration loop when `frequency_penalty.is_none()`.
    pub degenerate_without_penalty: bool,
    /// Fail the first N translate_batch calls with 429 RateLimited.
    pub rate_limit_failures_remaining: usize,
    /// Always fail translate_batch with permanent InsufficientQuota.
    pub fail_insufficient_quota: bool,
    /// Trigger ContentFiltered whenever any block in batch contains this substring.
    pub content_filter_keyword: Option<String>,
    /// Intentionally omit locked glossary target term when `repair_instruction.is_none()`
    /// so we can verify mechanical drift detection & targeted repair.
    pub drift_locked_terms_on_first_pass: bool,
    /// Artificial delay per LLM call (useful for testing InFlightRegistry coalescing & preemption).
    pub delay_ms: u64,
}

#[derive(Debug, Default)]
pub struct FakeLlmAdapter {
    pub behavior: Mutex<FakeLlmBehavior>,
    pub translate_calls: AtomicUsize,
    pub glossary_calls: AtomicUsize,
    pub lookup_calls: AtomicUsize,
    pub recorded_batch_sizes: Mutex<Vec<usize>>,
}

impl FakeLlmAdapter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn with_behavior(behavior: FakeLlmBehavior) -> Arc<Self> {
        Arc::new(Self {
            behavior: Mutex::new(behavior),
            ..Self::default()
        })
    }

    pub fn set_behavior(&self, behavior: FakeLlmBehavior) {
        *self.behavior.lock().unwrap() = behavior;
    }

    pub fn translate_call_count(&self) -> usize {
        self.translate_calls.load(Ordering::SeqCst)
    }

    pub fn lookup_call_count(&self) -> usize {
        self.lookup_calls.load(Ordering::SeqCst)
    }

    pub fn glossary_call_count(&self) -> usize {
        self.glossary_calls.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl LlmAdapter for FakeLlmAdapter {
    async fn translate_batch(
        &self,
        _cfg: &ResolvedAiConfig,
        req: BatchTranslateRequest,
    ) -> Result<BatchTranslateResponse, LlmError> {
        self.translate_calls.fetch_add(1, Ordering::SeqCst);
        self.recorded_batch_sizes
            .lock()
            .unwrap()
            .push(req.blocks.len());

        let snapshot = {
            let mut b = self.behavior.lock().unwrap();
            let hit_rl = if b.rate_limit_failures_remaining > 0 {
                b.rate_limit_failures_remaining -= 1;
                true
            } else {
                false
            };
            (b.clone(), hit_rl)
        };
        let (beh, hit_rate_limit) = snapshot;

        if beh.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(beh.delay_ms)).await;
        }

        if beh.fail_insufficient_quota {
            return Err(LlmError::InsufficientQuota {
                message: "You exceeded your current quota (simulated)".to_string(),
            });
        }
        if hit_rate_limit {
            return Err(LlmError::RateLimited {
                retry_after_secs: Some(1),
                message: "Rate limit exceeded (simulated)".to_string(),
            });
        }
        if let Some(kw) = &beh.content_filter_keyword {
            if req.blocks.iter().any(|b| b.text.contains(kw)) {
                return Err(LlmError::ContentFiltered);
            }
        }

        let mut finish_reason = "stop".to_string();
        let emit_blocks: &[TranslateInputBlock] =
            if beh.truncate_multi_block_batches && req.blocks.len() > 1 {
                finish_reason = "length".to_string();
                let keep = (req.blocks.len() / 2).max(1);
                &req.blocks[..keep]
            } else {
                &req.blocks[..]
            };

        let mut body = String::new();
        for blk in emit_blocks {
            if beh.degenerate_without_penalty && req.frequency_penalty.is_none() {
                let loop_text = "重复的幻觉片段。".repeat(12);
                body.push_str(&format!("<t id=\"{}\">{}</t>\n", blk.block_index, loop_text));
                continue;
            }

            let mut translated = format!("译文：{}", blk.text);
            for g in &req.glossary {
                if text_contains_term(&blk.text, &g.source_term) {
                    let should_drift =
                        g.locked && beh.drift_locked_terms_on_first_pass && req.repair_instruction.is_none();
                    if should_drift {
                        translated = translated.replace(&g.source_term, "漂移误译词");
                    } else {
                        translated = translated.replace(&g.source_term, &g.target_term);
                    }
                }
            }
            body.push_str(&format!("<t id=\"{}\">{}</t>\n", blk.block_index, translated));
        }

        if finish_reason == "length" {
            // Append an unclosed tag tail to test partial salvage
            body.push_str("<t id=\"999\">截断未闭合...");
        }

        let raw_content = if beh.wrap_with_think_and_fences {
            format!("<think>Analyzing literary tone and glossary...</think>\n```xml\n{body}```")
        } else {
            body
        };

        let in_tok = req.blocks.iter().map(|b| (b.text.len() / 4 + 8) as u32).sum();
        let out_tok = (raw_content.len() / 4 + 8) as u32;

        Ok(BatchTranslateResponse {
            raw_content,
            finish_reason,
            input_tokens: in_tok,
            output_tokens: out_tok,
        })
    }

    async fn extract_glossary(
        &self,
        _cfg: &ResolvedAiConfig,
        req: GlossaryExtractRequest,
    ) -> Result<GlossaryExtractResponse, LlmError> {
        self.glossary_calls.fetch_add(1, Ordering::SeqCst);
        let mut xml = String::from("<think>Extracting proper nouns</think>\n");
        for cand in req.candidates.iter().take(8) {
            let target = format!("{}（译）", cand.term);
            xml.push_str(&format!(
                "<term source=\"{}\" target=\"{}\" note=\"自动提取候选术语\"/>\n",
                cand.term.replace('"', ""),
                target.replace('"', "")
            ));
        }
        Ok(GlossaryExtractResponse {
            raw_content: xml,
            input_tokens: 120,
            output_tokens: 80,
        })
    }

    async fn stream_lookup(
        &self,
        _cfg: &ResolvedAiConfig,
        req: LookupLlmRequest,
    ) -> Result<TextDeltaStream, LlmError> {
        self.lookup_calls.fetch_add(1, Ordering::SeqCst);
        let chunks = if req.is_sentence {
            vec![
                format!("**语境意译**：「{}」在此处的含义为流畅意译。\n\n", req.selected_text),
                "**结构拆解**：\n- 主干清晰，修饰成分烘托氛围。\n".to_string(),
            ]
        } else {
            vec![
                format!("**{}** `/ˈsæmpəl/` *n.*\n\n", req.selected_text),
                "**当前语境释义**：结合上下文的精准中文释义。\n\n".to_string(),
                "**简明用法**：常见于文学描写语境。".to_string(),
            ]
        };

        let stream = async_stream::stream! {
            for c in chunks {
                yield Ok(c);
            }
        };
        Ok(Box::pin(stream))
    }

    async fn test_connection(
        &self,
        _base_url: &str,
        _api_key: &str,
        model: &str,
    ) -> Result<String, LlmError> {
        let beh = self.behavior.lock().unwrap().clone();
        if beh.fail_insufficient_quota {
            return Err(LlmError::InsufficientQuota {
                message: "Quota exhausted (simulated)".to_string(),
            });
        }
        Ok(format!("OK ({model})"))
    }
}

// ============================================================================
// AI Settings HTTP API (Admin Global & Per-User Personal Override)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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
            base_url: "https://api.openai.com/v1".to_string(),
            api_key_masked: String::new(),
            has_api_key: false,
            translate_model: "gpt-4o-mini".to_string(),
            lookup_model: None,
            target_lang: DEFAULT_TARGET_LANG.to_string(),
            system_prompt: None,
            prompt_version: 1,
            updated_at: None,
        }
    }

    fn from_model(m: ai_configs::Model, secret_key: &[u8; 32]) -> AppResult<Self> {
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

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateAdminAiConfigRequest {
    pub base_url: String,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub translate_model: String,
    pub lookup_model: Option<String>,
    pub target_lang: Option<String>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserAiSettingsResponse {
    pub use_personal_override: bool,
    pub personal: Option<AiConfigDto>,
    pub global_configured: bool,
    pub global_translate_model: Option<String>,
    pub global_lookup_model: Option<String>,
    pub global_target_lang: String,
    pub effective_source: String, // "personal" | "global" | "none"
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateUserAiConfigRequest {
    pub enabled: bool,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub translate_model: Option<String>,
    pub lookup_model: Option<String>,
    pub target_lang: Option<String>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct TestAiConfigRequest {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TestAiConnectionResponse {
    pub ok: bool,
    pub latency_ms: u64,
    pub model: String,
    pub reply_preview: String,
    pub error: Option<String>,
}

fn validate_base_url(url: &str) -> AppResult<String> {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || (!trimmed.starts_with("http://") && !trimmed.starts_with("https://"))
    {
        return Err(AppError::BadRequest(
            "Base URL 必须以 http:// 或 https:// 开头".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/settings/ai",
    responses((status = 200, body = AiConfigDto)),
    tag = "admin"
)]
pub async fn get_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
) -> AppResult<Json<AiConfigDto>> {
    let found = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("global"))
        .one(&state.db)
        .await?;
    let dto = match found {
        Some(m) => AiConfigDto::from_model(m, &state.config.secret_key)?,
        None => AiConfigDto::unconfigured(),
    };
    Ok(Json(dto))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/settings/ai",
    request_body = UpdateAdminAiConfigRequest,
    responses((status = 200, body = AiConfigDto)),
    tag = "admin"
)]
pub async fn update_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<UpdateAdminAiConfigRequest>,
) -> AppResult<Json<AiConfigDto>> {
    let base_url = validate_base_url(&req.base_url)?;
    let translate_model = req.translate_model.trim();
    if translate_model.is_empty() {
        return Err(AppError::BadRequest("翻译模型名称不能为空".to_string()));
    }
    let lookup_model = req
        .lookup_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_lang = req
        .target_lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_TARGET_LANG)
        .to_string();
    let system_prompt = req
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let existing = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("global"))
        .one(&state.db)
        .await?;

    let now = Utc::now();
    let saved = match existing {
        Some(ex) => {
            let prompt_changed = ex.system_prompt != system_prompt;
            let next_version = if prompt_changed {
                ex.prompt_version + 1
            } else {
                ex.prompt_version
            };
            let next_encrypted = if req.clear_api_key {
                String::new()
            } else if let Some(new_key) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                encrypt_api_key(&state.config.secret_key, new_key)?
            } else {
                ex.api_key_encrypted.clone()
            };

            let mut active: ai_configs::ActiveModel = ex.into();
            active.base_url = Set(base_url);
            active.api_key_encrypted = Set(next_encrypted);
            active.translate_model = Set(translate_model.to_string());
            active.lookup_model = Set(lookup_model);
            active.target_lang = Set(target_lang);
            active.system_prompt = Set(system_prompt);
            active.prompt_version = Set(next_version);
            active.updated_at = Set(now);
            active.update(&state.db).await?
        }
        None => {
            let encrypted = if req.clear_api_key {
                String::new()
            } else {
                encrypt_api_key(
                    &state.config.secret_key,
                    req.api_key.as_deref().unwrap_or(""),
                )?
            };
            ai_configs::ActiveModel {
                id: Set(Uuid::now_v7().to_string()),
                scope: Set("global".to_string()),
                user_id: Set(None),
                base_url: Set(base_url),
                api_key_encrypted: Set(encrypted),
                translate_model: Set(translate_model.to_string()),
                lookup_model: Set(lookup_model),
                target_lang: Set(target_lang),
                system_prompt: Set(system_prompt),
                prompt_version: Set(1),
                updated_at: Set(now),
            }
            .insert(&state.db)
            .await?
        }
    };

    Ok(Json(AiConfigDto::from_model(saved, &state.config.secret_key)?))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/settings/ai/test",
    request_body = TestAiConfigRequest,
    responses((status = 200, body = TestAiConnectionResponse)),
    tag = "admin"
)]
pub async fn test_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Json(req): Json<TestAiConfigRequest>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let saved = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    run_connection_test(&state, req, saved).await
}

async fn build_user_ai_settings_response(
    state: &AppState,
    user_id: &str,
) -> AppResult<UserAiSettingsResponse> {
    let personal_model = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("user"))
        .filter(ai_configs::Column::UserId.eq(user_id))
        .one(&state.db)
        .await?;
    let global_model = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("global"))
        .one(&state.db)
        .await?;

    let personal = match personal_model {
        Some(m) => Some(AiConfigDto::from_model(m, &state.config.secret_key)?),
        None => None,
    };
    let use_personal_override = personal.is_some();
    let global_configured = global_model.is_some();
    let effective_source = if use_personal_override {
        "personal"
    } else if global_configured {
        "global"
    } else {
        "none"
    }
    .to_string();

    Ok(UserAiSettingsResponse {
        use_personal_override,
        personal,
        global_configured,
        global_translate_model: global_model.as_ref().map(|g| g.translate_model.clone()),
        global_lookup_model: global_model.as_ref().and_then(|g| g.lookup_model.clone()),
        global_target_lang: global_model
            .as_ref()
            .map(|g| g.target_lang.clone())
            .unwrap_or_else(|| DEFAULT_TARGET_LANG.to_string()),
        effective_source,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/settings/ai",
    responses((status = 200, body = UserAiSettingsResponse)),
    tag = "settings"
)]
pub async fn get_user_ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> AppResult<Json<UserAiSettingsResponse>> {
    Ok(Json(build_user_ai_settings_response(&state, &user.id).await?))
}

#[utoipa::path(
    put,
    path = "/api/v1/settings/ai",
    request_body = UpdateUserAiConfigRequest,
    responses((status = 200, body = UserAiSettingsResponse)),
    tag = "settings"
)]
pub async fn update_user_ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<UpdateUserAiConfigRequest>,
) -> AppResult<Json<UserAiSettingsResponse>> {
    let existing = ai_configs::Entity::find()
        .filter(ai_configs::Column::Scope.eq("user"))
        .filter(ai_configs::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?;

    if !req.enabled {
        if let Some(ex) = existing {
            ai_configs::Entity::delete_by_id(ex.id)
                .exec(&state.db)
                .await?;
        }
        return Ok(Json(build_user_ai_settings_response(&state, &user.id).await?));
    }

    let base_url = validate_base_url(
        req.base_url
            .as_deref()
            .or_else(|| existing.as_ref().map(|e| e.base_url.as_str()))
            .unwrap_or(""),
    )?;
    let translate_model = req
        .translate_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| existing.as_ref().map(|e| e.translate_model.as_str()))
        .ok_or_else(|| AppError::BadRequest("翻译模型名称不能为空".to_string()))?
        .to_string();

    let lookup_model = req
        .lookup_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let target_lang = req
        .target_lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_TARGET_LANG)
        .to_string();
    let system_prompt = req
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let now = Utc::now();
    match existing {
        Some(ex) => {
            let next_version = if ex.system_prompt != system_prompt {
                ex.prompt_version + 1
            } else {
                ex.prompt_version
            };
            let next_encrypted = if req.clear_api_key {
                String::new()
            } else if let Some(new_key) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                encrypt_api_key(&state.config.secret_key, new_key)?
            } else {
                ex.api_key_encrypted.clone()
            };

            let mut active: ai_configs::ActiveModel = ex.into();
            active.base_url = Set(base_url);
            active.api_key_encrypted = Set(next_encrypted);
            active.translate_model = Set(translate_model);
            active.lookup_model = Set(lookup_model);
            active.target_lang = Set(target_lang);
            active.system_prompt = Set(system_prompt);
            active.prompt_version = Set(next_version);
            active.updated_at = Set(now);
            active.update(&state.db).await?;
        }
        None => {
            let encrypted = if req.clear_api_key {
                String::new()
            } else {
                encrypt_api_key(
                    &state.config.secret_key,
                    req.api_key.as_deref().unwrap_or(""),
                )?
            };
            ai_configs::ActiveModel {
                id: Set(Uuid::now_v7().to_string()),
                scope: Set("user".to_string()),
                user_id: Set(Some(user.id.clone())),
                base_url: Set(base_url),
                api_key_encrypted: Set(encrypted),
                translate_model: Set(translate_model),
                lookup_model: Set(lookup_model),
                target_lang: Set(target_lang),
                system_prompt: Set(system_prompt),
                prompt_version: Set(1),
                updated_at: Set(now),
            }
            .insert(&state.db)
            .await?;
        }
    }

    Ok(Json(build_user_ai_settings_response(&state, &user.id).await?))
}

#[utoipa::path(
    post,
    path = "/api/v1/settings/ai/test",
    request_body = TestAiConfigRequest,
    responses((status = 200, body = TestAiConnectionResponse)),
    tag = "settings"
)]
pub async fn test_user_ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<TestAiConfigRequest>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let saved = resolve_effective_ai_config(&state.db, &state.config.secret_key, Some(&user.id))
        .await?;
    run_connection_test(&state, req, saved).await
}

async fn run_connection_test(
    state: &AppState,
    req: TestAiConfigRequest,
    saved: Option<ResolvedAiConfig>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let base_url = match req.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) => validate_base_url(u)?,
        None => saved
            .as_ref()
            .map(|c| c.base_url.clone())
            .ok_or_else(|| AppError::BadRequest("请提供 Base URL 或先保存 AI 配置".to_string()))?,
    };
    let model = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| saved.as_ref().map(|c| c.translate_model.clone()))
        .ok_or_else(|| AppError::BadRequest("请提供测试模型名称".to_string()))?;
    let api_key = match req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(k) => k.to_string(),
        None => saved.as_ref().map(|c| c.api_key.clone()).unwrap_or_default(),
    };

    let start = Instant::now();
    match state.llm.test_connection(&base_url, &api_key, &model).await {
        Ok(reply) => Ok(Json(TestAiConnectionResponse {
            ok: true,
            latency_ms: start.elapsed().as_millis() as u64,
            model,
            reply_preview: reply.chars().take(120).collect(),
            error: None,
        })),
        Err(e) => Ok(Json(TestAiConnectionResponse {
            ok: false,
            latency_ms: start.elapsed().as_millis() as u64,
            model,
            reply_preview: String::new(),
            error: Some(e.to_string()),
        })),
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_api_key_roundtrip_and_masking() {
        let key = [7u8; 32];
        let raw = "sk-proj-1234567890abcdef";
        let enc1 = encrypt_api_key(&key, raw).unwrap();
        let enc2 = encrypt_api_key(&key, raw).unwrap();
        assert_ne!(enc1, enc2, "random nonce must produce distinct ciphertexts");
        assert!(enc1.starts_with("v1:"));
        assert!(!enc1.contains("sk-proj"));
        assert_eq!(decrypt_api_key(&key, &enc1).unwrap(), raw);
        assert_eq!(decrypt_api_key(&key, &enc2).unwrap(), raw);

        // Wrong key must fail
        let wrong_key = [8u8; 32];
        assert!(decrypt_api_key(&wrong_key, &enc1).is_err());

        // Empty key (Ollama) stays empty
        assert_eq!(encrypt_api_key(&key, "").unwrap(), "");
        assert_eq!(decrypt_api_key(&key, "").unwrap(), "");

        assert_eq!(mask_api_key(raw), "sk-p****cdef");
        assert_eq!(mask_api_key("short"), "****");
        assert_eq!(mask_api_key(""), "");
    }

    #[test]
    fn strips_think_tags_fences_and_parses_xml_tags_with_partial_salvage() {
        let raw = r#"<think>
Let me think carefully about translating "Solis Basin"...
</think>
```xml
<t id="0">第一章 —— 盐渍地平线</t>
<t id="1">黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&amp;D 味道。</t>
<t id="999">幻觉编造的段落</t>
<t id="2">被截断的未闭合段..."#;

        let expected: HashSet<i32> = [0, 1, 2].into_iter().collect();
        let parsed = parse_xml_translation_tags(raw, &expected);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed.get(&0).unwrap(), "第一章 —— 盐渍地平线");
        assert_eq!(
            parsed.get(&1).unwrap(),
            "黎明前，“索利斯盆地”的风吹过廊道，带着淡淡的 R&D 味道。"
        );
        assert!(!parsed.contains_key(&999));
        assert!(!parsed.contains_key(&2));
    }

    #[test]
    fn detects_degeneration_and_classifies_429_vs_quota() {
        assert!(detect_degeneration(
            "Short sentence here.",
            &"重复的幻觉片段。".repeat(12)
        ));
        assert!(!detect_degeneration(
            "Before dawn broke over Solis Basin, the wind carried a faint mineral scent.",
            "黎明前，索利斯盆地上空的风携着淡淡的矿石气息掠过石廊。"
        ));

        let rl = classify_http_error(
            429,
            r#"{"error":{"code":"rate_limit_exceeded","message":"Too many requests"}}"#,
            Some("15"),
        );
        assert!(matches!(
            rl,
            LlmError::RateLimited {
                retry_after_secs: Some(15),
                ..
            }
        ));
        assert!(rl.is_retryable());
        assert!(!rl.is_fatal_circuit_break());

        let quota = classify_http_error(
            429,
            r#"{"error":{"code":"insufficient_quota","type":"insufficient_quota","message":"You exceeded your current quota"}}"#,
            None,
        );
        assert!(matches!(quota, LlmError::InsufficientQuota { .. }));
        assert!(quota.is_fatal_circuit_break());
        assert!(!quota.is_retryable());
    }

    #[test]
    fn streaming_think_filter_strips_across_chunk_boundaries() {
        let mut f = StreamingThinkFilter::default();
        let mut acc = String::new();
        for piece in ["<thi", "nk>secret ", "thoughts</th", "ink>Hello ", "world!"] {
            acc.push_str(&f.push(piece));
        }
        acc.push_str(&f.finish());
        assert_eq!(acc, "Hello world!");
    }

    #[tokio::test]
    async fn bisection_handles_truncation_degeneration_and_locked_glossary_repair() {
        let adapter = FakeLlmAdapter::with_behavior(FakeLlmBehavior {
            wrap_with_think_and_fences: true,
            truncate_multi_block_batches: true,
            degenerate_without_penalty: true,
            drift_locked_terms_on_first_pass: true,
            ..Default::default()
        });
        let cfg = ResolvedAiConfig {
            base_url: "http://fake".to_string(),
            api_key: String::new(),
            translate_model: "fake-model".to_string(),
            lookup_model: "fake-model".to_string(),
            target_lang: "zh-CN".to_string(),
            system_prompt: None,
            prompt_version: 1,
            profile_hash: "0123456789abcdef".to_string(),
            source: "global".to_string(),
        };
        let blocks = vec![
            TranslateInputBlock {
                block_index: 0,
                source_hash: "h0".to_string(),
                text: "Mira arrived at Solis Basin.".to_string(),
            },
            TranslateInputBlock {
                block_index: 1,
                source_hash: "h1".to_string(),
                text: "Master Vaelen checked the lens.".to_string(),
            },
            TranslateInputBlock {
                block_index: 2,
                source_hash: "h2".to_string(),
                text: "The desert night grew quiet.".to_string(),
            },
        ];
        let glossary = vec![GlossaryPromptEntry {
            source_term: "Solis Basin".to_string(),
            target_term: "索利斯盆地".to_string(),
            note: "地名".to_string(),
            locked: true,
        }];
        let opts = BisectionOptions {
            retry_base_delay_ms: 5,
            ..Default::default()
        };

        let out = translate_batch_with_bisection(
            adapter.as_ref(),
            &cfg,
            &blocks,
            &glossary,
            &BatchContext::default(),
            &opts,
        )
        .await
        .unwrap();

        assert_eq!(out.failed.len(), 0);
        assert_eq!(out.translated.len(), 3);
        assert!(out.bisection_splits >= 1);
        assert_eq!(out.locked_repairs, 1);
        assert!(out.translated.get(&0).unwrap().contains("索利斯盆地"));
    }

    #[test]
    fn translation_messages_include_book_context_sliding_window_and_lookahead() {
        let req = BatchTranslateRequest {
            blocks: vec![TranslateInputBlock {
                block_index: 5,
                source_hash: "h5".to_string(),
                text: "Mira checked the lens.".to_string(),
            }],
            target_lang: "zh-CN".to_string(),
            glossary: vec![GlossaryPromptEntry {
                source_term: "lens".to_string(),
                target_term: "镜片".to_string(),
                note: String::new(),
                locked: true,
            }],
            readonly_context: vec![ReadonlyContextPair {
                source: "Before dawn.".to_string(),
                translated: "黎明前。".to_string(),
            }],
            lookahead_sources: vec!["The bell struck four.".to_string()],
            book_title: Some("The Glass Meridian".to_string()),
            book_description: Some("A quiet astronomical novel.".to_string()),
            chapter_title: Some("Chapter 1 · The Salt Horizon".to_string()),
            chapter_reference: Some("Before dawn. Mira checked the lens. The bell struck four.".to_string()),
            custom_system_prompt: Some("文学克制风格".to_string()),
            frequency_penalty: None,
            repair_instruction: None,
        };
        let msgs = build_translation_messages(&req);
        assert_eq!(msgs.len(), 2);
        // Static prefix in system message for Prompt Caching
        assert!(msgs[0].content.contains("文学克制风格"));
        assert!(msgs[0].content.contains("<book_context>"));
        assert!(msgs[0].content.contains("The Glass Meridian"));
        assert!(msgs[0].content.contains("Chapter 1 · The Salt Horizon"));
        assert!(msgs[0].content.contains("<glossary>"));
        assert!(msgs[0].content.contains("<chapter_reference_readonly"));
        // Dynamic per-batch suffix in user message
        assert!(msgs[1].content.contains("<context_readonly"));
        assert!(msgs[1].content.contains("<lookahead_readonly"));
        assert!(msgs[1].content.contains("The bell struck four."));
    }
}
