//! AES-256-GCM API key encryption, single-row `ai_configs` database access,
//! and Admin Global AI Settings HTTP handlers.

use std::time::Instant;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use axum::extract::State;
use axum::Json;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::FromRow;

use crate::auth::AdminUser;
use crate::db::DbPool;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const ENC_PREFIX: &str = "v1:";
pub const DEFAULT_TARGET_LANG: &str = "zh-CN";

fn normalize_lang(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { DEFAULT_TARGET_LANG.into() } else { trimmed.into() }
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

// ============================================================================
// AES-256-GCM API Key Encryption & Masking
// ============================================================================

fn aes_cipher(master_secret: &[u8; 32]) -> AppResult<Aes256Gcm> {
    let mut h = Sha256::new();
    h.update(b"lecto-ai-api-key-aes256gcm-v1:");
    h.update(master_secret);
    Aes256Gcm::new_from_slice(&h.finalize()).map_err(|e| AppError::internal(format!("初始化 AES-GCM 失败: {e}")))
}

pub fn encrypt_api_key(master_secret: &[u8; 32], plaintext: &str) -> AppResult<String> {
    let trimmed = plaintext.trim();
    if trimmed.is_empty() { return Ok(String::new()); }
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
    if trimmed.is_empty() { return Ok(String::new()); }
    let encoded = trimmed.strip_prefix(ENC_PREFIX).ok_or_else(|| AppError::internal("不支持的 API Key 密文格式"))?;
    let payload = B64.decode(encoded).map_err(|e| AppError::internal(format!("解码 API Key 密文失败: {e}")))?;
    if payload.len() <= 12 { return Err(AppError::internal("API Key 密文长度非法")); }
    let (nonce, ct) = payload.split_at(12);
    let plain = aes_cipher(master_secret)?
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| AppError::internal("解密 API Key 失败（密钥可能已变更）"))?;
    String::from_utf8(plain).map_err(|e| AppError::internal(format!("API Key 非 UTF-8: {e}")))
}

pub fn mask_api_key(plaintext: &str) -> String {
    let chars: Vec<char> = plaintext.trim().chars().collect();
    match chars.len() {
        0 => String::new(),
        1..=8 => "****".into(),
        n => format!("{}****{}", chars[..4].iter().collect::<String>(), chars[n - 4..].iter().collect::<String>()),
    }
}

// ============================================================================
// Resolved Global AI Config (Single-Row `ai_configs` Table)
// ============================================================================

#[derive(Debug, Clone, FromRow)]
struct AiConfigRow {
    base_url: String,
    api_key_encrypted: String,
    translate_model: String,
    lookup_model: Option<String>,
    target_lang: String,
    system_prompt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedAiConfig {
    pub base_url: String,
    pub api_key: String,
    pub translate_model: String,
    pub lookup_model: String,
    pub target_lang: String,
    pub system_prompt: Option<String>,
}

async fn load_global_ai_row(db: &DbPool) -> AppResult<Option<AiConfigRow>> {
    Ok(sqlx::query_as("SELECT * FROM ai_configs LIMIT 1").fetch_optional(db).await?)
}

pub async fn resolve_global_ai_config(db: &DbPool, secret_key: &[u8; 32]) -> AppResult<Option<ResolvedAiConfig>> {
    let Some(m) = load_global_ai_row(db).await? else { return Ok(None) };
    let api_key = decrypt_api_key(secret_key, &m.api_key_encrypted)?;
    let lookup_model = non_empty_trimmed(m.lookup_model.as_deref()).unwrap_or_else(|| m.translate_model.clone());
    Ok(Some(ResolvedAiConfig {
        base_url: m.base_url,
        api_key,
        translate_model: m.translate_model,
        lookup_model,
        target_lang: normalize_lang(&m.target_lang),
        system_prompt: m.system_prompt,
    }))
}

pub async fn require_global_ai_config(db: &DbPool, secret_key: &[u8; 32]) -> AppResult<ResolvedAiConfig> {
    resolve_global_ai_config(db, secret_key)
        .await?
        .ok_or_else(|| AppError::BadRequest("AI_NOT_CONFIGURED: 尚未配置全局 AI 接口，请先在管理后台配置".into()))
}

pub async fn resolve_target_lang(db: &DbPool) -> AppResult<String> {
    Ok(load_global_ai_row(db).await?.map_or_else(|| DEFAULT_TARGET_LANG.into(), |r| normalize_lang(&r.target_lang)))
}

pub async fn load_ai_workbench_meta(db: &DbPool) -> AppResult<(String, Option<String>, Option<String>)> {
    Ok(match load_global_ai_row(db).await? {
        Some(r) => (normalize_lang(&r.target_lang), non_empty_trimmed(Some(&r.translate_model)), r.system_prompt),
        None => (DEFAULT_TARGET_LANG.into(), None, None),
    })
}

// ============================================================================
// Global AI Settings HTTP API
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct AiConfigDto {
    pub configured: bool,
    pub base_url: String,
    pub api_key_masked: String,
    pub has_api_key: bool,
    pub translate_model: String,
    pub lookup_model: Option<String>,
    pub target_lang: String,
    pub system_prompt: Option<String>,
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
            target_lang: normalize_lang(&m.target_lang),
            system_prompt: m.system_prompt,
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

pub async fn get_admin_ai_config(State(state): State<AppState>, AdminUser(_): AdminUser) -> AppResult<Json<AiConfigDto>> {
    let dto = match load_global_ai_row(&state.db).await? {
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
    let existing = load_global_ai_row(&state.db).await?;
    let base_url = validate_base_url(req.base_url.as_deref().unwrap_or(""))?;
    let translate_model = non_empty_trimmed(req.translate_model.as_deref())
        .ok_or_else(|| AppError::BadRequest("翻译模型名称不能为空".into()))?;
    let lookup_model = non_empty_trimmed(req.lookup_model.as_deref());
    let target_lang = normalize_lang(req.target_lang.as_deref().unwrap_or(""));
    let system_prompt = non_empty_trimmed(req.system_prompt.as_deref());

    let api_key_encrypted = if req.clear_api_key {
        String::new()
    } else if let Some(k) = non_empty_trimmed(req.api_key.as_deref()) {
        encrypt_api_key(&state.config.secret_key, &k)?
    } else {
        existing.map_or_else(String::new, |ex| ex.api_key_encrypted)
    };

    sqlx::query(
        "INSERT INTO ai_configs (id, base_url, api_key_encrypted, translate_model, lookup_model, target_lang, system_prompt)
         VALUES (1, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
            base_url = excluded.base_url, api_key_encrypted = excluded.api_key_encrypted,
            translate_model = excluded.translate_model, lookup_model = excluded.lookup_model,
            target_lang = excluded.target_lang, system_prompt = excluded.system_prompt",
    )
    .bind(&base_url).bind(&api_key_encrypted).bind(&translate_model)
    .bind(&lookup_model).bind(&target_lang).bind(&system_prompt)
    .execute(&state.db)
    .await?;

    let saved = AiConfigRow { base_url, api_key_encrypted, translate_model, lookup_model, target_lang, system_prompt };
    Ok(Json(AiConfigDto::from_row(saved, &state.config.secret_key)?))
}

pub async fn test_admin_ai_config(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<TestAiConfigRequest>,
) -> AppResult<Json<TestAiConnectionResponse>> {
    let saved = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let base_url = match non_empty_trimmed(req.base_url.as_deref()) {
        Some(u) => validate_base_url(&u)?,
        None => saved.as_ref().map(|c| c.base_url.clone()).ok_or_else(|| AppError::BadRequest("请提供 Base URL 或先保存 AI 配置".into()))?,
    };
    let model = non_empty_trimmed(req.model.as_deref())
        .or_else(|| saved.as_ref().map(|c| c.translate_model.clone()))
        .ok_or_else(|| AppError::BadRequest("请提供测试模型名称".into()))?;
    let api_key = non_empty_trimmed(req.api_key.as_deref())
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
}
