//! Bilingual translation engine:
//! - File-backed chapter translation & glossary bundle (`translations/<lang>.json` via `StorageService`)
//! - Local per-batch staging (`<data_dir>/staging/`) with single archive write to `books/` per job
//! - Pure in-memory job queue & live progress state (no SQLite `translation_jobs` table)
//! - Contextual word/sentence AI lookup SSE, glossary CRUD/extraction, workbench & block retry

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::epub::{estimate_tokens, normalize_rel_href, TranslatableBlock};
use crate::error::{AppError, AppResult};
use crate::library::{load_book, BookRow};
use crate::llm::{
    load_ai_workbench_meta, parse_glossary_extraction_output, resolve_global_ai_config,
    resolve_target_lang, translate_batch, BatchContext, BatchOutcome, FailedBlock, LlmClient,
    LlmError, LookupLlmRequest, ReadonlyContextPair, ResolvedAiConfig,
};
use crate::state::AppState;
use crate::storage::{BookTranslationDoc, GlossaryEntry, StorageError, StorageService, StoredBlock};

const MAX_BLOCKS_PER_BATCH: usize = 24;
const MAX_TOKENS_PER_BATCH: usize = 1600;
const BLOCK_MARKUP_OVERHEAD_TOKENS: usize = 8;
const SLIDING_WINDOW_BLOCKS: usize = 5;
const MAX_CONSECUTIVE_BATCH_ERRORS: usize = 3;

// ============================================================================
// HTTP DTOs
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
pub struct ChapterHrefQuery { pub href: String }

#[derive(Debug, Serialize)]
pub struct ChapterTranslationsResponse { pub blocks: Vec<TranslatedBlockDto> }

#[derive(Debug, Deserialize)]
pub struct LookupRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub chapter_title: Option<String>,
}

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

#[derive(Debug, Clone, Serialize)]
pub struct BookTranslationProgressDto {
    pub status: String,
    pub total_chapters: i32,
    pub completed_chapters: i32,
    pub failed_blocks_count: i32,
    pub pause_reason: Option<String>,
    pub total_blocks: Option<i32>,
    pub completed_blocks: Option<i32>,
    pub current_chapter_href: Option<String>,
    pub current_chapter_title: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TranslationJobDto {
    pub book_id: String,
    pub status: String,
    pub total_chapters: i32,
    pub completed_chapters: i32,
    pub failed_blocks_count: i32,
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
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

#[derive(Debug, Default, Deserialize)]
pub struct WorkbenchQuery {
    pub href: Option<String>,
    pub proof: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminWorkbenchChapterDto {
    pub spine_href: String,
    pub title: String,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    pub status: String,
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub batching_blocks: i32,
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
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
    pub chapters: Vec<AdminWorkbenchChapterDto>,
    pub proof: Option<AdminChapterProofDto>,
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
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub batching_blocks: i32,
    pub failed_blocks: i32,
    pub paragraphs: Vec<AdminProofParagraphDto>,
}

#[derive(Debug, Deserialize)]
pub struct RetryBlockRequest {
    pub spine_href: String,
    pub block_index: i32,
}

// ============================================================================
// Pure In-Memory Job Queue & Unified Runtime State
// ============================================================================

#[derive(Clone)]
struct LiveJob {
    job_id: u64,
    target_lang: String,
    status: &'static str,
    total_chapters: i32,
    completed_chapters: i32,
    failed_blocks_count: i32,
    actual_input_tokens: i32,
    actual_output_tokens: i32,
    pause_reason: Option<String>,
    total_blocks: i32,
    completed_blocks: i32,
    current_chapter_href: Option<String>,
    current_chapter_title: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl LiveJob {
    fn is_active(&self) -> bool {
        matches!(self.status, "queued" | "running")
    }

    fn to_dto(&self, book_id: &str) -> TranslationJobDto {
        TranslationJobDto {
            book_id: book_id.into(),
            status: self.status.into(),
            total_chapters: self.total_chapters,
            completed_chapters: self.completed_chapters,
            failed_blocks_count: self.failed_blocks_count,
            actual_input_tokens: self.actual_input_tokens,
            actual_output_tokens: self.actual_output_tokens,
            pause_reason: self.pause_reason.clone(),
        }
    }

    fn to_progress_dto(&self) -> Option<BookTranslationProgressDto> {
        if !matches!(self.status, "queued" | "running" | "paused" | "completed_with_errors") {
            return None;
        }
        let running = self.status == "running";
        Some(BookTranslationProgressDto {
            status: self.status.into(),
            total_chapters: self.total_chapters,
            completed_chapters: self.completed_chapters,
            failed_blocks_count: self.failed_blocks_count,
            pause_reason: self.pause_reason.clone(),
            total_blocks: running.then_some(self.total_blocks),
            completed_blocks: running.then_some(self.completed_blocks),
            current_chapter_href: running.then(|| self.current_chapter_href.clone()).flatten(),
            current_chapter_title: running.then(|| self.current_chapter_title.clone()).flatten(),
        })
    }
}

struct QueuedTask {
    job_id: u64,
    book: BookRow,
    cfg: ResolvedAiConfig,
    target_chapters: Vec<(String, String)>,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct RuntimeState {
    next_job_id: u64,
    jobs: HashMap<String, LiveJob>,
    queue: VecDeque<QueuedTask>,
    active_batch_blocks: HashMap<(String, String), HashSet<i32>>,
    failed_block_reasons: HashMap<(String, String), HashMap<i32, String>>,
}

pub struct TranslationService {
    storage: Arc<StorageService>,
    pub llm: LlmClient,
    rt: Mutex<RuntimeState>,
    job_notify: Notify,
}

impl TranslationService {
    pub fn start(storage: Arc<StorageService>, llm: LlmClient) -> Arc<Self> {
        let svc = Arc::new(Self {
            storage,
            llm,
            rt: Mutex::new(RuntimeState::default()),
            job_notify: Notify::new(),
        });
        let worker = Arc::clone(&svc);
        tokio::spawn(async move { worker.background_worker_loop().await });
        svc
    }

    pub fn evict_book_caches(&self, book_id: &str) {
        let mut rt = self.rt.lock().unwrap();
        if let Some(j) = rt.jobs.remove(book_id) {
            j.cancel.store(true, Ordering::SeqCst);
        }
        rt.queue.retain(|t| t.book.id != book_id);
        rt.active_batch_blocks.retain(|(bid, _), _| bid != book_id);
        rt.failed_block_reasons.retain(|(bid, _), _| bid != book_id);
    }

    pub fn active_job_progress(&self, book_id: &str) -> Option<BookTranslationProgressDto> {
        self.rt.lock().unwrap().jobs.get(book_id).and_then(LiveJob::to_progress_dto)
    }

    pub fn active_jobs_map(&self) -> HashMap<String, BookTranslationProgressDto> {
        self.rt
            .lock()
            .unwrap()
            .jobs
            .iter()
            .filter_map(|(id, j)| j.to_progress_dto().map(|dto| (id.clone(), dto)))
            .collect()
    }

    async fn background_worker_loop(self: Arc<Self>) {
        loop {
            let next = {
                let mut rt = self.rt.lock().unwrap();
                let mut picked = None;
                while let Some(task) = rt.queue.pop_front() {
                    if task.cancel.load(Ordering::SeqCst) { continue; }
                    if let Some(j) = rt.jobs.get_mut(&task.book.id).filter(|j| j.job_id == task.job_id && j.status == "queued") {
                        j.status = "running";
                        j.pause_reason = None;
                        picked = Some(task);
                        break;
                    }
                }
                picked
            };
            match next {
                Some(task) => {
                    let book_id = task.book.id.clone();
                    if let Err(e) = self.run_background_job(task).await {
                        tracing::error!(book_id = %book_id, error = %e, "background translation job failed");
                    }
                }
                None => self.job_notify.notified().await,
            }
        }
    }

    fn update_job(&self, book_id: &str, job_id: u64, f: impl FnOnce(&mut LiveJob)) {
        let mut rt = self.rt.lock().unwrap();
        if let Some(j) = rt.jobs.get_mut(book_id).filter(|j| j.job_id == job_id) {
            f(j);
        }
    }

    async fn run_background_job(&self, task: QueuedTask) -> AppResult<()> {
        let QueuedTask { job_id, book, cfg, target_chapters, cancel } = task;
        let mut chapters = Vec::with_capacity(target_chapters.len());
        for (href, title) in target_chapters {
            if let Ok(blocks) = self.storage.read_chapter_blocks(book.as_ref(), &href).await
                && !blocks.is_empty()
            {
                chapters.push((href, title, blocks));
            }
        }

        let init_doc = match self.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await {
            Ok(d) => d,
            Err(e) => {
                self.update_job(&book.id, job_id, |j| { j.status = "paused"; j.pause_reason = Some(format!("读取译文文件失败: {e}")); });
                return Ok(());
            }
        };
        let (mut init_total_blocks, mut init_done_blocks) = (0i32, 0i32);
        for (href, _, blocks) in &chapters {
            init_total_blocks += blocks.len() as i32;
            let cm = chapter_block_map(&init_doc, href);
            init_done_blocks += blocks
                .iter()
                .filter(|b| cm.get(&b.block_index).is_some_and(|c| c.h == b.source_hash))
                .count() as i32;
        }
        drop(init_doc);
        self.update_job(&book.id, job_id, |j| {
            j.total_chapters = chapters.len() as i32;
            j.total_blocks = init_total_blocks;
            j.completed_blocks = init_done_blocks;
        });

        let mut consecutive_batch_errors = 0usize;
        let mut pause_error: Option<String> = None;

        for (spine_href, ch_title, blocks) in chapters {
            if cancel.load(Ordering::SeqCst) { break; }

            let cur_doc = self.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await?;
            let cached = chapter_block_map(&cur_doc, &spine_href);
            let (mut valid_cached, mut missing) = (HashMap::new(), Vec::new());
            for b in &blocks {
                match cached.get(&b.block_index).filter(|c| c.h == b.source_hash) {
                    Some(c) => { valid_cached.insert(b.block_index, c.t.clone()); }
                    None => missing.push(b.clone()),
                }
            }

            if missing.is_empty() {
                self.update_job(&book.id, job_id, |j| j.completed_chapters += 1);
                continue;
            }

            self.update_job(&book.id, job_id, |j| {
                j.current_chapter_href = Some(spine_href.clone());
                j.current_chapter_title = Some(ch_title.clone());
            });

            if let Err(llm_err) = self
                .translate_chapter_batches(
                    job_id, &book, &spine_href, &ch_title, &cfg, &blocks, valid_cached,
                    missing, &cur_doc.glossary, &cancel, &mut consecutive_batch_errors,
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

            if cancel.load(Ordering::SeqCst) { break; }
            self.update_job(&book.id, job_id, |j| j.completed_chapters += 1);
        }

        // Archive locally staged batches to `books/<Author>/<Title>/translations/<lang>.json` ONCE per job run.
        if let Err(e) = self.storage.flush_translation_doc(book.as_ref(), &cfg.target_lang).await {
            self.update_job(&book.id, job_id, |j| {
                j.status = "paused";
                j.pause_reason = Some(format!("归档译文文件失败（可直接继续）：{e}"));
            });
            return Ok(());
        }
        if let Some(msg) = pause_error {
            self.update_job(&book.id, job_id, |j| { j.status = "paused"; j.pause_reason = Some(msg); });
        } else if !cancel.load(Ordering::SeqCst) {
            self.update_job(&book.id, job_id, |j| {
                j.status = if j.failed_blocks_count > 0 { "completed_with_errors" } else { "completed" };
            });
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn translate_chapter_batches(
        &self,
        job_id: u64,
        book: &BookRow,
        spine_href: &str,
        chapter_title: &str,
        cfg: &ResolvedAiConfig,
        all_blocks: &[TranslatableBlock],
        mut translated_by_idx: HashMap<i32, String>,
        missing: Vec<TranslatableBlock>,
        glossary: &[GlossaryEntry],
        cancel_flag: &Arc<AtomicBool>,
        consecutive_batch_errors: &mut usize,
    ) -> Result<(), LlmError> {
        let key = (book.id.clone(), spine_href.to_string());

        for batch in split_into_batches(missing) {
            if cancel_flag.load(Ordering::SeqCst) { break; }
            let start_idx = batch.first().map_or(0, |b| b.block_index);
            let end_idx = batch.last().map_or(start_idx, |b| b.block_index);
            let ctx = build_batch_context(all_blocks, &translated_by_idx, start_idx, end_idx, &book.title, &book.description, chapter_title);
            self.rt.lock().unwrap().active_batch_blocks.insert(key.clone(), batch.iter().map(|b| b.block_index).collect());

            let outcome = match translate_batch(&self.llm, cfg, &batch, glossary, &ctx).await {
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
                && let Err(e) = self.storage.upsert_chapter_blocks(book.as_ref(), spine_href, &cfg.target_lang, &persisted, false).await
            {
                self.rt.lock().unwrap().active_batch_blocks.remove(&key);
                return Err(LlmError(format!("本地暂存译文写入失败: {e}")));
            }

            let mut rt = self.rt.lock().unwrap();
            rt.active_batch_blocks.remove(&key);
            if let Some(fm) = rt.failed_block_reasons.get_mut(&key) {
                for b in &persisted { fm.remove(&b.i); }
            }
            if !outcome.failed.is_empty() {
                let fm = rt.failed_block_reasons.entry(key.clone()).or_default();
                for f in &outcome.failed { fm.insert(f.block_index, f.reason.clone()); }
            }
            if let Some(j) = rt.jobs.get_mut(&book.id).filter(|j| j.job_id == job_id) {
                j.failed_blocks_count += outcome.failed.len() as i32;
                j.actual_input_tokens = j.actual_input_tokens.saturating_add(outcome.input_tokens as i32);
                j.actual_output_tokens = j.actual_output_tokens.saturating_add(outcome.output_tokens as i32);
                j.completed_blocks = (j.completed_blocks + persisted.len() as i32).min(j.total_blocks);
            }
            drop(rt);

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
}

// ============================================================================
// Context Builder, Batch Splitter & Storage Helpers
// ============================================================================

fn build_batch_context(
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

fn chapter_block_map<'a>(doc: &'a BookTranslationDoc, href: &str) -> HashMap<i32, &'a StoredBlock> {
    doc.chapters
        .get(&normalize_rel_href(href))
        .map(|list| list.iter().map(|b| (b.i, b)).collect())
        .unwrap_or_default()
}

// ============================================================================
// HTTP & SSE Handlers
// ============================================================================

async fn require_global_ai(state: &AppState) -> AppResult<ResolvedAiConfig> {
    resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| AppError::BadRequest("AI_NOT_CONFIGURED: 尚未配置全局 AI 接口，请先在管理后台配置".into()))
}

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

fn sse_error_event(e: &LlmError) -> Option<Event> {
    Event::default().event("error").json_data(serde_json::json!({ "code": "LLM_ERROR", "message": e.to_string() })).ok()
}

pub async fn lookup_selection_sse(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<LookupRequest>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let book = load_book(&state.db, &book_id).await?;
    let selected = req.selected_text.trim();
    if selected.is_empty() { return Err(AppError::BadRequest("选中文本不能为空".into())); }
    let cfg = require_global_ai(&state).await?;

    let is_sentence = selected.split_whitespace().count() > 4 || selected.chars().count() > 60;
    let llm_req = LookupLlmRequest {
        selected_text: selected.into(),
        sentence_context: req.sentence_context.trim().into(),
        book_title: book.title,
        chapter_title: req.chapter_title.unwrap_or_default(),
        target_lang: cfg.target_lang.clone(),
        is_sentence,
    };

    let svc = Arc::clone(&state.translation);
    let stream = async_stream::stream! {
        match svc.llm.stream_lookup(&cfg, llm_req).await {
            Ok(mut deltas) => {
                let mut full_text = String::new();
                while let Some(item) = deltas.next().await {
                    match item {
                        Ok(chunk) if !chunk.is_empty() => {
                            full_text.push_str(&chunk);
                            if let Ok(ev) = Event::default().event("delta").json_data(serde_json::json!({ "text": chunk })) { yield Ok(ev); }
                        }
                        Ok(_) => {}
                        Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } return; }
                    }
                }
                if let Ok(ev) = Event::default().event("done").json_data(serde_json::json!({ "full_text": full_text })) { yield Ok(ev); }
            }
            Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

// ============================================================================
// Book Glossary CRUD & Direct Excerpt Extraction
// ============================================================================

pub async fn list_glossary(State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>) -> AppResult<Json<Vec<GlossaryEntry>>> {
    let book = load_book(&state.db, &book_id).await?;
    let lang = resolve_target_lang(&state.db).await?;
    let mut out = state.storage.load_translation_doc(book.as_ref(), &lang).await?.glossary.clone();
    out.sort_by(|a, b| a.source_term.cmp(&b.source_term));
    Ok(Json(out))
}

pub async fn create_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntry>> {
    let book = load_book(&state.db, &book_id).await?;
    let (src, tgt) = (req.source_term.trim().to_string(), req.target_term.trim().to_string());
    if src.is_empty() || tgt.is_empty() { return Err(AppError::BadRequest("原词和译名均不能为空".into())); }
    let (id, note) = (Uuid::now_v7().to_string(), req.note.unwrap_or_default().trim().to_string());
    let lang = resolve_target_lang(&state.db).await?;

    let entry = state
        .storage
        .mutate_translation_doc(book.as_ref(), &lang, true, |doc| {
            if doc.glossary.iter().any(|g| g.source_term == src) {
                return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
            }
            let entry = GlossaryEntry { id, source_term: src, target_term: tgt, note };
            doc.glossary.push(entry.clone());
            doc.glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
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
    let book = load_book(&state.db, &book_id).await?;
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
    let lang = resolve_target_lang(&state.db).await?;

    let updated = state
        .storage
        .mutate_translation_doc(book.as_ref(), &lang, true, |doc| {
            let pos = doc.glossary.iter().position(|g| g.id == entry_id).ok_or_else(|| AppError::NotFound("术语条目不存在".into()))?;
            if let Some(ref s) = new_src && doc.glossary.iter().enumerate().any(|(i, g)| i != pos && g.source_term == *s) {
                return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
            }
            let item = &mut doc.glossary[pos];
            if let Some(s) = new_src { item.source_term = s; }
            if let Some(t) = new_tgt { item.target_term = t; }
            if let Some(n) = new_note { item.note = n; }
            let cloned = item.clone();
            doc.glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
            Ok(cloned)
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
    state
        .storage
        .mutate_translation_doc(book.as_ref(), &lang, true, |doc| {
            let before = doc.glossary.len();
            doc.glossary.retain(|g| g.id != entry_id);
            if doc.glossary.len() == before {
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
    let cfg = require_global_ai(&state).await?;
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
            .translation
            .llm
            .extract_glossary(&cfg, &book.title, &book.description, &excerpt)
            .await
            .map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;

        let parsed_terms = parse_glossary_extraction_output(&raw);
        if !parsed_terms.is_empty() {
            let terms = state
                .storage
                .mutate_translation_doc(book.as_ref(), &cfg.target_lang, true, move |doc| {
                    let mut seen: HashSet<String> = doc.glossary.iter().map(|g| g.source_term.to_lowercase()).collect();
                    for mut term in parsed_terms {
                        if seen.insert(term.source_term.to_lowercase()) {
                            term.id = Uuid::now_v7().to_string();
                            doc.glossary.push(term);
                        }
                    }
                    doc.glossary.sort_by(|a, b| a.source_term.cmp(&b.source_term));
                    Ok::<_, StorageError>(doc.glossary.clone())
                })
                .await?;
            return Ok(Json(terms));
        }
    }
    let mut out = state.storage.load_translation_doc(book.as_ref(), &cfg.target_lang).await?.glossary.clone();
    out.sort_by(|a, b| a.source_term.cmp(&b.source_term));
    Ok(Json(out))
}

// ============================================================================
// Admin Background Translation Job Creation & Lifecycle Controls
// ============================================================================

pub async fn create_translation_job(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Json(req): Json<CreateTranslationJobRequest>,
) -> AppResult<Json<TranslationJobDto>> {
    let book = load_book(&state.db, &req.book_id).await?;
    let cfg = require_global_ai(&state).await?;

    if state.translation.rt.lock().unwrap().jobs.get(&book.id).is_some_and(LiveJob::is_active) {
        return Err(AppError::Conflict("该书籍已有正在进行的后台翻译任务，请先停止原任务".into()));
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
    let target_chapters: Vec<(String, String)> = preflight
        .chapters
        .iter()
        .filter(|c| !c.block_hashes.is_empty())
        .filter(|c| match &explicit_set {
            Some(set) => set.contains(&normalize_rel_href(&c.spine_href)),
            None => !c.auto_skip,
        })
        .map(|c| (c.spine_href.clone(), if c.title.trim().is_empty() { c.spine_href.clone() } else { c.title.clone() }))
        .collect();
    if target_chapters.is_empty() { return Err(AppError::BadRequest("没有需要翻译的正文章节".into())); }

    let target_hrefs: Vec<String> = target_chapters.iter().map(|(h, _)| h.clone()).collect();
    if req.force_retranslate {
        state
            .storage
            .mutate_translation_doc(book.as_ref(), &cfg.target_lang, false, |doc| {
                for h in &target_hrefs {
                    doc.chapters.remove(&normalize_rel_href(h));
                }
                Ok::<_, StorageError>(())
            })
            .await?;
    }

    let dto = {
        let mut rt = state.translation.rt.lock().unwrap();
        if rt.jobs.get(&book.id).is_some_and(LiveJob::is_active) {
            return Err(AppError::Conflict("该书籍已有正在进行的后台翻译任务，请先停止原任务".into()));
        }
        for href in &target_hrefs { rt.failed_block_reasons.remove(&(book.id.clone(), href.clone())); }
        rt.next_job_id += 1;
        let job_id = rt.next_job_id;
        let cancel = Arc::new(AtomicBool::new(false));
        let total_chapters = target_chapters.len() as i32;
        let live = LiveJob {
            job_id, target_lang: cfg.target_lang.clone(), status: "queued",
            total_chapters, completed_chapters: 0, failed_blocks_count: 0,
            actual_input_tokens: 0, actual_output_tokens: 0, pause_reason: None,
            total_blocks: 0, completed_blocks: 0, current_chapter_href: None, current_chapter_title: None,
            cancel: Arc::clone(&cancel),
        };
        let dto = live.to_dto(&book.id);
        rt.jobs.insert(book.id.clone(), live);
        rt.queue.push_back(QueuedTask { job_id, book, cfg, target_chapters, cancel });
        dto
    };

    state.translation.job_notify.notify_one();
    Ok(Json(dto))
}

pub async fn stop_translation_job(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let (was_queued, target_lang, dto) = {
        let mut rt = state.translation.rt.lock().unwrap();
        let job = rt.jobs.get_mut(&book_id).ok_or_else(|| AppError::NotFound("翻译任务不存在".into()))?;
        if !job.is_active() {
            return Err(AppError::BadRequest(format!("当前状态（{}）无需停止", job.status)));
        }
        let was_queued = job.status == "queued";
        job.cancel.store(true, Ordering::SeqCst);
        job.status = "paused";
        job.pause_reason = Some("管理员手动停止".into());
        (was_queued, job.target_lang.clone(), job.to_dto(&book_id))
    };
    if was_queued && let Ok(book) = load_book(&state.db, &book_id).await {
        let _ = state.storage.flush_translation_doc(book.as_ref(), &target_lang).await;
    }
    Ok(Json(dto))
}

// ============================================================================
// Unified Book-Centric Admin Translation Workbench & Contextual Block Retry
// ============================================================================

fn classify_block<'a>(
    idx: i32,
    hash: &str,
    cached_hash: Option<&str>,
    batching: Option<&HashSet<i32>>,
    failed: Option<&'a HashMap<i32, String>>,
) -> (&'static str, Option<&'a str>) {
    if cached_hash == Some(hash) {
        ("translated", None)
    } else if batching.is_some_and(|s| s.contains(&idx)) {
        ("batching", None)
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
    Query(query): Query<WorkbenchQuery>,
) -> AppResult<Json<AdminBookWorkbenchDto>> {
    let book = load_book(&state.db, &book_id).await?;
    let (target_lang, translate_model, system_prompt) = load_ai_workbench_meta(&state.db).await?;
    let preflight = state.storage.get_preflight(book.as_ref()).await?;
    let (same_language, estimated_tokens) = preflight.eval_target(&target_lang);

    // Snapshot this book's runtime flags BEFORE reading storage so persisted blocks never flicker as pending
    let (active_batches, failed_reasons, job_running_href, active_job) = {
        let rt = state.translation.rt.lock().unwrap();
        let live = rt.jobs.get(&book.id);
        let running_href = live.filter(|j| j.status == "running").and_then(|j| j.current_chapter_href.clone());
        let dto = live.map(|j| j.to_dto(&book.id));
        let batches: HashMap<String, HashSet<i32>> = rt
            .active_batch_blocks
            .iter()
            .filter(|((bid, _), _)| bid == &book.id)
            .map(|((_, h), v)| (h.clone(), v.clone()))
            .collect();
        let failed: HashMap<String, HashMap<i32, String>> = rt
            .failed_block_reasons
            .iter()
            .filter(|((bid, _), _)| bid == &book.id)
            .map(|((_, h), v)| (h.clone(), v.clone()))
            .collect();
        (batches, failed, running_href, dto)
    };

    let doc = state.storage.load_translation_doc(book.as_ref(), &target_lang).await?;
    let glossary_count = doc.glossary.len() as i32;

    let (mut chapters, mut total_body_chapters, mut completed_chapters, mut total_blocks, mut completed_blocks, mut failed_blocks_count) =
        (Vec::with_capacity(preflight.chapters.len()), 0, 0, 0, 0, 0);

    for ch in &preflight.chapters {
        if ch.auto_skip || ch.block_hashes.is_empty() {
            chapters.push(AdminWorkbenchChapterDto {
                spine_href: ch.spine_href.clone(), title: ch.title.clone(), auto_skip: true, skip_reason: ch.skip_reason.clone(),
                status: "skip".into(), total_blocks: 0, completed_blocks: 0, batching_blocks: 0, failed_blocks: 0,
            });
            continue;
        }
        let cached = chapter_block_map(&doc, &ch.spine_href);
        let (batching, failed) = (active_batches.get(&ch.spine_href), failed_reasons.get(&ch.spine_href));
        let (mut done, mut bat, mut fail) = (0, 0, 0);
        for (i, hash) in ch.block_hashes.iter().enumerate() {
            let idx = i as i32;
            match classify_block(idx, hash, cached.get(&idx).map(|c| c.h.as_str()), batching, failed).0 {
                "translated" => done += 1,
                "batching" => bat += 1,
                "failed" => fail += 1,
                _ => {}
            }
        }
        let ch_total = ch.block_hashes.len() as i32;
        let ch_status = if bat > 0 || job_running_href.as_deref() == Some(ch.spine_href.as_str()) {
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
            status: ch_status.into(), total_blocks: ch_total, completed_blocks: done, batching_blocks: bat, failed_blocks: fail,
        });
    }

    let proof = if query.proof.unwrap_or(true) {
        let req_href = query.href.as_deref().map(normalize_rel_href).filter(|s| !s.is_empty());
        let target_idx = match req_href.as_deref() {
            Some(h) => chapters.iter().position(|c| !c.auto_skip && normalize_rel_href(&c.spine_href) == h),
            None => chapters
                .iter()
                .position(|c| !c.auto_skip && c.status == "running")
                .or_else(|| chapters.iter().position(|c| !c.auto_skip && matches!(c.status.as_str(), "partial" | "completed")))
                .or_else(|| chapters.iter().position(|c| !c.auto_skip)),
        };

        if let Some(ci) = target_idx {
            let spine_href = chapters[ci].spine_href.clone();
            let source_blocks = state.storage.read_chapter_blocks(book.as_ref(), &spine_href).await?;
            let cached_map = chapter_block_map(&doc, &spine_href);
            let (batching, failed) = (active_batches.get(&spine_href), failed_reasons.get(&spine_href));

            let (mut paragraphs, mut done, mut bat, mut fail) = (Vec::with_capacity(source_blocks.len()), 0, 0, 0);
            for sb in source_blocks {
                let cached_entry = cached_map.get(&sb.block_index);
                let (st, err) = classify_block(sb.block_index, &sb.source_hash, cached_entry.map(|c| c.h.as_str()), batching, failed);
                let translated = (st == "translated").then(|| cached_entry.unwrap().t.clone());
                match st { "translated" => done += 1, "batching" => bat += 1, "failed" => fail += 1, _ => {} }
                paragraphs.push(AdminProofParagraphDto {
                    block_index: sb.block_index, source: sb.text, translated, status: st.into(), error_reason: err.map(str::to_string),
                });
            }
            Some(AdminChapterProofDto {
                spine_href, total_blocks: paragraphs.len() as i32, completed_blocks: done, batching_blocks: bat, failed_blocks: fail, paragraphs,
            })
        } else {
            None
        }
    } else {
        None
    };

    let book_status = match active_job.as_ref().map(|j| j.status.as_str()) {
        Some("running" | "queued") => "running",
        Some("paused") => "paused",
        _ if total_body_chapters > 0 && completed_chapters >= total_body_chapters && failed_blocks_count == 0 => "ready",
        _ if completed_blocks > 0 || failed_blocks_count > 0 => "partial",
        _ => "untranslated",
    };
    let (in_tok, out_tok) = active_job.as_ref().map_or((0, 0), |j| (j.actual_input_tokens, j.actual_output_tokens));

    Ok(Json(AdminBookWorkbenchDto {
        book_id: book.id, description: book.description, detected_language_label: preflight.detected_language_label.clone(),
        same_language, target_lang, translate_model, system_prompt,
        batch_size: MAX_BLOCKS_PER_BATCH as i32, estimated_tokens: estimated_tokens as i32,
        status: book_status.into(), active_job, glossary_count, total_body_chapters, completed_chapters,
        total_blocks, completed_blocks, failed_blocks_count, actual_input_tokens: in_tok, actual_output_tokens: out_tok,
        chapters, proof,
    }))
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
    let cfg = require_global_ai(&state).await?;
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

    let outcome = translate_batch(&state.translation.llm, &cfg, std::slice::from_ref(target), &doc.glossary, &ctx)
        .await
        .map_err(|e| AppError::BadRequest(format!("重试翻译失败: {e}")))?;

    let key = (book.id.clone(), spine_href.clone());
    if let Some(text) = outcome.translated.get(&target.block_index) {
        let block = StoredBlock { i: target.block_index, h: target.source_hash.clone(), t: text.clone() };
        state.storage.upsert_chapter_blocks(book.as_ref(), &spine_href, &cfg.target_lang, &[block], true).await?;
        if let Some(fm) = state.translation.rt.lock().unwrap().failed_block_reasons.get_mut(&key) {
            fm.remove(&target.block_index);
        }
        return Ok(Json(AdminProofParagraphDto {
            block_index: target.block_index, source: target.text.clone(), translated: Some(text.clone()),
            status: "translated".into(), error_reason: None,
        }));
    }

    let reason = outcome.failed.first().map_or_else(|| "模型未返回有效译文".into(), |f| f.reason.clone());
    state.translation.rt.lock().unwrap().failed_block_reasons.entry(key).or_default().insert(target.block_index, reason.clone());
    Ok(Json(AdminProofParagraphDto {
        block_index: target.block_index, source: target.text.clone(), translated: None,
        status: "failed".into(), error_reason: Some(reason),
    }))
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
