//! Bilingual translation engine:
//! - Strict 2-priority scheduler (Interactive lookup/glossary/retry preempts Background book jobs)
//! - Shared read-only chapter cache (`GET /api/v1/books/{id}/chapters/translations?href=...`)
//! - Contextual word/sentence AI lookup SSE (`POST /api/v1/books/{id}/lookup`)
//! - Book glossary CRUD & extraction
//! - Admin background whole-book/chapter translation worker, unified workbench & block retry

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use chrono::Utc;
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::{oneshot, Notify};
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::db::{ensure_book_exists, DbPool};
use crate::epub::{is_cjk, normalize_rel_href, EpubArchive, EpubError, TranslatableBlock, TranslationPreflight};
use crate::error::{AppError, AppResult};
use crate::library::{epub_blob_key, load_book, BookRow};
use crate::llm::{
    parse_glossary_extraction_output, resolve_global_ai_config, translate_batch,
    BatchContext, BatchOutcome, FailedBlock, GlossaryCandidate, GlossaryPromptEntry, LlmClient,
    LlmError, LookupLlmRequest, ReadonlyContextPair, ResolvedAiConfig,
};
use crate::state::AppState;
use crate::storage::{BlobKind, LocalFsStore};

const MAX_BLOCKS_PER_BATCH: usize = 24;
const MAX_TOKENS_PER_BATCH: usize = 1600;
const BLOCK_MARKUP_OVERHEAD_TOKENS: usize = 8;
const SLIDING_WINDOW_BLOCKS: usize = 5;
const MAX_CACHED_PREFLIGHTS: usize = 32;
const MAX_CONSECUTIVE_BATCH_ERRORS: usize = 3;
const DEFAULT_TARGET_LANG: &str = "zh-CN";

// ============================================================================
// HTTP DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TranslatedBlockDto {
    pub block_index: i32,
    pub source_hash: String,
    pub translated_text: String,
}

#[derive(Debug, Deserialize)]
pub struct ChapterHrefQuery {
    pub href: String,
}

#[derive(Debug, Serialize)]
pub struct ChapterTranslationsResponse {
    pub blocks: Vec<TranslatedBlockDto>,
}

#[derive(Debug, Deserialize)]
pub struct LookupRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub chapter_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct GlossaryEntryDto {
    pub id: String,
    pub source_term: String,
    pub target_term: String,
    pub note: String,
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

#[derive(Debug, Clone, FromRow)]
struct JobRow {
    book_id: String,
    target_lang: String,
    status: String,
    total_chapters: i32,
    completed_chapters: i32,
    skipped_chapters_json: String,
    failed_blocks_count: i32,
    actual_input_tokens: i32,
    actual_output_tokens: i32,
    pause_reason: Option<String>,
}

impl From<JobRow> for TranslationJobDto {
    fn from(j: JobRow) -> Self {
        Self {
            book_id: j.book_id,
            status: j.status,
            total_chapters: j.total_chapters,
            completed_chapters: j.completed_chapters,
            failed_blocks_count: j.failed_blocks_count,
            actual_input_tokens: j.actual_input_tokens,
            actual_output_tokens: j.actual_output_tokens,
            pause_reason: j.pause_reason,
        }
    }
}

// ============================================================================
// Strict 2-Priority Concurrency Scheduler (Interactive preempts Background)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Background,
    Interactive,
}

struct SchedInner {
    limit: usize,
    in_use: usize,
    interactive: VecDeque<oneshot::Sender<()>>,
    background: VecDeque<oneshot::Sender<()>>,
}

pub struct PriorityScheduler {
    inner: Mutex<SchedInner>,
}

pub struct SchedulerPermit {
    sched: Arc<PriorityScheduler>,
}

impl Drop for SchedulerPermit {
    fn drop(&mut self) {
        let mut g = self.sched.inner.lock().unwrap();
        g.in_use = g.in_use.saturating_sub(1);
        while g.in_use < g.limit {
            let Some(tx) = g.interactive.pop_front().or_else(|| g.background.pop_front()) else { break };
            if tx.send(()).is_ok() { g.in_use += 1; }
        }
    }
}

impl PriorityScheduler {
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(SchedInner {
                limit: limit.max(1),
                in_use: 0,
                interactive: VecDeque::new(),
                background: VecDeque::new(),
            }),
        })
    }

    pub async fn acquire(self: &Arc<Self>, priority: Priority) -> SchedulerPermit {
        let rx = {
            let mut g = self.inner.lock().unwrap();
            if g.in_use < g.limit && (priority == Priority::Interactive || g.interactive.is_empty()) {
                g.in_use += 1;
                return SchedulerPermit { sched: Arc::clone(self) };
            }
            let (tx, rx) = oneshot::channel();
            match priority {
                Priority::Interactive => g.interactive.push_back(tx),
                Priority::Background => g.background.push_back(tx),
            }
            rx
        };
        let _ = rx.await;
        SchedulerPermit { sched: Arc::clone(self) }
    }
}

// ============================================================================
// Unified In-Memory Runtime State & TranslationService
// ============================================================================

#[derive(Clone)]
struct RunningJobProgress {
    cancel: Arc<AtomicBool>,
    total_blocks: i32,
    completed_blocks: i32,
    current_chapter_href: Option<String>,
    current_chapter_title: Option<String>,
}

#[derive(Default)]
struct RuntimeState {
    running_jobs: HashMap<String, RunningJobProgress>,
    active_batch_blocks: HashMap<(String, String), HashSet<i32>>,
    failed_block_reasons: HashMap<(String, String), HashMap<i32, String>>,
    preflight_cache: HashMap<(String, String), TranslationPreflight>,
}

pub struct TranslationService {
    db: DbPool,
    storage: Arc<LocalFsStore>,
    pub llm: LlmClient,
    secret_key: [u8; 32],
    pub scheduler: Arc<PriorityScheduler>,
    rt: Mutex<RuntimeState>,
    job_notify: Notify,
}

impl TranslationService {
    pub fn start(
        db: DbPool,
        storage: Arc<LocalFsStore>,
        llm: LlmClient,
        secret_key: [u8; 32],
        max_concurrency: usize,
    ) -> Arc<Self> {
        let svc = Arc::new(Self {
            db,
            storage,
            llm,
            secret_key,
            scheduler: PriorityScheduler::new(max_concurrency),
            rt: Mutex::new(RuntimeState::default()),
            job_notify: Notify::new(),
        });
        let worker = Arc::clone(&svc);
        tokio::spawn(async move {
            let _ = sqlx::query(
                "UPDATE translation_jobs SET status = 'paused', pause_reason = '服务重启中断，可直接继续翻译' WHERE status = 'running'",
            )
            .execute(&worker.db)
            .await;
            worker.background_worker_loop().await;
        });
        svc
    }

    pub fn evict_book_caches(&self, book_id: &str, sha256: &str) {
        let mut rt = self.rt.lock().unwrap();
        rt.active_batch_blocks.retain(|(bid, _), _| bid != book_id);
        rt.failed_block_reasons.retain(|(bid, _), _| bid != book_id);
        rt.preflight_cache.retain(|(s, _), _| s != sha256);
    }

    fn open_archive(&self, sha256: &str) -> Result<EpubArchive<File>, EpubError> {
        EpubArchive::open_file(&self.storage.path(BlobKind::Book, &epub_blob_key(sha256)))
    }

    fn load_chapter_blocks(&self, sha256: &str, spine_href: &str) -> AppResult<Vec<TranslatableBlock>> {
        self.open_archive(sha256)
            .and_then(|mut ar| ar.read_chapter_blocks(spine_href))
            .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))
    }

    async fn get_or_compute_preflight(&self, book: &BookRow, target_lang: &str) -> AppResult<TranslationPreflight> {
        let key = (book.sha256.clone(), target_lang.to_string());
        if let Some(hit) = self.rt.lock().unwrap().preflight_cache.get(&key).cloned() {
            return Ok(hit);
        }
        let path = self.storage.path(BlobKind::Book, &epub_blob_key(&book.sha256));
        let (filename, lang) = (book.original_filename.clone(), target_lang.to_string());
        let report = tokio::task::spawn_blocking(move || -> Result<TranslationPreflight, EpubError> {
            let mut ar = EpubArchive::open_file(&path)?;
            let inspected = ar.inspect(&filename, false)?;
            Ok(ar.preflight(&inspected, &lang))
        })
        .await
        .map_err(|e| AppError::internal(format!("解析书籍目录失败: {e}")))?
        .map_err(|e| AppError::internal(format!("解析书籍目录失败: {e}")))?;

        let mut rt = self.rt.lock().unwrap();
        if rt.preflight_cache.len() >= MAX_CACHED_PREFLIGHTS {
            rt.preflight_cache.clear();
        }
        rt.preflight_cache.insert(key, report.clone());
        Ok(report)
    }

    async fn background_worker_loop(self: Arc<Self>) {
        loop {
            let next: Result<Option<JobRow>, _> = sqlx::query_as(
                "SELECT * FROM translation_jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 1",
            )
            .fetch_optional(&self.db)
            .await;

            match next {
                Ok(Some(job)) => {
                    let book_id = job.book_id.clone();
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.rt.lock().unwrap().running_jobs.insert(
                        book_id.clone(),
                        RunningJobProgress {
                            cancel: Arc::clone(&cancel),
                            total_blocks: 0,
                            completed_blocks: 0,
                            current_chapter_href: None,
                            current_chapter_title: None,
                        },
                    );
                    if let Err(e) = self.run_background_job(job, &cancel).await {
                        tracing::error!(book_id = %book_id, error = %e, "background translation job failed");
                    }
                    self.rt.lock().unwrap().running_jobs.remove(&book_id);
                }
                Ok(None) => self.job_notify.notified().await,
                Err(e) => {
                    tracing::error!(error = %e, "failed to poll translation_jobs");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }

    async fn save_running_progress(&self, job: &JobRow) -> AppResult<()> {
        sqlx::query(
            "UPDATE translation_jobs
             SET total_chapters = ?, completed_chapters = ?, failed_blocks_count = ?,
                 actual_input_tokens = ?, actual_output_tokens = ?
             WHERE book_id = ? AND status = 'running'",
        )
        .bind(job.total_chapters).bind(job.completed_chapters).bind(job.failed_blocks_count)
        .bind(job.actual_input_tokens).bind(job.actual_output_tokens).bind(&job.book_id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn finish_job(&self, book_id: &str, status: &str, pause_reason: Option<String>) -> AppResult<()> {
        sqlx::query("UPDATE translation_jobs SET status = ?, pause_reason = ? WHERE book_id = ? AND status = 'running'")
            .bind(status).bind(pause_reason).bind(book_id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn run_background_job(&self, mut job: JobRow, cancel_flag: &Arc<AtomicBool>) -> AppResult<()> {
        let res = sqlx::query(
            "UPDATE translation_jobs SET status = 'running', pause_reason = NULL WHERE book_id = ? AND status = 'queued'",
        )
        .bind(&job.book_id)
        .execute(&self.db)
        .await?;
        if res.rows_affected() == 0 { return Ok(()); }

        let Some(mut cfg) = resolve_global_ai_config(&self.db, &self.secret_key).await? else {
            return self.finish_job(&job.book_id, "paused", Some("未配置全局 AI 接口，请配置后继续".into())).await;
        };
        if !job.target_lang.trim().is_empty() { cfg.target_lang = job.target_lang.clone(); }

        let Ok(book) = load_book(&self.db, &job.book_id).await else {
            return self.finish_job(&job.book_id, "cancelled", Some("关联书籍已被删除".into())).await;
        };

        let mut archive = match self.open_archive(&book.sha256) {
            Ok(a) => a,
            Err(e) => return self.finish_job(&job.book_id, "paused", Some(format!("读取 EPUB 原文件失败: {e}"))).await,
        };
        let inspected = match archive.inspect(&book.original_filename, false) {
            Ok(i) => i,
            Err(e) => return self.finish_job(&job.book_id, "paused", Some(format!("解析 EPUB 目录失败: {e}"))).await,
        };
        let skipped: HashSet<String> = serde_json::from_str::<Vec<String>>(&job.skipped_chapters_json).unwrap_or_default().into_iter().collect();

        let mut target_chapters = Vec::new();
        for sp in &inspected.spine {
            if skipped.contains(&sp.href) { continue; }
            if let Ok(blocks) = archive.read_chapter_blocks(&sp.href)
                && !blocks.is_empty()
            {
                let title = if sp.title.trim().is_empty() { sp.href.clone() } else { sp.title.clone() };
                target_chapters.push((sp.href.clone(), title, blocks));
            }
        }
        drop(archive);

        let cached_by_href = load_cached_hashes_by_href(&self.db, &book.id, &cfg.target_lang).await?;
        let (mut init_total_blocks, mut init_done_blocks) = (0i32, 0i32);
        for (href, _, blocks) in &target_chapters {
            init_total_blocks += blocks.len() as i32;
            let cm = cached_by_href.get(href);
            init_done_blocks += blocks.iter().filter(|b| cm.and_then(|m| m.get(&b.block_index)).is_some_and(|h| h == &b.source_hash)).count() as i32;
        }
        if let Some(st) = self.rt.lock().unwrap().running_jobs.get_mut(&job.book_id) {
            st.total_blocks = init_total_blocks;
            st.completed_blocks = init_done_blocks;
        }

        job.total_chapters = target_chapters.len() as i32;
        job.completed_chapters = 0;
        job.failed_blocks_count = 0;
        let glossary = load_book_glossary_entries(&self.db, &book.id).await?;
        let mut consecutive_batch_errors = 0usize;

        for (spine_href, ch_title, blocks) in target_chapters {
            if cancel_flag.load(Ordering::SeqCst) { return Ok(()); }

            let cached = load_cached_blocks_map(&self.db, &book.id, &spine_href, &cfg.target_lang).await?;
            let missing: Vec<TranslatableBlock> = blocks
                .iter()
                .filter(|b| cached.get(&b.block_index).is_none_or(|c| c.source_hash != b.source_hash))
                .cloned()
                .collect();

            if missing.is_empty() {
                job.completed_chapters += 1;
                self.save_running_progress(&job).await?;
                continue;
            }

            if let Some(st) = self.rt.lock().unwrap().running_jobs.get_mut(&job.book_id) {
                st.current_chapter_href = Some(spine_href.clone());
                st.current_chapter_title = Some(ch_title.clone());
            }

            if let Err(llm_err) = self
                .translate_chapter_batches(&book, &spine_href, &ch_title, &cfg, &blocks, &cached, missing, &glossary, cancel_flag, &mut job, &mut consecutive_batch_errors)
                .await
            {
                let msg = if consecutive_batch_errors >= MAX_CONSECUTIVE_BATCH_ERRORS {
                    format!("连续 {MAX_CONSECUTIVE_BATCH_ERRORS} 批失败已自动暂停（可直接继续）：{llm_err}")
                } else {
                    format!("翻译任务已自动暂停（可直接继续）：{llm_err}")
                };
                return self.finish_job(&job.book_id, "paused", Some(msg)).await;
            }

            if cancel_flag.load(Ordering::SeqCst) { return Ok(()); }
            job.completed_chapters += 1;
            self.save_running_progress(&job).await?;
        }

        if cancel_flag.load(Ordering::SeqCst) { return Ok(()); }
        let final_status = if job.failed_blocks_count > 0 { "completed_with_errors" } else { "completed" };
        self.finish_job(&job.book_id, final_status, None).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn translate_chapter_batches(
        &self,
        book: &BookRow,
        spine_href: &str,
        chapter_title: &str,
        cfg: &ResolvedAiConfig,
        all_blocks: &[TranslatableBlock],
        cached: &HashMap<i32, TranslatedBlockDto>,
        missing: Vec<TranslatableBlock>,
        glossary: &[GlossaryPromptEntry],
        cancel_flag: &Arc<AtomicBool>,
        job: &mut JobRow,
        consecutive_batch_errors: &mut usize,
    ) -> Result<(), LlmError> {
        let mut translated_by_idx: HashMap<i32, String> = cached.iter().map(|(&i, c)| (i, c.translated_text.clone())).collect();
        let key = (book.id.clone(), spine_href.to_string());

        for batch in split_into_batches(missing) {
            if cancel_flag.load(Ordering::SeqCst) { break; }
            let start_idx = batch.first().map_or(0, |b| b.block_index);
            let end_idx = batch.last().map_or(start_idx, |b| b.block_index);
            let ctx = build_batch_context(all_blocks, &translated_by_idx, start_idx, end_idx, &book.title, &book.description, chapter_title);
            self.rt.lock().unwrap().active_batch_blocks.insert(key.clone(), batch.iter().map(|b| b.block_index).collect());

            let permit = self.scheduler.acquire(Priority::Background).await;
            let res = translate_batch(&self.llm, cfg, &batch, glossary, &ctx).await;
            drop(permit);

            let outcome = match res {
                Ok(o) => o,
                Err(e) => {
                    let reason = e.to_string();
                    BatchOutcome {
                        failed: batch.iter().map(|b| FailedBlock { block_index: b.block_index, reason: reason.clone() }).collect(),
                        ..Default::default()
                    }
                }
            };
            job.failed_blocks_count += outcome.failed.len() as i32;
            job.actual_input_tokens = job.actual_input_tokens.saturating_add(outcome.input_tokens as i32);
            job.actual_output_tokens = job.actual_output_tokens.saturating_add(outcome.output_tokens as i32);

            let mut persisted = Vec::new();
            for b in &batch {
                if let Some(tr) = outcome.translated.get(&b.block_index) {
                    translated_by_idx.insert(b.block_index, tr.clone());
                    persisted.push(TranslatedBlockDto { block_index: b.block_index, source_hash: b.source_hash.clone(), translated_text: tr.clone() });
                }
            }

            if !persisted.is_empty()
                && let Err(e) = persist_translated_blocks(&self.db, &book.id, spine_href, &cfg.target_lang, &persisted).await
            {
                self.rt.lock().unwrap().active_batch_blocks.remove(&key);
                return Err(LlmError(format!("数据库写入失败: {e}")));
            }
            let _ = self.save_running_progress(job).await;

            let mut rt = self.rt.lock().unwrap();
            rt.active_batch_blocks.remove(&key);
            if let Some(fm) = rt.failed_block_reasons.get_mut(&key) {
                for b in &persisted { fm.remove(&b.block_index); }
            }
            if !outcome.failed.is_empty() {
                let fm = rt.failed_block_reasons.entry(key.clone()).or_default();
                for f in &outcome.failed { fm.insert(f.block_index, f.reason.clone()); }
            }
            if let Some(st) = rt.running_jobs.get_mut(&job.book_id) {
                st.completed_blocks = (st.completed_blocks + persisted.len() as i32).min(st.total_blocks);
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
// Context Builder, Token Estimator, Batch Splitter & DB Helpers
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

fn estimate_tokens(text: &str) -> usize {
    let q: usize = text
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() { 1 } else if is_cjk(c) { 4 } else { 2 })
        .sum();
    q.div_ceil(4)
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

async fn persist_translated_blocks(
    db: &DbPool,
    book_id: &str,
    spine_href: &str,
    target_lang: &str,
    blocks: &[TranslatedBlockDto],
) -> Result<(), sqlx::Error> {
    if blocks.is_empty() { return Ok(()); }
    let mut tx = db.begin().await?;
    for b in blocks {
        sqlx::query(
            "INSERT INTO chapter_translations (book_id, spine_href, target_lang, block_index, source_hash, translated_text)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(book_id, spine_href, target_lang, block_index)
             DO UPDATE SET source_hash = excluded.source_hash, translated_text = excluded.translated_text",
        )
        .bind(book_id).bind(spine_href).bind(target_lang)
        .bind(b.block_index).bind(&b.source_hash).bind(&b.translated_text)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

async fn load_cached_blocks(db: &DbPool, book_id: &str, spine_href: &str, target_lang: &str) -> AppResult<Vec<TranslatedBlockDto>> {
    Ok(sqlx::query_as(
        "SELECT block_index, source_hash, translated_text FROM chapter_translations
         WHERE book_id = ? AND spine_href = ? AND target_lang = ?
         ORDER BY block_index ASC",
    )
    .bind(book_id).bind(spine_href).bind(target_lang)
    .fetch_all(db)
    .await?)
}

async fn load_cached_blocks_map(db: &DbPool, book_id: &str, spine_href: &str, target_lang: &str) -> AppResult<HashMap<i32, TranslatedBlockDto>> {
    Ok(load_cached_blocks(db, book_id, spine_href, target_lang).await?.into_iter().map(|r| (r.block_index, r)).collect())
}

async fn load_cached_hashes_by_href(db: &DbPool, book_id: &str, target_lang: &str) -> AppResult<HashMap<String, HashMap<i32, String>>> {
    let triples: Vec<(String, i32, String)> = sqlx::query_as(
        "SELECT spine_href, block_index, source_hash FROM chapter_translations WHERE book_id = ? AND target_lang = ?",
    )
    .bind(book_id).bind(target_lang)
    .fetch_all(db)
    .await?;
    let mut map: HashMap<String, HashMap<i32, String>> = HashMap::new();
    for (href, idx, hash) in triples {
        map.entry(href).or_default().insert(idx, hash);
    }
    Ok(map)
}

async fn load_glossary_dtos(db: &DbPool, book_id: &str) -> AppResult<Vec<GlossaryEntryDto>> {
    Ok(sqlx::query_as("SELECT * FROM book_glossaries WHERE book_id = ? ORDER BY source_term ASC")
        .bind(book_id)
        .fetch_all(db)
        .await?)
}

async fn load_book_glossary_entries(db: &DbPool, book_id: &str) -> AppResult<Vec<GlossaryPromptEntry>> {
    Ok(load_glossary_dtos(db, book_id)
        .await?
        .into_iter()
        .map(|g| GlossaryPromptEntry { source_term: g.source_term, target_term: g.target_term, note: g.note })
        .collect())
}

pub async fn load_active_translation_jobs_map(
    db: &DbPool,
    translation: &TranslationService,
    book_ids: &[String],
) -> AppResult<HashMap<String, BookTranslationProgressDto>> {
    if book_ids.is_empty() { return Ok(HashMap::new()); }
    let id_set: HashSet<&str> = book_ids.iter().map(String::as_str).collect();
    let rows: Vec<JobRow> = sqlx::query_as(
        "SELECT * FROM translation_jobs WHERE status IN ('queued', 'running', 'paused', 'completed_with_errors')",
    )
    .fetch_all(db)
    .await?;

    let running = translation.rt.lock().unwrap().running_jobs.clone();
    let mut map = HashMap::new();
    for r in rows {
        if !id_set.contains(r.book_id.as_str()) { continue; }
        let (total_blocks, completed_blocks, current_chapter_href, current_chapter_title) = match running.get(&r.book_id) {
            Some(p) => (Some(p.total_blocks), Some(p.completed_blocks), p.current_chapter_href.clone(), p.current_chapter_title.clone()),
            None => (None, None, None, None),
        };
        map.insert(
            r.book_id,
            BookTranslationProgressDto {
                status: r.status,
                total_chapters: r.total_chapters,
                completed_chapters: r.completed_chapters,
                failed_blocks_count: r.failed_blocks_count,
                pause_reason: r.pause_reason,
                total_blocks,
                completed_blocks,
                current_chapter_href,
                current_chapter_title,
            },
        );
    }
    Ok(map)
}

// ============================================================================
// Pure Rust Stage-1 Glossary Candidate Scanner (0 Token)
// ============================================================================

#[rustfmt::skip]
const STOPWORDS: &[&str] = &[
    "the", "and", "but", "for", "with", "from", "into", "over", "under", "after", "before",
    "when", "while", "where", "which", "that", "this", "these", "those", "there", "here",
    "then", "now", "once", "still", "even", "yet", "only", "just", "some", "many", "most",
    "all", "each", "every", "one", "two", "three", "four", "five", "chapter", "part",
    "section", "prologue", "epilogue", "book", "page", "figure", "table", "monday", "tuesday",
    "wednesday", "thursday", "friday", "saturday", "sunday", "january", "february", "march",
    "april", "may", "june", "july", "august", "september", "october", "november", "december",
    "she", "her", "hers", "he", "him", "his", "they", "them", "their", "you", "your", "we",
    "our", "it", "its", "what", "who", "whom", "whose", "why", "how", "yes", "no", "not",
    "however", "therefore", "meanwhile", "perhaps", "indeed", "suddenly", "although", "though",
    "because", "since", "until", "unless", "without", "within", "through", "between", "among",
    "during", "across", "toward", "towards", "about", "above", "below", "first", "second",
    "third", "last", "next", "new", "old", "great", "little", "long", "short", "good", "bad",
];

pub fn extract_proper_noun_candidates(chapter_blocks: &[Vec<TranslatableBlock>]) -> Vec<GlossaryCandidate> {
    let stopwords: HashSet<&str> = STOPWORDS.iter().copied().collect();
    let mut stats: HashMap<String, (String, usize, usize, String)> = HashMap::new();

    for blocks in chapter_blocks {
        for blk in blocks {
            let tokens: Vec<&str> = blk.text.split_whitespace().collect();
            let mut i = 0usize;
            while i < tokens.len() {
                let sent_start = i == 0 || tokens[i - 1].ends_with(['.', '!', '?', '—', ':', '"', '”', '“']);
                let first = trim_token_punct(tokens[i]);
                if is_capitalized_word(first) {
                    let mut phrase = vec![first];
                    let mut j = i + 1;
                    while j < tokens.len() && phrase.len() < 3 && !tokens[j - 1].ends_with([',', '.', ';', ':', '!', '?', ')']) {
                        let next = trim_token_punct(tokens[j]);
                        if is_capitalized_word(next) { phrase.push(next); j += 1; } else { break; }
                    }
                    let joined = phrase.join(" ");
                    let lower = joined.to_lowercase();
                    if !(phrase.len() == 1 && stopwords.contains(lower.as_str())) && joined.len() >= 3 {
                        let e = stats.entry(lower).or_insert_with(|| (joined, 0, 0, blk.text.chars().take(180).collect()));
                        e.1 += 1;
                        if !sent_start || phrase.len() >= 2 { e.2 += 1; }
                    }
                    i = j;
                } else {
                    i += 1;
                }
            }
        }
    }

    let mut ranked: Vec<GlossaryCandidate> = stats
        .into_values()
        .filter(|(_, c, mid, _)| *mid > 0 || *c >= 2)
        .map(|(term, count, _, sample_sentence)| GlossaryCandidate { term, count, sample_sentence })
        .collect();
    ranked.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| (b.term.contains(' ') as u8).cmp(&(a.term.contains(' ') as u8))).then_with(|| a.term.cmp(&b.term)));
    ranked.truncate(80);
    ranked
}

fn trim_token_punct(tok: &str) -> &str {
    let t = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-');
    t.strip_suffix("'s").or_else(|| t.strip_suffix("’s")).unwrap_or(t)
}

fn is_capitalized_word(w: &str) -> bool {
    let mut chars = w.chars();
    chars.next().is_some_and(|c| c.is_ascii_uppercase()) && chars.any(|c| c.is_ascii_lowercase())
}

// ============================================================================
// HTTP & SSE Handlers
// ============================================================================

async fn require_global_ai(state: &AppState) -> AppResult<ResolvedAiConfig> {
    resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| AppError::BadRequest("尚未配置全局 AI 接口，请先在「全局 AI 接口」中配置".into()))
}

pub async fn get_chapter_translations(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterHrefQuery>,
) -> AppResult<Json<ChapterTranslationsResponse>> {
    let spine_href = normalize_rel_href(&query.href);
    if spine_href.is_empty() { return Err(AppError::BadRequest("缺少章节参数 href".into())); }
    ensure_book_exists(&state.db, &book_id).await?;
    let target_lang = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .map_or_else(|| DEFAULT_TARGET_LANG.into(), |c| c.target_lang);
    let blocks = load_cached_blocks(&state.db, &book_id, &spine_href, &target_lang).await?;
    Ok(Json(ChapterTranslationsResponse { blocks }))
}

fn sse_error_event(e: &LlmError) -> Option<Event> {
    Event::default().event("error").json_data(serde_json::json!({ "code": e.code(), "message": e.to_string() })).ok()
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
    let cfg = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| AppError::BadRequest("AI_NOT_CONFIGURED: 尚未配置全局 AI 接口，请先在管理后台配置".into()))?;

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
        let _permit = svc.scheduler.acquire(Priority::Interactive).await;
        match svc.llm.stream_lookup(&cfg, llm_req).await {
            Ok(mut deltas) => {
                let mut full_text = String::new();
                while let Some(item) = deltas.next().await {
                    match item {
                        Ok(chunk) if !chunk.is_empty() => {
                            full_text.push_str(&chunk);
                            if let Ok(ev) = Event::default().event("delta").json_data(serde_json::json!({ "text": chunk })) {
                                yield Ok(ev);
                            }
                        }
                        Ok(_) => {}
                        Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } return; }
                    }
                }
                if let Ok(ev) = Event::default().event("done").json_data(serde_json::json!({ "full_text": full_text })) {
                    yield Ok(ev);
                }
            }
            Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

// ============================================================================
// Book Glossary CRUD & Extraction
// ============================================================================

pub async fn list_glossary(State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    ensure_book_exists(&state.db, &book_id).await?;
    Ok(Json(load_glossary_dtos(&state.db, &book_id).await?))
}

pub async fn create_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let (src, tgt) = (req.source_term.trim(), req.target_term.trim());
    if src.is_empty() || tgt.is_empty() { return Err(AppError::BadRequest("原词和译名均不能为空".into())); }
    let (id, note) = (Uuid::now_v7().to_string(), req.note.unwrap_or_default().trim().to_string());
    let res = sqlx::query("INSERT OR IGNORE INTO book_glossaries (id, book_id, source_term, target_term, note) VALUES (?, ?, ?, ?, ?)")
        .bind(&id).bind(&book_id).bind(src).bind(tgt).bind(&note)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
    }
    Ok(Json(GlossaryEntryDto { id, source_term: src.into(), target_term: tgt.into(), note }))
}

pub async fn update_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path((book_id, entry_id)): Path<(String, String)>,
    Json(req): Json<UpdateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    let mut item: GlossaryEntryDto = sqlx::query_as("SELECT * FROM book_glossaries WHERE id = ? AND book_id = ?")
        .bind(&entry_id).bind(&book_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("术语条目不存在".into()))?;

    if let Some(s) = req.source_term {
        let t = s.trim();
        if t.is_empty() { return Err(AppError::BadRequest("原词不能为空".into())); }
        item.source_term = t.into();
    }
    if let Some(s) = req.target_term {
        let t = s.trim();
        if t.is_empty() { return Err(AppError::BadRequest("译名不能为空".into())); }
        item.target_term = t.into();
    }
    if let Some(n) = req.note { item.note = n.trim().into(); }

    sqlx::query("UPDATE book_glossaries SET source_term = ?, target_term = ?, note = ? WHERE id = ?")
        .bind(&item.source_term).bind(&item.target_term).bind(&item.note).bind(&item.id)
        .execute(&state.db)
        .await?;
    Ok(Json(item))
}

pub async fn delete_glossary_entry(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path((book_id, entry_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let res = sqlx::query("DELETE FROM book_glossaries WHERE id = ? AND book_id = ?")
        .bind(&entry_id).bind(&book_id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 { return Err(AppError::NotFound("术语条目不存在".into())); }
    Ok(Json(OkResponse { ok: true }))
}

pub async fn extract_book_glossary(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    let book = load_book(&state.db, &book_id).await?;
    let cfg = require_global_ai(&state).await?;
    let preflight = state.translation.get_or_compute_preflight(&book, &cfg.target_lang).await?;

    let candidates = {
        let mut archive = state.translation.open_archive(&book.sha256).map_err(|e| AppError::internal(format!("分析书籍章节失败: {e}")))?;
        let chapter_blocks: Vec<Vec<TranslatableBlock>> = preflight
            .chapters
            .iter()
            .filter(|c| !c.auto_skip)
            .filter_map(|c| archive.read_chapter_blocks(&c.spine_href).ok().filter(|b| !b.is_empty()))
            .collect();
        extract_proper_noun_candidates(&chapter_blocks)
    };

    if !candidates.is_empty() {
        let permit = state.translation.scheduler.acquire(Priority::Interactive).await;
        let raw = state
            .translation
            .llm
            .extract_glossary(&cfg, &book.title, &book.description, &candidates)
            .await
            .map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;
        drop(permit);

        let existing: Vec<String> = sqlx::query_scalar("SELECT source_term FROM book_glossaries WHERE book_id = ?").bind(&book_id).fetch_all(&state.db).await?;
        let mut seen: HashSet<String> = existing.into_iter().map(|s| s.to_lowercase()).collect();
        for term in parse_glossary_extraction_output(&raw) {
            if seen.insert(term.source_term.to_lowercase()) {
                sqlx::query("INSERT OR IGNORE INTO book_glossaries (id, book_id, source_term, target_term, note) VALUES (?, ?, ?, ?, ?)")
                    .bind(Uuid::now_v7().to_string()).bind(&book_id).bind(&term.source_term).bind(&term.target_term).bind(&term.note)
                    .execute(&state.db)
                    .await?;
            }
        }
    }
    Ok(Json(load_glossary_dtos(&state.db, &book_id).await?))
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
    let target_lang = require_global_ai(&state).await?.target_lang;

    let active: Option<i64> = sqlx::query_scalar("SELECT 1 FROM translation_jobs WHERE book_id = ? AND status IN ('queued', 'running') LIMIT 1")
        .bind(&book.id)
        .fetch_optional(&state.db)
        .await?;
    if active.is_some() {
        return Err(AppError::Conflict("该书籍已有正在进行的后台翻译任务，请先停止原任务".into()));
    }

    let preflight = state.translation.get_or_compute_preflight(&book, &target_lang).await?;
    if preflight.same_language && !req.allow_same_language {
        return Err(AppError::BadRequest(format!(
            "探测到正文语种（{}）与目标语种（{}）一致，已自动防呆跳过翻译",
            preflight.detected_language_label, target_lang
        )));
    }

    let skipped_chapters: Vec<String> = match req.target_chapters {
        Some(targets) if !targets.is_empty() => {
            let set: HashSet<String> = targets.into_iter().map(|h| normalize_rel_href(&h)).collect();
            preflight.chapters.iter().filter(|c| !set.contains(&normalize_rel_href(&c.spine_href))).map(|c| c.spine_href.clone()).collect()
        }
        _ => preflight.chapters.iter().filter(|c| c.auto_skip).map(|c| c.spine_href.clone()).collect(),
    };
    let skipped_set: HashSet<&str> = skipped_chapters.iter().map(String::as_str).collect();
    let target_hrefs: Vec<String> = preflight
        .chapters
        .iter()
        .filter(|c| !c.block_hashes.is_empty() && !skipped_set.contains(c.spine_href.as_str()))
        .map(|c| c.spine_href.clone())
        .collect();
    if target_hrefs.is_empty() {
        return Err(AppError::BadRequest("没有需要翻译的正文章节".into()));
    }

    let total_chapters = target_hrefs.len() as i32;
    let skipped_json = serde_json::to_string(&skipped_chapters).unwrap_or_else(|_| "[]".into());

    {
        let mut rt = state.translation.rt.lock().unwrap();
        for href in &target_hrefs { rt.failed_block_reasons.remove(&(book.id.clone(), href.clone())); }
    }
    if req.force_retranslate {
        for href in &target_hrefs {
            sqlx::query("DELETE FROM chapter_translations WHERE book_id = ? AND spine_href = ? AND target_lang = ?")
                .bind(&book.id).bind(href).bind(&target_lang)
                .execute(&state.db)
                .await?;
        }
    }

    sqlx::query(
        "INSERT INTO translation_jobs (book_id, target_lang, status, total_chapters, completed_chapters, skipped_chapters_json, failed_blocks_count, actual_input_tokens, actual_output_tokens, pause_reason, created_at)
         VALUES (?, ?, 'queued', ?, 0, ?, 0, 0, 0, NULL, ?)
         ON CONFLICT(book_id) DO UPDATE SET
            target_lang = excluded.target_lang, status = 'queued', total_chapters = excluded.total_chapters,
            completed_chapters = 0, skipped_chapters_json = excluded.skipped_chapters_json,
            failed_blocks_count = 0, actual_input_tokens = 0, actual_output_tokens = 0,
            pause_reason = NULL, created_at = excluded.created_at",
    )
    .bind(&book.id).bind(&target_lang).bind(total_chapters).bind(&skipped_json).bind(Utc::now())
    .execute(&state.db)
    .await?;

    state.translation.job_notify.notify_one();
    Ok(Json(TranslationJobDto {
        book_id: book.id,
        status: "queued".into(),
        total_chapters,
        completed_chapters: 0,
        failed_blocks_count: 0,
        actual_input_tokens: 0,
        actual_output_tokens: 0,
        pause_reason: None,
    }))
}

pub async fn stop_translation_job(State(state): State<AppState>, AdminUser(_): AdminUser, Path(book_id): Path<String>) -> AppResult<Json<TranslationJobDto>> {
    let mut job: JobRow = sqlx::query_as("SELECT * FROM translation_jobs WHERE book_id = ?")
        .bind(&book_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".into()))?;
    if !matches!(job.status.as_str(), "queued" | "running") {
        return Err(AppError::BadRequest(format!("当前状态（{}）无需停止", job.status)));
    }
    if let Some(st) = state.translation.rt.lock().unwrap().running_jobs.get(&book_id) {
        st.cancel.store(true, Ordering::SeqCst);
    }
    let reason = "管理员手动停止".to_string();
    sqlx::query("UPDATE translation_jobs SET status = 'paused', pause_reason = ? WHERE book_id = ?")
        .bind(&reason).bind(&book_id)
        .execute(&state.db)
        .await?;
    job.status = "paused".into();
    job.pause_reason = Some(reason);
    Ok(Json(job.into()))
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

fn chapter_stats(
    block_hashes: &[String],
    is_job_running_here: bool,
    cached: Option<&HashMap<i32, String>>,
    batching: Option<&HashSet<i32>>,
    failed: Option<&HashMap<i32, String>>,
) -> (i32, i32, i32, &'static str) {
    let (mut done, mut bat, mut fail) = (0, 0, 0);
    for (i, hash) in block_hashes.iter().enumerate() {
        let idx = i as i32;
        match classify_block(idx, hash, cached.and_then(|m| m.get(&idx)).map(String::as_str), batching, failed).0 {
            "translated" => done += 1,
            "batching" => bat += 1,
            "failed" => fail += 1,
            _ => {}
        }
    }
    let total = block_hashes.len() as i32;
    let status = if bat > 0 || is_job_running_here {
        "running"
    } else if done >= total && fail == 0 {
        "completed"
    } else if done > 0 || fail > 0 {
        "partial"
    } else {
        "untranslated"
    };
    (done, bat, fail, status)
}

pub async fn get_book_translation_workbench(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
    Query(query): Query<WorkbenchQuery>,
) -> AppResult<Json<AdminBookWorkbenchDto>> {
    let book = load_book(&state.db, &book_id).await?;
    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let target_lang = global_cfg.as_ref().map_or_else(|| DEFAULT_TARGET_LANG.into(), |c| c.target_lang.clone());
    let preflight = state.translation.get_or_compute_preflight(&book, &target_lang).await?;

    let active_job: Option<TranslationJobDto> = sqlx::query_as::<_, JobRow>(
        "SELECT * FROM translation_jobs WHERE book_id = ?",
    )
    .bind(&book.id)
    .fetch_optional(&state.db)
    .await?
    .map(Into::into);

    // Snapshot runtime flags BEFORE reading SQLite so persisted blocks never flicker as pending
    let (active_batches, failed_reasons, job_running_href) = {
        let rt = state.translation.rt.lock().unwrap();
        let running_href = active_job
            .as_ref()
            .filter(|j| j.status == "running")
            .and_then(|j| rt.running_jobs.get(&j.book_id))
            .and_then(|p| p.current_chapter_href.clone());
        (rt.active_batch_blocks.clone(), rt.failed_block_reasons.clone(), running_href)
    };

    let cached_by_href = load_cached_hashes_by_href(&state.db, &book.id, &target_lang).await?;
    let glossary_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM book_glossaries WHERE book_id = ?").bind(&book.id).fetch_one(&state.db).await?;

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
        let key = (book.id.clone(), ch.spine_href.clone());
        let (done, bat, fail, ch_status) = chapter_stats(
            &ch.block_hashes,
            job_running_href.as_deref() == Some(ch.spine_href.as_str()),
            cached_by_href.get(&ch.spine_href),
            active_batches.get(&key),
            failed_reasons.get(&key),
        );
        let ch_total = ch.block_hashes.len() as i32;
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
            let source_blocks = state.translation.load_chapter_blocks(&book.sha256, &spine_href)?;
            let cached_map = load_cached_blocks_map(&state.db, &book.id, &spine_href, &target_lang).await?;
            let key = (book.id.clone(), spine_href.clone());
            let (batching, failed) = (active_batches.get(&key), failed_reasons.get(&key));

            let (mut paragraphs, mut done, mut bat, mut fail) = (Vec::with_capacity(source_blocks.len()), 0, 0, 0);
            for sb in source_blocks {
                let cached_entry = cached_map.get(&sb.block_index);
                let (st, err) = classify_block(sb.block_index, &sb.source_hash, cached_entry.map(|c| c.source_hash.as_str()), batching, failed);
                let translated = (st == "translated").then(|| cached_entry.unwrap().translated_text.clone());
                match st {
                    "translated" => done += 1,
                    "batching" => bat += 1,
                    "failed" => fail += 1,
                    _ => {}
                }
                paragraphs.push(AdminProofParagraphDto {
                    block_index: sb.block_index,
                    source: sb.text,
                    translated,
                    status: st.into(),
                    error_reason: err.map(str::to_string),
                });
            }
            Some(AdminChapterProofDto {
                spine_href,
                total_blocks: paragraphs.len() as i32,
                completed_blocks: done,
                batching_blocks: bat,
                failed_blocks: fail,
                paragraphs,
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
        book_id: book.id,
        description: book.description,
        detected_language_label: preflight.detected_language_label,
        same_language: preflight.same_language,
        target_lang,
        translate_model: global_cfg.as_ref().map(|c| c.translate_model.clone()),
        system_prompt: global_cfg.and_then(|c| c.system_prompt),
        batch_size: MAX_BLOCKS_PER_BATCH as i32,
        estimated_tokens: preflight.estimated_tokens as i32,
        status: book_status.into(),
        active_job,
        glossary_count: glossary_count as i32,
        total_body_chapters,
        completed_chapters,
        total_blocks,
        completed_blocks,
        failed_blocks_count,
        actual_input_tokens: in_tok,
        actual_output_tokens: out_tok,
        chapters,
        proof,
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
    let source_blocks = state.translation.load_chapter_blocks(&book.sha256, &spine_href)?;
    let target = source_blocks.iter().find(|b| b.block_index == req.block_index).ok_or_else(|| AppError::NotFound("段落不存在".into()))?;
    let chapter_title = state
        .translation
        .get_or_compute_preflight(&book, &cfg.target_lang)
        .await
        .ok()
        .and_then(|p| p.chapters.into_iter().find(|c| normalize_rel_href(&c.spine_href) == spine_href).map(|c| c.title))
        .unwrap_or_else(|| spine_href.clone());

    let translated_by_idx: HashMap<i32, String> = load_cached_blocks_map(&state.db, &book.id, &spine_href, &cfg.target_lang)
        .await?
        .into_iter()
        .map(|(k, v)| (k, v.translated_text))
        .collect();
    let glossary = load_book_glossary_entries(&state.db, &book.id).await?;
    let ctx = build_batch_context(&source_blocks, &translated_by_idx, target.block_index, target.block_index, &book.title, &book.description, &chapter_title);

    let permit = state.translation.scheduler.acquire(Priority::Interactive).await;
    let outcome = translate_batch(&state.translation.llm, &cfg, std::slice::from_ref(target), &glossary, &ctx)
        .await
        .map_err(|e| AppError::BadRequest(format!("重试翻译失败: {e}")))?;
    drop(permit);

    let key = (book.id.clone(), spine_href.clone());
    if let Some(text) = outcome.translated.get(&target.block_index) {
        let dto = TranslatedBlockDto { block_index: target.block_index, source_hash: target.source_hash.clone(), translated_text: text.clone() };
        persist_translated_blocks(&state.db, &book.id, &spine_href, &cfg.target_lang, &[dto])
            .await
            .map_err(|e| AppError::internal(format!("写入译文失败: {e}")))?;
        if let Some(fm) = state.translation.rt.lock().unwrap().failed_block_reasons.get_mut(&key) {
            fm.remove(&target.block_index);
        }
        return Ok(Json(AdminProofParagraphDto {
            block_index: target.block_index, source: target.text.clone(), translated: Some(text.clone()), status: "translated".into(), error_reason: None,
        }));
    }

    let reason = outcome.failed.first().map_or_else(|| "模型未返回有效译文".into(), |f| f.reason.clone());
    state.translation.rt.lock().unwrap().failed_block_reasons.entry(key).or_default().insert(target.block_index, reason.clone());
    Ok(Json(AdminProofParagraphDto {
        block_index: target.block_index, source: target.text.clone(), translated: None, status: "failed".into(), error_reason: Some(reason),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn priority_scheduler_strictly_preempts_background_with_interactive() {
        let sched = PriorityScheduler::new(1);
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let hold = sched.acquire(Priority::Background).await;

        let (s1, o1) = (Arc::clone(&sched), Arc::clone(&order));
        let bg = tokio::spawn(async move { let _p = s1.acquire(Priority::Background).await; o1.lock().unwrap().push("bg"); });
        tokio::time::sleep(Duration::from_millis(15)).await;

        let (s2, o2) = (Arc::clone(&sched), Arc::clone(&order));
        let fg = tokio::spawn(async move { let _p = s2.acquire(Priority::Interactive).await; o2.lock().unwrap().push("interactive"); });
        tokio::time::sleep(Duration::from_millis(15)).await;

        drop(hold);
        fg.await.unwrap();
        bg.await.unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["interactive", "bg"]);
    }

    #[test]
    fn proper_noun_candidate_scanner_extracts_names_and_ignores_stopwords() {
        let blocks = vec![vec![
            TranslatableBlock { block_index: 0, source_hash: "a".into(), text: "Before dawn broke over Solis Basin, Mira met Master Vaelen at the observatory.".into() },
            TranslatableBlock { block_index: 1, source_hash: "b".into(), text: "The wind from Solis Basin reminded Mira of Master Vaelen's warning.".into() },
        ]];
        let terms: Vec<String> = extract_proper_noun_candidates(&blocks).into_iter().map(|c| c.term).collect();
        assert!(terms.iter().any(|t| t == "Solis Basin") && terms.iter().any(|t| t == "Master Vaelen") && terms.iter().any(|t| t == "Mira"));
        assert!(!terms.iter().any(|t| t == "Before" || t == "The"));
    }

    #[test]
    fn estimate_tokens_weights_ascii_and_cjk_differently() {
        let en_tokens = estimate_tokens("The wind from Solis Basin reminded Mira of Master Vaelen's warning.");
        assert!((15..=20).contains(&en_tokens));
        let zh = "来自索利斯盆地的风让米拉想起了瓦伦大师的警告。";
        assert_eq!(estimate_tokens(zh), zh.chars().count());
    }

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
