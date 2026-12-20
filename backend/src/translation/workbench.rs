//! Admin translation workbench overview, on-demand chapter proof, and single-block retry.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::auth::AdminUser;
use crate::epub::normalize_rel_href;
use crate::error::{AppError, AppResult};
use crate::library::load_book;
use crate::llm::{load_ai_workbench_meta, require_global_ai_config, resolve_target_lang, translate_batch};
use crate::state::AppState;
use crate::storage::StoredBlock;

use super::{build_batch_context, chapter_block_map, ChapterHrefQuery, TranslationJobDto, MAX_BLOCKS_PER_BATCH};

#[derive(Debug, Clone, Serialize)]
pub struct AdminWorkbenchChapterDto {
    pub spine_href: String,
    pub title: String,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    pub status: String,
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub failed_blocks: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminBookWorkbenchDto {
    pub book_id: String,
    pub description: String,
    pub detected_language_label: String,
    pub same_language: bool,
    pub target_lang: String,
    pub translate_model: Option<String>,
    pub system_prompt: Option<String>,
    pub batch_size: i32,
    pub estimated_tokens: i32,
    pub status: String,
    pub active_job: Option<TranslationJobDto>,
    pub glossary_count: i32,
    pub total_body_chapters: i32,
    pub completed_chapters: i32,
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub failed_blocks_count: i32,
    pub chapters: Vec<AdminWorkbenchChapterDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminProofParagraphDto {
    pub block_index: i32,
    pub source: String,
    pub translated: Option<String>,
    pub status: String,
    pub error_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminChapterProofDto {
    pub spine_href: String,
    pub paragraphs: Vec<AdminProofParagraphDto>,
}

#[derive(Debug, Deserialize)]
pub struct RetryBlockRequest {
    pub spine_href: String,
    pub block_index: i32,
}

fn classify_block<'a>(
    idx: i32,
    hash: &str,
    cached_hash: Option<&str>,
    failed: Option<&'a HashMap<i32, String>>,
) -> (&'static str, Option<&'a str>) {
    if cached_hash == Some(hash) {
        ("translated", None)
    } else if let Some(r) = failed.and_then(|m| m.get(&idx)) {
        ("failed", Some(r.as_str()))
    } else {
        ("pending", None)
    }
}

pub async fn get_book_translation_workbench(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<AdminBookWorkbenchDto>> {
    let book = load_book(&state.db, &book_id).await?;
    let (target_lang, translate_model, system_prompt) = load_ai_workbench_meta(&state.db).await?;
    let preflight = state.storage.get_preflight(book.as_ref()).await?;
    let (same_language, estimated_tokens) = preflight.eval_target(&target_lang);

    let (failed_reasons, active_job) = match state
        .translation
        .0
        .lock()
        .unwrap()
        .as_ref()
        .filter(|s| s.job.book_id == book.id)
    {
        Some(s) => (s.failed_blocks.clone(), Some(s.job.clone())),
        None => (HashMap::new(), None),
    };
    let job_running_href = active_job
        .as_ref()
        .filter(|j| j.status == "running")
        .and_then(|j| j.current_chapter_href.as_deref());

    let doc = state.storage.load_translation_doc(book.as_ref(), &target_lang).await?;
    let glossary_count = doc.glossary.len() as i32;

    let (mut chapters, mut total_body_chapters, mut completed_chapters, mut total_blocks, mut completed_blocks, mut failed_blocks_count) =
        (Vec::with_capacity(preflight.chapters.len()), 0, 0, 0, 0, 0);

    for ch in &preflight.chapters {
        if ch.auto_skip || ch.block_hashes.is_empty() {
            chapters.push(AdminWorkbenchChapterDto {
                spine_href: ch.spine_href.clone(), title: ch.title.clone(), auto_skip: true, skip_reason: ch.skip_reason.clone(),
                status: "skip".into(), total_blocks: 0, completed_blocks: 0, failed_blocks: 0,
            });
            continue;
        }
        let cached = chapter_block_map(&doc, &ch.spine_href);
        let failed = failed_reasons.get(&ch.spine_href);
        let (mut done, mut fail) = (0, 0);
        for (i, hash) in ch.block_hashes.iter().enumerate() {
            let idx = i as i32;
            match classify_block(idx, hash, cached.get(&idx).map(|c| c.h.as_str()), failed).0 {
                "translated" => done += 1,
                "failed" => fail += 1,
                _ => {}
            }
        }
        let ch_total = ch.block_hashes.len() as i32;
        let ch_status = if job_running_href == Some(ch.spine_href.as_str()) {
            "running"
        } else if done >= ch_total && fail == 0 {
            "completed"
        } else if done > 0 || fail > 0 {
            "partial"
        } else {
            "untranslated"
        };
        total_body_chapters += 1;
        if ch_status == "completed" { completed_chapters += 1; }
        total_blocks += ch_total;
        completed_blocks += done;
        failed_blocks_count += fail;

        chapters.push(AdminWorkbenchChapterDto {
            spine_href: ch.spine_href.clone(), title: ch.title.clone(), auto_skip: false, skip_reason: None,
            status: ch_status.into(), total_blocks: ch_total, completed_blocks: done, failed_blocks: fail,
        });
    }

    let book_status = match active_job.as_ref().map(|j| j.status.as_str()) {
        Some("running") => "running",
        Some("paused") => "paused",
        _ if total_body_chapters > 0 && completed_chapters >= total_body_chapters && failed_blocks_count == 0 => "ready",
        _ if completed_blocks > 0 || failed_blocks_count > 0 => "partial",
        _ => "untranslated",
    };

    Ok(Json(AdminBookWorkbenchDto {
        book_id: book.id, description: book.description, detected_language_label: preflight.detected_language_label.clone(),
        same_language, target_lang, translate_model, system_prompt,
        batch_size: MAX_BLOCKS_PER_BATCH as i32, estimated_tokens: estimated_tokens as i32,
        status: book_status.into(), active_job, glossary_count, total_body_chapters, completed_chapters,
        total_blocks, completed_blocks, failed_blocks_count, chapters,
    }))
}

pub async fn get_chapter_proof(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterHrefQuery>,
) -> AppResult<Json<AdminChapterProofDto>> {
    let spine_href = normalize_rel_href(&query.href);
    if spine_href.is_empty() { return Err(AppError::BadRequest("缺少章节参数 href".into())); }
    let book = load_book(&state.db, &book_id).await?;
    let target_lang = resolve_target_lang(&state.db).await?;
    let source_blocks = state.storage.read_chapter_blocks(book.as_ref(), &spine_href).await?;
    let doc = state.storage.load_translation_doc(book.as_ref(), &target_lang).await?;
    let cached_map = chapter_block_map(&doc, &spine_href);
    let failed = state
        .translation
        .0
        .lock()
        .unwrap()
        .as_ref()
        .filter(|s| s.job.book_id == book.id)
        .and_then(|s| s.failed_blocks.get(&spine_href))
        .cloned();

    let paragraphs = source_blocks
        .into_iter()
        .map(|sb| {
            let cached_entry = cached_map.get(&sb.block_index);
            let (st, err) = classify_block(sb.block_index, &sb.source_hash, cached_entry.map(|c| c.h.as_str()), failed.as_ref());
            let translated = (st == "translated").then(|| cached_entry.unwrap().t.clone());
            AdminProofParagraphDto {
                block_index: sb.block_index,
                source: sb.text,
                translated,
                status: st.into(),
                error_reason: err.map(str::to_string),
            }
        })
        .collect();

    Ok(Json(AdminChapterProofDto { spine_href, paragraphs }))
}

pub async fn retry_chapter_block(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<RetryBlockRequest>,
) -> AppResult<Json<AdminProofParagraphDto>> {
    let spine_href = normalize_rel_href(&req.spine_href);
    if spine_href.is_empty() { return Err(AppError::BadRequest("spine_href 不能为空".into())); }
    let book = load_book(&state.db, &book_id).await?;
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;
    let source_blocks = state.storage.read_chapter_blocks(book.as_ref(), &spine_href).await?;
    let target = source_blocks.iter().find(|b| b.block_index == req.block_index).ok_or_else(|| AppError::NotFound("段落不存在".into()))?;
    let chapter_title = state
        .storage
        .get_manifest(book.as_ref())
        .await
        .ok()
        .and_then(|m| m.spine.iter().find(|s| s.href == spine_href).map(|s| s.title.clone()))
        .unwrap_or_else(|| spine_href.clone());

    let doc = state.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await?;
    let cached = chapter_block_map(&doc, &spine_href);
    let translated_by_idx: HashMap<i32, String> = source_blocks
        .iter()
        .filter_map(|sb| cached.get(&sb.block_index).filter(|st| st.h == sb.source_hash).map(|st| (sb.block_index, st.t.clone())))
        .collect();
    let ctx = build_batch_context(&source_blocks, &translated_by_idx, target.block_index, target.block_index, &book.title, &book.description, &chapter_title);

    let outcome = translate_batch(&state.llm, &cfg, std::slice::from_ref(target), &doc.glossary, &ctx)
        .await
        .map_err(|e| AppError::BadRequest(format!("重试翻译失败: {e}")))?;

    if let Some(text) = outcome.translated.get(&target.block_index) {
        let block = StoredBlock { i: target.block_index, h: target.source_hash.clone(), t: text.clone() };
        state.storage.upsert_chapter_blocks(book.as_ref(), &spine_href, &cfg.target_lang, &[block]).await?;
        if let Some(s) = state.translation.0.lock().unwrap().as_mut().filter(|s| s.job.book_id == book.id)
            && let Some(fm) = s.failed_blocks.get_mut(&spine_href)
        {
            fm.remove(&target.block_index);
        }
        return Ok(Json(AdminProofParagraphDto {
            block_index: target.block_index, source: target.text.clone(), translated: Some(text.clone()),
            status: "translated".into(), error_reason: None,
        }));
    }

    let reason = outcome.failed.first().map_or_else(|| "模型未返回有效译文".into(), |f| f.reason.clone());
    if let Some(s) = state.translation.0.lock().unwrap().as_mut().filter(|s| s.job.book_id == book.id) {
        s.failed_blocks.entry(spine_href).or_default().insert(target.block_index, reason.clone());
    }
    Ok(Json(AdminProofParagraphDto {
        block_index: target.block_index, source: target.text.clone(), translated: None,
        status: "failed".into(), error_reason: Some(reason),
    }))
}
