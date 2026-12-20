//! Book-scoped glossary CRUD and LLM excerpt term extraction (`translations/<lang>.json`).

use std::collections::HashSet;

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::error::{AppError, AppResult};
use crate::library::{load_book, BookRow};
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
    let mut out = state.storage.load_translation_doc(book.as_ref(), lang).await?.glossary.clone();
    out.sort_by(|a, b| a.source_term.cmp(&b.source_term));
    Ok(out)
}

async fn mutate_book_glossary<R>(
    state: &AppState,
    book: &BookRow,
    lang: &str,
    f: impl FnOnce(&mut Vec<GlossaryEntry>) -> AppResult<R>,
) -> AppResult<R> {
    state
        .storage
        .mutate_translation_doc(book.as_ref(), lang, |doc| {
            let out = f(&mut doc.glossary)?;
            doc.glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
            Ok(out)
        })
        .await
}

pub async fn list_glossary(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntry>>> {
    let book = load_book(&state.db, &book_id).await?;
    let lang = resolve_target_lang(&state.db).await?;
    Ok(Json(load_sorted_glossary(&state, &book, &lang).await?))
}

pub async fn create_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntry>> {
    let (src, tgt) = (req.source_term.trim().to_string(), req.target_term.trim().to_string());
    if src.is_empty() || tgt.is_empty() {
        return Err(AppError::BadRequest("原词和译名均不能为空".into()));
    }
    let book = load_book(&state.db, &book_id).await?;
    let lang = resolve_target_lang(&state.db).await?;
    let (id, note) = (Uuid::now_v7().to_string(), req.note.unwrap_or_default().trim().to_string());

    let entry = mutate_book_glossary(&state, &book, &lang, |glossary| {
        if glossary.iter().any(|g| g.source_term == src) {
            return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
        }
        let entry = GlossaryEntry { id, source_term: src, target_term: tgt, note };
        glossary.push(entry.clone());
        Ok(entry)
    })
    .await?;
    Ok(Json(entry))
}

pub async fn update_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path((book_id, entry_id)): Path<(String, String)>,
    Json(req): Json<UpdateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntry>> {
    let new_src = match req.source_term {
        Some(s) if s.trim().is_empty() => return Err(AppError::BadRequest("原词不能为空".into())),
        Some(s) => Some(s.trim().to_string()),
        None => None,
    };
    let new_tgt = match req.target_term {
        Some(s) if s.trim().is_empty() => return Err(AppError::BadRequest("译名不能为空".into())),
        Some(s) => Some(s.trim().to_string()),
        None => None,
    };
    let new_note = req.note.map(|n| n.trim().to_string());
    let book = load_book(&state.db, &book_id).await?;
    let lang = resolve_target_lang(&state.db).await?;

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
    })
    .await?;
    Ok(Json(updated))
}

pub async fn delete_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path((book_id, entry_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let book = load_book(&state.db, &book_id).await?;
    let lang = resolve_target_lang(&state.db).await?;
    mutate_book_glossary(&state, &book, &lang, |glossary| {
        let before = glossary.len();
        glossary.retain(|g| g.id != entry_id);
        if glossary.len() == before {
            return Err(AppError::NotFound("术语条目不存在".into()));
        }
        Ok(())
    })
    .await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn extract_book_glossary(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntry>>> {
    let book = load_book(&state.db, &book_id).await?;
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;
    let preflight = state.storage.get_preflight(book.as_ref()).await?;

    let mut excerpt = String::new();
    for c in preflight.chapters.iter().filter(|c| !c.auto_skip) {
        if excerpt.len() >= 12_000 { break; }
        if let Ok(blocks) = state.storage.read_chapter_blocks(book.as_ref(), &c.spine_href).await {
            for b in blocks {
                if excerpt.len() >= 12_000 { break; }
                excerpt.push_str(&b.text);
                excerpt.push('\n');
            }
        }
    }

    if !excerpt.trim().is_empty() {
        let raw = state
            .llm
            .extract_glossary(&cfg, &book.title, &book.description, &excerpt)
            .await
            .map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;

        let parsed_terms = parse_glossary_extraction_output(&raw);
        if !parsed_terms.is_empty() {
            let terms = mutate_book_glossary(&state, &book, &cfg.target_lang, |glossary| {
                let mut seen: HashSet<String> = glossary.iter().map(|g| g.source_term.to_lowercase()).collect();
                for mut term in parsed_terms {
                    if seen.insert(term.source_term.to_lowercase()) {
                        term.id = Uuid::now_v7().to_string();
                        glossary.push(term);
                    }
                }
                glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
                Ok(glossary.clone())
            })
            .await?;
            return Ok(Json(terms));
        }
    }
    Ok(Json(load_sorted_glossary(&state, &book, &cfg.target_lang).await?))
}
