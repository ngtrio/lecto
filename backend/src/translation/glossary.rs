//! Book-scoped glossary CRUD and LLM excerpt term extraction (`translations/<lang>.json`).

use std::collections::HashSet;

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser};
use crate::db::{load_book, BookRow};
use crate::error::{require_non_empty, AppError, AppResult, OkResponse};
use crate::llm::{parse_glossary_extraction_output, require_global_ai_config, resolve_target_lang};
use crate::state::AppState;
use crate::storage::GlossaryEntry;

#[derive(Debug, Deserialize)]
pub struct CreateGlossaryRequest {
    pub source_term: String,
    pub target_term: String,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateGlossaryRequest {
    pub source_term: Option<String>,
    pub target_term: Option<String>,
    pub note: Option<String>,
}

async fn load_sorted_glossary(state: &AppState, book: &BookRow, lang: &str) -> AppResult<Vec<GlossaryEntry>> {
    let mut out = state.storage.load_translation_doc(book, lang).await?.glossary.clone();
    out.sort_by(|a, b| a.source_term.cmp(&b.source_term));
    Ok(out)
}

async fn mutate_book_glossary<R>(
    state: &AppState, book: &BookRow, lang: &str, f: impl FnOnce(&mut Vec<GlossaryEntry>) -> AppResult<R>,
) -> AppResult<R> {
    state.storage.mutate_translation_doc(book, lang, |doc| {
        let out = f(&mut doc.glossary)?;
        doc.glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
        Ok(out)
    }).await
}

pub async fn list_glossary(State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>) -> AppResult<Json<Vec<GlossaryEntry>>> {
    let (book, lang) = (load_book(&state.db, &book_id).await?, resolve_target_lang(&state.db).await?);
    Ok(Json(load_sorted_glossary(&state, &book, &lang).await?))
}

pub async fn create_glossary_entry(
    State(state): State<AppState>, AdminUser(_): AdminUser, Path(book_id): Path<String>, Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntry>> {
    let src = require_non_empty(&req.source_term, "原词和译名均不能为空")?.to_string();
    let tgt = require_non_empty(&req.target_term, "原词和译名均不能为空")?.to_string();
    let (book, lang) = (load_book(&state.db, &book_id).await?, resolve_target_lang(&state.db).await?);
    let note = req.note.unwrap_or_default().trim().to_string();
    let entry = mutate_book_glossary(&state, &book, &lang, |glossary| {
        if glossary.iter().any(|g| g.source_term == src) { return Err(AppError::Conflict("该书术语表中已存在该原词".into())); }
        let entry = GlossaryEntry { id: Uuid::now_v7().to_string(), source_term: src, target_term: tgt, note };
        glossary.push(entry.clone());
        Ok(entry)
    }).await?;
    Ok(Json(entry))
}

pub async fn update_glossary_entry(
    State(state): State<AppState>, AdminUser(_): AdminUser, Path((book_id, entry_id)): Path<(String, String)>, Json(req): Json<UpdateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntry>> {
    let new_src = req.source_term.as_deref().map(|s| require_non_empty(s, "原词不能为空").map(str::to_string)).transpose()?;
    let new_tgt = req.target_term.as_deref().map(|s| require_non_empty(s, "译名不能为空").map(str::to_string)).transpose()?;
    let new_note = req.note.map(|n| n.trim().to_string());
    let (book, lang) = (load_book(&state.db, &book_id).await?, resolve_target_lang(&state.db).await?);

    let updated = mutate_book_glossary(&state, &book, &lang, |glossary| {
        let pos = glossary.iter().position(|g| g.id == entry_id).ok_or_else(|| AppError::NotFound("术语条目不存在".into()))?;
        if let Some(ref s) = new_src && glossary.iter().enumerate().any(|(i, g)| i != pos && g.source_term == *s) {
            return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
        }
        let item = &mut glossary[pos];
        if let Some(s) = new_src { item.source_term = s; }
        if let Some(t) = new_tgt { item.target_term = t; }
        if let Some(n) = new_note { item.note = n; }
        Ok(item.clone())
    }).await?;
    Ok(Json(updated))
}

pub async fn delete_glossary_entry(
    State(state): State<AppState>, AdminUser(_): AdminUser, Path((book_id, entry_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let (book, lang) = (load_book(&state.db, &book_id).await?, resolve_target_lang(&state.db).await?);
    mutate_book_glossary(&state, &book, &lang, |glossary| {
        let before = glossary.len();
        glossary.retain(|g| g.id != entry_id);
        if glossary.len() == before { return Err(AppError::NotFound("术语条目不存在".into())); }
        Ok(())
    }).await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn extract_book_glossary(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntry>>> {
    let book = load_book(&state.db, &book_id).await?;
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;
    let preflight = state.storage.get_preflight(&book).await?;

    let mut excerpt = String::new();
    for c in preflight.chapters.iter().filter(|c| c.skip_reason.is_none()) {
        if excerpt.len() >= 12_000 { break; }
        if let Ok(blocks) = state.storage.read_chapter_blocks(&book, &c.spine_href).await {
            for b in blocks {
                if excerpt.len() >= 12_000 { break; }
                excerpt.push_str(&b.text);
                excerpt.push('\n');
            }
        }
    }
    if !excerpt.trim().is_empty() {
        let raw = state.llm.extract_glossary(&cfg, &book.title, &book.description, &excerpt)
            .await.map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;
        let parsed = parse_glossary_extraction_output(&raw);
        if !parsed.is_empty() {
            let terms = mutate_book_glossary(&state, &book, &cfg.target_lang, |glossary| {
                let mut seen: HashSet<String> = glossary.iter().map(|g| g.source_term.to_lowercase()).collect();
                for mut term in parsed {
                    if seen.insert(term.source_term.to_lowercase()) {
                        term.id = Uuid::now_v7().to_string();
                        glossary.push(term);
                    }
                }
                Ok(glossary.clone())
            }).await?;
            return Ok(Json(terms));
        }
    }
    Ok(Json(load_sorted_glossary(&state, &book, &cfg.target_lang).await?))
}
