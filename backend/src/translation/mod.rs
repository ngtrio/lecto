//! Core bilingual translation engine:
//! - Global single-slot background job runtime (`Mutex<Option<JobSlot>>` + `AbortHandle`)
//! - Token/paragraph batching, sliding-window context assembly & chapter cache reads

pub mod glossary;
pub mod workbench;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;

use crate::auth::{AdminUser, AuthUser};
use crate::epub::{estimate_tokens, normalize_rel_href, TranslatableBlock};
use crate::error::{AppError, AppResult};
use crate::library::{load_book, BookRow};
use crate::llm::{
    require_global_ai_config, resolve_target_lang, translate_batch, BatchContext, BatchOutcome,
    FailedBlock, LlmError, ReadonlyContextPair, ResolvedAiConfig,
};
use crate::state::AppState;
use crate::storage::{BookTranslationDoc, GlossaryEntry, StorageError, StoredBlock};

pub use glossary::{
    create_glossary_entry, delete_glossary_entry, extract_book_glossary, list_glossary,
    update_glossary_entry,
};
pub use workbench::{get_book_translation_workbench, get_chapter_proof, retry_chapter_block};

pub(super) const MAX_BLOCKS_PER_BATCH: usize = 24;
const MAX_TOKENS_PER_BATCH: usize = 1600;
const BLOCK_MARKUP_OVERHEAD_TOKENS: usize = 8;
const SLIDING_WINDOW_BLOCKS: usize = 5;
const MAX_CONSECUTIVE_BATCH_ERRORS: usize = 3;

// ============================================================================
// Core DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct TranslatedBlockDto {
    pub block_index: i32,
    pub source_hash: String,
    pub translated_text: String,
}

impl From<&StoredBlock> for TranslatedBlockDto {
    fn from(b: &StoredBlock) -> Self {
        Self { block_index: b.i, source_hash: b.h.clone(), translated_text: b.t.clone() }
    }
}

#[derive(Debug, Deserialize)]
pub struct ChapterHrefQuery {
    pub href: String,
}

#[derive(Debug, Serialize)]
pub struct ChapterTranslationsResponse {
    pub blocks: Vec<TranslatedBlockDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationJobDto {
    pub book_id: String,
    pub status: String,
    pub total_chapters: i32,
    pub completed_chapters: i32,
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub failed_blocks_count: i32,
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_chapter_href: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_chapter_title: Option<String>,
    pub pause_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTranslationJobRequest {
    pub book_id: String,
    #[serde(default)]
    pub target_chapters: Option<Vec<String>>,
    #[serde(default)]
    pub allow_same_language: bool,
    #[serde(default)]
    pub force_retranslate: bool,
}

// ============================================================================
// Single-Slot In-Memory Job Runtime
// ============================================================================

fn is_shelf_visible(status: &str) -> bool {
    matches!(status, "running" | "paused" | "completed_with_errors")
}

struct TargetChapter {
    spine_href: String,
    title: String,
    block_hashes: Vec<String>,
}

pub(super) struct JobSlot {
    pub(super) job: TranslationJobDto,
    pub(super) abort: Option<AbortHandle>,
    pub(super) failed_blocks: HashMap<String, HashMap<i32, String>>,
}

#[derive(Default)]
pub struct TranslationRuntime(pub(super) Mutex<Option<JobSlot>>);

impl TranslationRuntime {
    pub fn evict_book_caches(&self, book_id: &str) {
        if let Some(slot) = self.0.lock().unwrap().take_if(|s| s.job.book_id == book_id)
            && let Some(h) = slot.abort
        {
            h.abort();
        }
    }

    pub fn shelf_job(&self) -> Option<TranslationJobDto> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| &s.job)
            .filter(|j| is_shelf_visible(&j.status))
            .cloned()
    }

    pub fn active_job_progress(&self, book_id: &str) -> Option<TranslationJobDto> {
        self.shelf_job().filter(|j| j.book_id == book_id)
    }

    fn is_running(&self) -> bool {
        self.0.lock().unwrap().as_ref().is_some_and(|s| s.job.status == "running")
    }

    fn update_current_task(&self, f: impl FnOnce(&mut JobSlot)) -> bool {
        let task_id = tokio::task::id();
        let mut guard = self.0.lock().unwrap();
        if let Some(slot) = guard.as_mut()
            && slot.abort.as_ref().is_some_and(|h| h.id() == task_id)
        {
            f(slot);
            if slot.job.status != "running" {
                slot.abort = None;
            }
            true
        } else {
            false
        }
    }
}

async fn run_background_job(
    state: AppState,
    book: BookRow,
    cfg: ResolvedAiConfig,
    chapters: Vec<TargetChapter>,
) {
    let mut consecutive_batch_errors = 0usize;
    let mut pause_error: Option<String> = None;

    for ch in chapters {
        let cur_doc = match state.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await {
            Ok(d) => d,
            Err(e) => {
                pause_error = Some(format!("读取译文文件失败：{e}"));
                break;
            }
        };
        if chapter_fully_cached(&cur_doc, &ch.spine_href, &ch.block_hashes) {
            if !state.translation.update_current_task(|s| s.job.completed_chapters += 1) { return; }
            continue;
        }

        let blocks = match state.storage.read_chapter_blocks(book.as_ref(), &ch.spine_href).await {
            Ok(b) => b,
            Err(e) => {
                pause_error = Some(format!("读取章节失败（可直接继续）：{e}"));
                break;
            }
        };

        let cached = chapter_block_map(&cur_doc, &ch.spine_href);
        let (mut valid_cached, mut missing) = (HashMap::new(), Vec::new());
        for b in &blocks {
            match cached.get(&b.block_index).filter(|c| c.h == b.source_hash) {
                Some(c) => { valid_cached.insert(b.block_index, c.t.clone()); }
                None => missing.push(b.clone()),
            }
        }
        if missing.is_empty() {
            if !state.translation.update_current_task(|s| s.job.completed_chapters += 1) { return; }
            continue;
        }

        if !state.translation.update_current_task(|s| {
            s.job.current_chapter_href = Some(ch.spine_href.clone());
            s.job.current_chapter_title = Some(ch.title.clone());
        }) {
            return;
        }

        if let Err(llm_err) = translate_chapter_batches(
            &state, &book, &ch.spine_href, &ch.title, &cfg, &blocks, valid_cached,
            missing, &cur_doc.glossary, &mut consecutive_batch_errors,
        )
        .await
        {
            pause_error = Some(if consecutive_batch_errors >= MAX_CONSECUTIVE_BATCH_ERRORS {
                format!("连续 {MAX_CONSECUTIVE_BATCH_ERRORS} 批失败已自动暂停（可直接继续）：{llm_err}")
            } else {
                format!("翻译任务已自动暂停（可直接继续）：{llm_err}")
            });
            break;
        }

        if !state.translation.update_current_task(|s| s.job.completed_chapters += 1) { return; }
    }

    state.translation.update_current_task(|s| {
        s.job.current_chapter_href = None;
        s.job.current_chapter_title = None;
        if let Some(msg) = pause_error {
            s.job.status = "paused".into();
            s.job.pause_reason = Some(msg);
        } else {
            s.job.status = if s.job.failed_blocks_count > 0 { "completed_with_errors" } else { "completed" }.into();
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn translate_chapter_batches(
    state: &AppState,
    book: &BookRow,
    spine_href: &str,
    chapter_title: &str,
    cfg: &ResolvedAiConfig,
    all_blocks: &[TranslatableBlock],
    mut translated_by_idx: HashMap<i32, String>,
    missing: Vec<TranslatableBlock>,
    glossary: &[GlossaryEntry],
    consecutive_batch_errors: &mut usize,
) -> Result<(), LlmError> {
    for batch in split_into_batches(missing) {
        let start_idx = batch.first().map_or(0, |b| b.block_index);
        let end_idx = batch.last().map_or(start_idx, |b| b.block_index);
        let ctx = build_batch_context(all_blocks, &translated_by_idx, start_idx, end_idx, &book.title, &book.description, chapter_title);

        let outcome = match translate_batch(&state.llm, cfg, &batch, glossary, &ctx).await {
            Ok(o) => o,
            Err(e) => {
                let reason = e.to_string();
                BatchOutcome {
                    failed: batch.iter().map(|b| FailedBlock { block_index: b.block_index, reason: reason.clone() }).collect(),
                    ..Default::default()
                }
            }
        };

        let mut persisted = Vec::new();
        for b in &batch {
            if let Some(tr) = outcome.translated.get(&b.block_index) {
                translated_by_idx.insert(b.block_index, tr.clone());
                persisted.push(StoredBlock { i: b.block_index, h: b.source_hash.clone(), t: tr.clone() });
            }
        }

        if !persisted.is_empty()
            && let Err(e) = state.storage.upsert_chapter_blocks(book.as_ref(), spine_href, &cfg.target_lang, &persisted).await
        {
            return Err(LlmError(format!("写入译文文件失败: {e}")));
        }

        if !state.translation.update_current_task(|s| {
            if let Some(fm) = s.failed_blocks.get_mut(spine_href) {
                for blk in &persisted { fm.remove(&blk.i); }
            }
            if !outcome.failed.is_empty() {
                let fm = s.failed_blocks.entry(spine_href.to_string()).or_default();
                for f in &outcome.failed { fm.insert(f.block_index, f.reason.clone()); }
            }
            s.job.failed_blocks_count += outcome.failed.len() as i32;
            s.job.actual_input_tokens = s.job.actual_input_tokens.saturating_add(outcome.input_tokens as i32);
            s.job.actual_output_tokens = s.job.actual_output_tokens.saturating_add(outcome.output_tokens as i32);
            s.job.completed_blocks = (s.job.completed_blocks + persisted.len() as i32).min(s.job.total_blocks);
        }) {
            return Ok(());
        }

        if persisted.is_empty() && !outcome.failed.is_empty() {
            *consecutive_batch_errors += 1;
            if *consecutive_batch_errors >= MAX_CONSECUTIVE_BATCH_ERRORS {
                return Err(LlmError(outcome.failed[0].reason.clone()));
            }
        } else {
            *consecutive_batch_errors = 0;
        }
    }
    Ok(())
}

// ============================================================================
// Context Builder, Batch Splitter & Storage Helpers
// ============================================================================

pub(super) fn build_batch_context(
    all_blocks: &[TranslatableBlock],
    translated_by_idx: &HashMap<i32, String>,
    start_idx: i32,
    end_idx: i32,
    book_title: &str,
    book_description: &str,
    chapter_title: &str,
) -> BatchContext {
    let mut prev: Vec<ReadonlyContextPair> = all_blocks
        .iter()
        .filter(|b| b.block_index < start_idx)
        .rev()
        .filter_map(|b| translated_by_idx.get(&b.block_index).map(|tr| ReadonlyContextPair { source: b.text.clone(), translated: tr.clone() }))
        .take(SLIDING_WINDOW_BLOCKS)
        .collect();
    prev.reverse();

    let lookahead_sources = all_blocks.iter().filter(|b| b.block_index > end_idx).take(2).map(|b| b.text.clone()).collect();
    BatchContext {
        book_title: Some(book_title.into()),
        book_description: (!book_description.trim().is_empty()).then(|| book_description.into()),
        chapter_title: (!chapter_title.trim().is_empty()).then(|| chapter_title.into()),
        readonly_context: prev,
        lookahead_sources,
    }
}

fn split_into_batches(blocks: Vec<TranslatableBlock>) -> Vec<Vec<TranslatableBlock>> {
    let block_tok = |s: &str| estimate_tokens(s) + BLOCK_MARKUP_OVERHEAD_TOKENS;
    let (mut batches, mut cur, mut cur_tok) = (Vec::<Vec<TranslatableBlock>>::new(), Vec::new(), 0usize);
    for blk in blocks {
        let bt = block_tok(&blk.text);
        if !cur.is_empty() && (cur.len() >= MAX_BLOCKS_PER_BATCH || cur_tok + bt > MAX_TOKENS_PER_BATCH) {
            batches.push(std::mem::take(&mut cur));
            cur_tok = 0;
        }
        cur_tok += bt;
        cur.push(blk);
    }
    if !cur.is_empty() { batches.push(cur); }

    if batches.len() >= 2 && batches.last().unwrap().len() <= 2 {
        let prev = &batches[batches.len() - 2];
        let last = batches.last().unwrap();
        let combined_tok: usize = prev.iter().chain(last.iter()).map(|b| block_tok(&b.text)).sum();
        if prev.len() + last.len() <= MAX_BLOCKS_PER_BATCH + 2 && combined_tok <= (MAX_TOKENS_PER_BATCH * 12) / 10 {
            let tail = batches.pop().unwrap();
            batches.last_mut().unwrap().extend(tail);
        }
    }
    batches
}

pub(super) fn chapter_block_map<'a>(doc: &'a BookTranslationDoc, href: &str) -> HashMap<i32, &'a StoredBlock> {
    doc.chapters
        .get(&normalize_rel_href(href))
        .map(|list| list.iter().map(|b| (b.i, b)).collect())
        .unwrap_or_default()
}

fn chapter_fully_cached(doc: &BookTranslationDoc, href: &str, block_hashes: &[String]) -> bool {
    let cm = chapter_block_map(doc, href);
    block_hashes.iter().enumerate().all(|(i, h)| cm.get(&(i as i32)).is_some_and(|c| c.h == *h))
}

fn count_target_blocks(chapters: &[TargetChapter], doc: &BookTranslationDoc) -> (i32, i32) {
    let (mut total, mut done) = (0i32, 0i32);
    for ch in chapters {
        total += ch.block_hashes.len() as i32;
        let cm = chapter_block_map(doc, &ch.spine_href);
        done += ch.block_hashes.iter().enumerate().filter(|(i, h)| cm.get(&(*i as i32)).is_some_and(|c| c.h == **h)).count() as i32;
    }
    (total, done)
}

// ============================================================================
// Reader Bilingual Cache & Job Lifecycle HTTP Handlers
// ============================================================================

pub async fn get_chapter_translations(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterHrefQuery>,
) -> AppResult<Json<ChapterTranslationsResponse>> {
    let spine_href = normalize_rel_href(&query.href);
    if spine_href.is_empty() { return Err(AppError::BadRequest("缺少章节参数 href".into())); }
    let book = load_book(&state.db, &book_id).await?;
    let target_lang = resolve_target_lang(&state.db).await?;
    let doc = state.storage.load_translation_doc(book.as_ref(), &target_lang).await?;
    let blocks = doc.chapters.get(&spine_href).map(|list| list.iter().map(Into::into).collect()).unwrap_or_default();
    Ok(Json(ChapterTranslationsResponse { blocks }))
}

pub async fn create_translation_job(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<CreateTranslationJobRequest>,
) -> AppResult<Json<TranslationJobDto>> {
    let book = load_book(&state.db, &req.book_id).await?;
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;

    if state.translation.is_running() {
        return Err(AppError::Conflict("已有正在进行的后台翻译任务，请先停止或等待当前任务完成".into()));
    }

    let preflight = state.storage.get_preflight(book.as_ref()).await?;
    let (same_language, _) = preflight.eval_target(&cfg.target_lang);
    if same_language && !req.allow_same_language {
        return Err(AppError::BadRequest(format!(
            "探测到正文语种（{}）与目标语种（{}）一致，已自动防呆跳过翻译",
            preflight.detected_language_label, cfg.target_lang
        )));
    }

    let explicit_set: Option<HashSet<String>> = req
        .target_chapters
        .filter(|t| !t.is_empty())
        .map(|t| t.into_iter().map(|h| normalize_rel_href(&h)).collect());
    let chapters: Vec<TargetChapter> = preflight
        .chapters
        .iter()
        .filter(|c| !c.block_hashes.is_empty())
        .filter(|c| match &explicit_set {
            Some(set) => set.contains(&normalize_rel_href(&c.spine_href)),
            None => !c.auto_skip,
        })
        .map(|c| TargetChapter {
            spine_href: c.spine_href.clone(),
            title: if c.title.trim().is_empty() { c.spine_href.clone() } else { c.title.clone() },
            block_hashes: c.block_hashes.clone(),
        })
        .collect();
    if chapters.is_empty() { return Err(AppError::BadRequest("没有需要翻译的正文章节".into())); }

    let target_hrefs: Vec<String> = chapters.iter().map(|c| c.spine_href.clone()).collect();
    if req.force_retranslate {
        state
            .storage
            .mutate_translation_doc(book.as_ref(), &cfg.target_lang, |doc| {
                for h in &target_hrefs {
                    doc.chapters.remove(&normalize_rel_href(h));
                }
                Ok::<_, StorageError>(())
            })
            .await?;
    }
    let doc = state.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await?;
    let (total_blocks, completed_blocks) = count_target_blocks(&chapters, &doc);

    let dto = {
        let mut guard = state.translation.0.lock().unwrap();
        if guard.as_ref().is_some_and(|s| s.job.status == "running") {
            return Err(AppError::Conflict("已有正在进行的后台翻译任务，请先停止或等待当前任务完成".into()));
        }
        let mut failed_blocks = guard
            .take()
            .filter(|s| s.job.book_id == book.id)
            .map(|s| s.failed_blocks)
            .unwrap_or_default();
        for href in &target_hrefs {
            failed_blocks.remove(href);
        }
        let job = TranslationJobDto {
            book_id: book.id.clone(),
            status: "running".into(),
            total_chapters: chapters.len() as i32,
            completed_chapters: 0,
            total_blocks,
            completed_blocks,
            failed_blocks_count: 0,
            actual_input_tokens: 0,
            actual_output_tokens: 0,
            current_chapter_href: None,
            current_chapter_title: None,
            pause_reason: None,
        };
        let dto = job.clone();
        let task_state = state.clone();
        let handle = tokio::spawn(run_background_job(task_state, book, cfg, chapters));
        *guard = Some(JobSlot {
            job,
            abort: Some(handle.abort_handle()),
            failed_blocks,
        });
        dto
    };

    Ok(Json(dto))
}

pub async fn stop_translation_job(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let mut guard = state.translation.0.lock().unwrap();
    let slot = guard
        .as_mut()
        .filter(|s| s.job.book_id == book_id)
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".into()))?;
    if slot.job.status != "running" {
        return Err(AppError::BadRequest(format!("当前状态（{}）无需停止", slot.job.status)));
    }
    if let Some(h) = slot.abort.take() {
        h.abort();
    }
    slot.job.status = "paused".into();
    slot.job.current_chapter_href = None;
    slot.job.current_chapter_title = None;
    slot.job.pause_reason = Some("管理员手动停止".into());
    Ok(Json(slot.job.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_into_batches_keeps_long_paragraphs_grouped_and_merges_orphan_tail() {
        let mk = |n: i32, s: &str| (0..n).map(|i| TranslatableBlock { block_index: i, source_hash: format!("h{i}"), text: s.into() }).collect();
        let b1 = split_into_batches(mk(5, &"a".repeat(1100)));
        assert_eq!((b1.len(), b1[0].len()), (1, 5));
        let b2 = split_into_batches(mk(6, &"汉".repeat(500)));
        assert_eq!((b2.len(), b2[0].len(), b2[1].len()), (2, 3, 3));
        let b3 = split_into_batches(mk(25, "A short literary sentence."));
        assert_eq!((b3.len(), b3[0].len()), (1, 25));
        let b4 = split_into_batches(mk(50, "Yes."));
        assert_eq!((b4.len(), b4[0].len(), b4[1].len()), (2, 24, 26));
    }
}
