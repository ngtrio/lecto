//! Bilingual translation engine:
//! - Strict 2-priority scheduler (Interactive lookup/glossary/retry preempts Background book jobs)
//! - Single-writer serialized SQLite WAL writes (`write_lock`)
//! - Shared read-only chapter cache (`GET /api/v1/books/{id}/chapters/translations?href=...`)
//! - Contextual word/sentence AI lookup SSE (`POST /api/v1/books/{id}/lookup`)
//! - 3-state book glossary CRUD (`proposed` / `confirmed` / `locked`) & 2-stage extraction
//! - Admin background whole-book/chapter translation worker, Two-Pane workbench, proofing & block retry

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::Json;
use chrono::{DateTime, Utc};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use tokio::sync::{oneshot, Mutex as AsyncMutex, Notify};
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::db::{ensure_book_exists, DbPool};
use crate::epub::{
    extract_chapter_blocks, normalize_rel_href, preflight_translation, EpubArchive,
    TranslatableBlock, TranslationPreflight,
};
use crate::error::{AppError, AppResult};
use crate::library::{epub_blob_key, load_book, BookRow};
use crate::llm::{
    compute_profile_hash, is_cjk, parse_glossary_extraction_output, resolve_effective_ai_config,
    resolve_global_ai_config, translate_batch_with_bisection, BatchContext, BisectionOptions,
    GlossaryCandidate, GlossaryPromptEntry, LlmClient, LlmError, LookupLlmRequest,
    ReadonlyContextPair, ResolvedAiConfig,
};
use crate::state::AppState;
use crate::storage::{BlobKind, LocalFsStore};

const MAX_BLOCKS_PER_BATCH: usize = 24;
const MAX_TOKENS_PER_BATCH: usize = 1600;
const BLOCK_MARKUP_OVERHEAD_TOKENS: usize = 8;
const MAX_CHAPTER_REF_TOKENS: usize = 9000;
const SLIDING_WINDOW_BLOCKS: usize = 5;
const MAX_FINISHED_LIVE_JOBS: usize = 20;

// ============================================================================
// HTTP DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct TranslatedBlockDto {
    pub block_index: i32,
    pub source_hash: String,
    pub translated_text: String,
}

#[derive(Debug, Deserialize)]
pub struct ChapterHrefQuery {
    pub href: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterTranslationsResponse {
    pub book_id: String,
    pub spine_href: String,
    pub target_lang: String,
    pub profile_hash: Option<String>,
    pub total_blocks: usize,
    pub completed_blocks: usize,
    pub complete: bool,
    pub blocks: Vec<TranslatedBlockDto>,
}

#[derive(Debug, Deserialize)]
pub struct LookupRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub book_title: Option<String>,
    pub chapter_title: Option<String>,
    pub target_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct GlossaryEntryDto {
    pub id: String,
    pub book_id: String,
    pub source_term: String,
    pub target_term: String,
    pub note: String,
    pub status: String,
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ListGlossaryQuery {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateGlossaryRequest {
    pub source_term: String,
    pub target_term: String,
    pub note: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateGlossaryRequest {
    pub source_term: Option<String>,
    pub target_term: Option<String>,
    pub note: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookTranslationProgressDto {
    pub id: String,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobLiveProgressDto {
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub current_chapter_href: Option<String>,
    pub current_chapter_title: Option<String>,
    pub blocks_per_minute: f32,
    pub eta_seconds: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslationJobDto {
    pub id: String,
    pub book_id: String,
    pub book_title: String,
    pub requested_by: String,
    pub target_lang: String,
    pub profile_hash: String,
    pub status: String,
    pub total_chapters: i32,
    pub completed_chapters: i32,
    pub skipped_chapters: Vec<String>,
    pub failed_blocks_count: i32,
    pub estimated_tokens: i32,
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
    pub pause_reason: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub live: Option<JobLiveProgressDto>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTranslationJobRequest {
    pub book_id: String,
    pub skipped_chapters: Option<Vec<String>>,
    #[serde(default)]
    pub target_chapters: Option<Vec<String>>,
    pub target_lang: Option<String>,
    #[serde(default)]
    pub allow_same_language: bool,
    #[serde(default)]
    pub force_retranslate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlossaryCountsDto {
    pub total: i32,
    pub locked: i32,
    pub confirmed: i32,
    pub proposed: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub block_states: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminBookWorkbenchDto {
    pub book_id: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub detected_language_label: String,
    pub same_language: bool,
    pub ai_configured: bool,
    pub target_lang: String,
    pub translate_model: Option<String>,
    pub system_prompt: Option<String>,
    pub batch_size: i32,
    pub estimated_tokens: i32,
    pub status: String,
    pub active_job: Option<TranslationJobDto>,
    pub glossary_counts: GlossaryCountsDto,
    pub total_body_chapters: i32,
    pub completed_chapters: i32,
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub failed_blocks_count: i32,
    pub actual_input_tokens: i32,
    pub actual_output_tokens: i32,
    pub blocks_per_minute: f32,
    pub eta_seconds: Option<i32>,
    pub chapters: Vec<AdminWorkbenchChapterDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminProofParagraphDto {
    pub block_index: i32,
    pub source: String,
    pub translated: Option<String>,
    pub status: String,
    pub error_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminChapterProofDto {
    pub book_id: String,
    pub spine_href: String,
    pub title: String,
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
    id: String,
    book_id: String,
    requested_by: String,
    target_lang: String,
    profile_hash: String,
    status: String,
    total_chapters: i32,
    completed_chapters: i32,
    skipped_chapters_json: String,
    failed_blocks_count: i32,
    estimated_tokens: i32,
    actual_input_tokens: i32,
    actual_output_tokens: i32,
    pause_reason: Option<String>,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

const JOB_COLS: &str = "id, book_id, requested_by, target_lang, profile_hash, status, total_chapters, completed_chapters, skipped_chapters_json, failed_blocks_count, estimated_tokens, actual_input_tokens, actual_output_tokens, pause_reason, error_message, created_at, updated_at";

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
            let next = g.interactive.pop_front().or_else(|| g.background.pop_front());
            let Some(tx) = next else { break };
            if tx.send(()).is_ok() {
                g.in_use += 1;
            }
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
            let can_take = g.in_use < g.limit && (priority == Priority::Interactive || g.interactive.is_empty());
            if can_take {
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

struct JobLiveState {
    started_at: Instant,
    session_blocks_done: i32,
    finished: bool,
    finished_at: Option<Instant>,
    total_blocks: i32,
    completed_blocks: i32,
    current_chapter_href: Option<String>,
    current_chapter_title: Option<String>,
    blocks_per_minute: f32,
    eta_seconds: Option<i32>,
    input_tokens: i32,
    output_tokens: i32,
    failed_blocks: i32,
}

impl JobLiveState {
    fn recompute_rate(&mut self) {
        let elapsed = self.started_at.elapsed().as_secs_f32();
        if self.session_blocks_done > 0 && elapsed > 0.1 {
            let bpm = (self.session_blocks_done as f32) / (elapsed / 60.0);
            self.blocks_per_minute = (bpm * 10.0).round() / 10.0;
            let rem = (self.total_blocks - self.completed_blocks).max(0);
            self.eta_seconds = (rem > 0 && bpm > 0.05).then(|| ((rem as f32 / bpm) * 60.0).ceil() as i32);
        } else {
            self.blocks_per_minute = 0.0;
            self.eta_seconds = None;
        }
    }

    fn snapshot(&self) -> (JobLiveProgressDto, i32, i32, i32) {
        (
            JobLiveProgressDto {
                total_blocks: self.total_blocks,
                completed_blocks: self.completed_blocks,
                current_chapter_href: self.current_chapter_href.clone(),
                current_chapter_title: self.current_chapter_title.clone(),
                blocks_per_minute: self.blocks_per_minute,
                eta_seconds: self.eta_seconds,
            },
            self.input_tokens,
            self.output_tokens,
            self.failed_blocks,
        )
    }
}

#[derive(Default)]
struct RuntimeState {
    live_jobs: HashMap<String, JobLiveState>,
    active_batch_blocks: HashMap<(String, String), HashSet<i32>>,
    failed_block_reasons: HashMap<(String, String), HashMap<i32, String>>,
    preflight_cache: HashMap<(String, String), TranslationPreflight>,
    active_job_cancels: HashMap<String, Arc<AtomicBool>>,
}

impl RuntimeState {
    fn prune_finished_live_jobs(&mut self) {
        let mut finished: Vec<(String, Instant)> = self
            .live_jobs
            .iter()
            .filter_map(|(k, v)| v.finished.then(|| (k.clone(), v.finished_at.unwrap_or(v.started_at))))
            .collect();
        if finished.len() > MAX_FINISHED_LIVE_JOBS {
            finished.sort_by_key(|(_, t)| *t);
            for (k, _) in finished.into_iter().take(self.live_jobs.len().saturating_sub(MAX_FINISHED_LIVE_JOBS)) {
                self.live_jobs.remove(&k);
            }
        }
    }
}

pub struct TranslationService {
    db: DbPool,
    storage: Arc<LocalFsStore>,
    llm: Arc<LlmClient>,
    secret_key: [u8; 32],
    pub scheduler: Arc<PriorityScheduler>,
    pub write_lock: Arc<AsyncMutex<()>>,
    pub bisection_opts: BisectionOptions,
    rt: Mutex<RuntimeState>,
    job_notify: Arc<Notify>,
    worker_started: AtomicBool,
}

impl TranslationService {
    pub fn new(
        db: DbPool,
        storage: Arc<LocalFsStore>,
        llm: Arc<LlmClient>,
        secret_key: [u8; 32],
        max_concurrency: usize,
        bisection_opts: BisectionOptions,
    ) -> Arc<Self> {
        Arc::new(Self {
            db,
            storage,
            llm,
            secret_key,
            scheduler: PriorityScheduler::new(max_concurrency),
            write_lock: Arc::new(AsyncMutex::new(())),
            bisection_opts,
            rt: Mutex::new(RuntimeState::default()),
            job_notify: Arc::new(Notify::new()),
            worker_started: AtomicBool::new(false),
        })
    }

    pub fn ensure_worker_started(self: &Arc<Self>) {
        if self.worker_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            let _ = svc.recover_stale_running_jobs().await;
            svc.background_worker_loop().await;
        });
    }

    pub fn wake_worker(&self) {
        self.job_notify.notify_one();
    }

    fn signal_job_stop(&self, job_id: &str) {
        if let Some(flag) = self.rt.lock().unwrap().active_job_cancels.get(job_id) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn get_live_snapshot(&self, job_id: &str) -> Option<(JobLiveProgressDto, i32, i32, i32)> {
        self.rt.lock().unwrap().live_jobs.get(job_id).map(JobLiveState::snapshot)
    }

    fn finish_live_job(&self, job_id: &str, completed_cleanly: bool) {
        let mut rt = self.rt.lock().unwrap();
        if let Some(st) = rt.live_jobs.get_mut(job_id) {
            st.finished = true;
            st.finished_at = Some(Instant::now());
            st.eta_seconds = if completed_cleanly { Some(0) } else { None };
            if completed_cleanly {
                st.current_chapter_href = None;
                st.current_chapter_title = None;
            }
        }
        rt.prune_finished_live_jobs();
    }

    async fn get_or_compute_preflight(&self, book: &BookRow, target_lang: &str) -> AppResult<TranslationPreflight> {
        let key = (book.sha256.clone(), target_lang.to_string());
        if let Some(hit) = self.rt.lock().unwrap().preflight_cache.get(&key).cloned() {
            return Ok(hit);
        }
        let bytes = self
            .storage
            .get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256))
            .await
            .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;
        let report = preflight_translation(&bytes, &book.original_filename, target_lang)
            .map_err(|e| AppError::internal(format!("解析书籍目录失败: {e}")))?;
        self.rt.lock().unwrap().preflight_cache.insert(key, report.clone());
        Ok(report)
    }

    async fn recover_stale_running_jobs(&self) -> AppResult<()> {
        let _guard = self.write_lock.lock().await;
        sqlx::query(
            "UPDATE translation_jobs SET status = 'paused', pause_reason = '服务重启中断，可点击继续从断点续翻', updated_at = ? WHERE status = 'running'",
        )
        .bind(Utc::now())
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn background_worker_loop(self: Arc<Self>) {
        loop {
            let next: Result<Option<JobRow>, _> = sqlx::query_as(&format!(
                "SELECT {JOB_COLS} FROM translation_jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 1"
            ))
            .fetch_optional(&self.db)
            .await;

            match next {
                Ok(Some(job)) => {
                    let job_id = job.id.clone();
                    let cancel_flag = Arc::new(AtomicBool::new(false));
                    self.rt.lock().unwrap().active_job_cancels.insert(job_id.clone(), Arc::clone(&cancel_flag));
                    if let Err(e) = self.run_background_job(job, &cancel_flag).await {
                        tracing::error!(job_id = %job_id, error = %e, "background translation job failed");
                    }
                    self.rt.lock().unwrap().active_job_cancels.remove(&job_id);
                }
                Ok(None) => self.job_notify.notified().await,
                Err(e) => {
                    tracing::error!(error = %e, "failed to poll translation_jobs");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }

    async fn is_job_stopped(&self, job_id: &str) -> AppResult<bool> {
        let st: Option<String> = sqlx::query_scalar("SELECT status FROM translation_jobs WHERE id = ?")
            .bind(job_id)
            .fetch_optional(&self.db)
            .await?;
        Ok(st.is_none_or(|s| matches!(s.as_str(), "paused" | "cancelled")))
    }

    async fn update_job_progress(
        &self,
        job_id: &str,
        status: Option<&str>,
        total_chapters: i32,
        completed_chapters: i32,
        failed_blocks: i32,
        in_tok: i32,
        out_tok: i32,
    ) -> AppResult<()> {
        let _guard = self.write_lock.lock().await;
        if let Some(st) = status {
            sqlx::query(
                "UPDATE translation_jobs SET status = ?, total_chapters = ?, completed_chapters = ?, failed_blocks_count = ?, actual_input_tokens = ?, actual_output_tokens = ?, pause_reason = NULL, updated_at = ? WHERE id = ?",
            )
            .bind(st).bind(total_chapters).bind(completed_chapters).bind(failed_blocks).bind(in_tok).bind(out_tok).bind(Utc::now()).bind(job_id)
            .execute(&self.db)
            .await?;
        } else {
            sqlx::query(
                "UPDATE translation_jobs SET total_chapters = ?, completed_chapters = ?, failed_blocks_count = ?, actual_input_tokens = ?, actual_output_tokens = ?, updated_at = ? WHERE id = ?",
            )
            .bind(total_chapters).bind(completed_chapters).bind(failed_blocks).bind(in_tok).bind(out_tok).bind(Utc::now()).bind(job_id)
            .execute(&self.db)
            .await?;
        }
        Ok(())
    }

    async fn mark_job_status(&self, job_id: &str, status: &str, pause_reason: Option<String>, err_msg: Option<String>) -> AppResult<()> {
        let _guard = self.write_lock.lock().await;
        sqlx::query("UPDATE translation_jobs SET status = ?, pause_reason = ?, error_message = ?, updated_at = ? WHERE id = ?")
            .bind(status).bind(pause_reason).bind(err_msg).bind(Utc::now()).bind(job_id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn run_background_job(&self, job: JobRow, cancel_flag: &Arc<AtomicBool>) -> AppResult<()> {
        let job_id = job.id.clone();
        {
            let _guard = self.write_lock.lock().await;
            let res = sqlx::query(
                "UPDATE translation_jobs SET status = 'running', pause_reason = NULL, error_message = NULL, updated_at = ? WHERE id = ? AND status = 'queued'",
            )
            .bind(Utc::now())
            .bind(&job_id)
            .execute(&self.db)
            .await?;
            if res.rows_affected() == 0 {
                return Ok(());
            }
        }

        let Some(mut cfg) = resolve_global_ai_config(&self.db, &self.secret_key).await? else {
            return self.mark_job_status(&job_id, "paused", Some("未配置全局 AI 接口，请配置后继续".into()), None).await;
        };
        if !job.target_lang.trim().is_empty() && cfg.target_lang != job.target_lang {
            cfg.target_lang = job.target_lang.clone();
            cfg.profile_hash = job.profile_hash.clone();
        }

        let Ok(book) = load_book(&self.db, &job.book_id).await else {
            return self.mark_job_status(&job_id, "cancelled", Some("关联书籍已被删除".into()), None).await;
        };
        let epub_bytes = match self.storage.get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256)).await {
            Ok(b) => b,
            Err(e) => return self.mark_job_status(&job_id, "paused", Some(format!("读取 EPUB 原文件失败: {e}")), Some(e.to_string())).await,
        };

        // Open EPUB ZIP + OPF once for the entire job instead of once per chapter
        let mut archive = match EpubArchive::open(&epub_bytes) {
            Ok(a) => a,
            Err(e) => return self.mark_job_status(&job_id, "paused", Some(format!("解析 EPUB 目录失败: {e}")), Some(e.to_string())).await,
        };
        let inspected = match archive.inspect(&book.original_filename, false) {
            Ok(i) => i,
            Err(e) => return self.mark_job_status(&job_id, "paused", Some(format!("解析 EPUB 目录失败: {e}")), Some(e.to_string())).await,
        };
        let skipped: HashSet<String> = serde_json::from_str::<Vec<String>>(&job.skipped_chapters_json).unwrap_or_default().into_iter().collect();

        let mut target_chapters = Vec::new();
        for sp in &inspected.spine {
            if skipped.contains(&sp.href) { continue; }
            if let Ok(blocks) = archive.read_chapter_blocks(&sp.href) {
                if !blocks.is_empty() {
                    let title = if sp.title.trim().is_empty() { sp.href.clone() } else { sp.title.clone() };
                    target_chapters.push((sp.href.clone(), title, blocks));
                }
            }
        }

        let cached_hashes: Vec<(String, i32, String)> = sqlx::query_as(
            "SELECT spine_href, block_index, source_hash FROM chapter_translations WHERE book_id = ? AND target_lang = ? AND profile_hash = ?",
        )
        .bind(&book.id).bind(&cfg.target_lang).bind(&cfg.profile_hash)
        .fetch_all(&self.db)
        .await?;
        let mut cached_by_href: HashMap<String, HashMap<i32, HashSet<String>>> = HashMap::new();
        for (h, idx, sh) in cached_hashes {
            cached_by_href.entry(h).or_default().entry(idx).or_default().insert(sh);
        }

        let (mut init_total_blocks, mut init_done_blocks) = (0i32, 0i32);
        for (href, _, blocks) in &target_chapters {
            init_total_blocks += blocks.len() as i32;
            let cm = cached_by_href.get(href);
            init_done_blocks += blocks
                .iter()
                .filter(|b| cm.and_then(|m| m.get(&b.block_index)).is_some_and(|s| s.contains(&b.source_hash)))
                .count() as i32;
        }

        let total_chapters = target_chapters.len() as i32;
        let (mut completed_chapters, mut total_failed, mut total_in, mut total_out) =
            (0i32, 0i32, job.actual_input_tokens, job.actual_output_tokens);

        self.rt.lock().unwrap().live_jobs.insert(
            job_id.clone(),
            JobLiveState {
                started_at: Instant::now(),
                session_blocks_done: 0,
                finished: false,
                finished_at: None,
                total_blocks: init_total_blocks,
                completed_blocks: init_done_blocks,
                current_chapter_href: None,
                current_chapter_title: None,
                blocks_per_minute: 0.0,
                eta_seconds: None,
                input_tokens: total_in,
                output_tokens: total_out,
                failed_blocks: 0,
            },
        );

        let glossary = load_book_glossary_entries(&self.db, &book.id).await?;

        for (spine_href, ch_title, blocks) in target_chapters {
            if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped(&job_id).await? {
                self.finish_live_job(&job_id, false);
                return Ok(());
            }

            let cached = load_cached_blocks_map(&self.db, &book.id, &spine_href, &cfg.target_lang, &cfg.profile_hash).await?;
            let missing: Vec<TranslatableBlock> = blocks
                .iter()
                .filter(|b| cached.get(&b.block_index).is_none_or(|c| c.source_hash != b.source_hash))
                .cloned()
                .collect();

            if missing.is_empty() {
                completed_chapters += 1;
                self.update_job_progress(&job_id, None, total_chapters, completed_chapters, total_failed, total_in, total_out).await?;
                continue;
            }

            if let Some(st) = self.rt.lock().unwrap().live_jobs.get_mut(&job_id) {
                st.current_chapter_href = Some(spine_href.clone());
                st.current_chapter_title = Some(ch_title.clone());
            }

            match self
                .translate_chapter_batches(&book, &spine_href, &ch_title, &cfg, &blocks, &cached, missing, &glossary, cancel_flag, &job_id)
                .await
            {
                Ok((in_t, out_t, ch_failed)) => {
                    total_in = total_in.saturating_add(in_t as i32);
                    total_out = total_out.saturating_add(out_t as i32);
                    total_failed += ch_failed as i32;
                    if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped(&job_id).await? {
                        self.finish_live_job(&job_id, false);
                        self.update_job_progress(&job_id, None, total_chapters, completed_chapters, total_failed, total_in, total_out).await?;
                        return Ok(());
                    }
                    completed_chapters += 1;
                    self.update_job_progress(&job_id, None, total_chapters, completed_chapters, total_failed, total_in, total_out).await?;
                }
                Err(llm_err) => {
                    let msg = if llm_err.is_fatal_circuit_break() {
                        format!("熔断暂停：{llm_err}")
                    } else {
                        format!("限流或上游异常自动暂停（可断点续翻）：{llm_err}")
                    };
                    self.finish_live_job(&job_id, false);
                    self.mark_job_status(&job_id, "paused", Some(msg), Some(llm_err.to_string())).await?;
                    return Ok(());
                }
            }
        }

        if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped(&job_id).await? {
            self.finish_live_job(&job_id, false);
            return Ok(());
        }

        let final_status = if total_failed > 0 { "completed_with_errors" } else { "completed" };
        self.finish_live_job(&job_id, true);
        self.update_job_progress(&job_id, Some(final_status), total_chapters, completed_chapters, total_failed, total_in, total_out).await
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
        job_id: &str,
    ) -> Result<(u32, u32, usize), LlmError> {
        let mut translated_by_idx: HashMap<i32, String> = cached.iter().map(|(&i, c)| (i, c.translated_text.clone())).collect();
        // Hoist static full-chapter reference ONCE per chapter instead of rebuilding on every batch!
        let (chapter_ref, ref_truncated) = build_chapter_reference(all_blocks);
        let key = (book.id.clone(), spine_href.to_string());
        let (mut in_tokens, mut out_tokens, mut failed_total) = (0u32, 0u32, 0usize);

        for batch in split_into_batches(missing) {
            if cancel_flag.load(Ordering::SeqCst) {
                break;
            }
            let start_idx = batch.first().map_or(0, |b| b.block_index);
            let end_idx = batch.last().map_or(start_idx, |b| b.block_index);
            let ctx = build_batch_context(
                all_blocks,
                &translated_by_idx,
                start_idx,
                end_idx,
                &book.title,
                &book.description,
                chapter_title,
                chapter_ref.clone(),
                ref_truncated,
            );
            let batch_indices: HashSet<i32> = batch.iter().map(|b| b.block_index).collect();
            self.rt.lock().unwrap().active_batch_blocks.insert(key.clone(), batch_indices);

            let permit = self.scheduler.acquire(Priority::Background).await;
            let res = translate_batch_with_bisection(&self.llm, cfg, &batch, glossary, &ctx, &self.bisection_opts).await;
            drop(permit);
            self.rt.lock().unwrap().active_batch_blocks.remove(&key);

            let outcome = res?;
            in_tokens = in_tokens.saturating_add(outcome.input_tokens);
            out_tokens = out_tokens.saturating_add(outcome.output_tokens);
            failed_total += outcome.failed.len();

            let mut persisted = Vec::new();
            let mut succeeded_indices = Vec::new();
            for b in &batch {
                if let Some(tr) = outcome.translated.get(&b.block_index) {
                    translated_by_idx.insert(b.block_index, tr.clone());
                    succeeded_indices.push(b.block_index);
                    persisted.push(TranslatedBlockDto {
                        block_index: b.block_index,
                        source_hash: b.source_hash.clone(),
                        translated_text: tr.clone(),
                    });
                }
            }

            if !persisted.is_empty() {
                persist_translated_blocks(&self.db, &self.write_lock, &book.id, spine_href, &cfg.target_lang, &cfg.profile_hash, &persisted)
                    .await
                    .map_err(|e| LlmError::InvalidResponse(format!("数据库写入失败: {e}")))?;
            }

            let mut rt = self.rt.lock().unwrap();
            if !succeeded_indices.is_empty() {
                if let Some(fm) = rt.failed_block_reasons.get_mut(&key) {
                    for idx in succeeded_indices { fm.remove(&idx); }
                }
            }
            if !outcome.failed.is_empty() {
                let fm = rt.failed_block_reasons.entry(key.clone()).or_default();
                for f in &outcome.failed { fm.insert(f.block_index, f.reason.clone()); }
            }
            if let Some(st) = rt.live_jobs.get_mut(job_id) {
                let newly = persisted.len() as i32;
                st.completed_blocks = (st.completed_blocks + newly).min(st.total_blocks);
                st.session_blocks_done += newly;
                st.input_tokens = st.input_tokens.saturating_add(outcome.input_tokens as i32);
                st.output_tokens = st.output_tokens.saturating_add(outcome.output_tokens as i32);
                st.failed_blocks += outcome.failed.len() as i32;
                st.recompute_rate();
            }
        }

        Ok((in_tokens, out_tokens, failed_total))
    }
}

// ============================================================================
// Context Builder, Token Estimator, Batch Splitter & DB Helpers
// ============================================================================

fn build_chapter_reference(all_blocks: &[TranslatableBlock]) -> (Option<String>, bool) {
    let (mut buf, mut truncated, mut tokens) = (String::new(), false, 0usize);
    for b in all_blocks {
        let bt = estimate_tokens(&b.text) + 1;
        if tokens + bt > MAX_CHAPTER_REF_TOKENS {
            truncated = true;
            break;
        }
        if !buf.is_empty() { buf.push_str("\n\n"); }
        buf.push_str(&b.text);
        tokens += bt;
    }
    ((!buf.is_empty()).then_some(buf), truncated)
}

#[allow(clippy::too_many_arguments)]
fn build_batch_context(
    all_blocks: &[TranslatableBlock],
    translated_by_idx: &HashMap<i32, String>,
    start_idx: i32,
    end_idx: i32,
    book_title: &str,
    book_description: &str,
    chapter_title: &str,
    chapter_reference: Option<String>,
    ref_truncated: bool,
) -> BatchContext {
    let mut prev: Vec<ReadonlyContextPair> = all_blocks
        .iter()
        .filter(|b| b.block_index < start_idx)
        .rev()
        .filter_map(|b| {
            translated_by_idx.get(&b.block_index).map(|tr| ReadonlyContextPair { source: b.text.clone(), translated: tr.clone() })
        })
        .take(SLIDING_WINDOW_BLOCKS)
        .collect();
    prev.reverse();

    let lookahead_sources = if ref_truncated {
        all_blocks.iter().filter(|b| b.block_index > end_idx).take(2).map(|b| b.text.clone()).collect()
    } else {
        Vec::new()
    };

    BatchContext {
        book_title: Some(book_title.into()),
        book_description: (!book_description.trim().is_empty()).then(|| book_description.into()),
        chapter_title: (!chapter_title.trim().is_empty()).then(|| chapter_title.into()),
        chapter_reference,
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

fn estimate_block_batch_tokens(text: &str) -> usize {
    estimate_tokens(text) + BLOCK_MARKUP_OVERHEAD_TOKENS
}

fn split_into_batches(blocks: Vec<TranslatableBlock>) -> Vec<Vec<TranslatableBlock>> {
    let (mut batches, mut cur, mut cur_tok) = (Vec::<Vec<TranslatableBlock>>::new(), Vec::new(), 0usize);
    for blk in blocks {
        let bt = estimate_block_batch_tokens(&blk.text);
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
        let combined_tok: usize = prev.iter().chain(last.iter()).map(|b| estimate_block_batch_tokens(&b.text)).sum();
        if prev.len() + last.len() <= MAX_BLOCKS_PER_BATCH + 2 && combined_tok <= (MAX_TOKENS_PER_BATCH * 12) / 10 {
            let tail = batches.pop().unwrap();
            batches.last_mut().unwrap().extend(tail);
        }
    }
    batches
}

async fn persist_translated_blocks(
    db: &DbPool,
    write_lock: &AsyncMutex<()>,
    book_id: &str,
    spine_href: &str,
    target_lang: &str,
    profile_hash: &str,
    blocks: &[TranslatedBlockDto],
) -> Result<(), sqlx::Error> {
    if blocks.is_empty() { return Ok(()); }
    let _guard = write_lock.lock().await;
    let mut tx = db.begin().await?;
    let now = Utc::now();
    for b in blocks {
        sqlx::query(
            "DELETE FROM chapter_translations WHERE book_id = ? AND spine_href = ? AND target_lang = ? AND profile_hash = ? AND block_index = ? AND source_hash != ?",
        )
        .bind(book_id).bind(spine_href).bind(target_lang).bind(profile_hash).bind(b.block_index).bind(&b.source_hash)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO chapter_translations (id, book_id, spine_href, target_lang, profile_hash, block_index, source_hash, translated_text, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(book_id, spine_href, target_lang, profile_hash, block_index, source_hash)
             DO UPDATE SET translated_text = excluded.translated_text, created_at = excluded.created_at",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(book_id).bind(spine_href).bind(target_lang).bind(profile_hash)
        .bind(b.block_index).bind(&b.source_hash).bind(&b.translated_text).bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

async fn load_cached_blocks_map(
    db: &DbPool,
    book_id: &str,
    spine_href: &str,
    target_lang: &str,
    profile_hash: &str,
) -> AppResult<HashMap<i32, TranslatedBlockDto>> {
    let rows: Vec<TranslatedBlockDto> = sqlx::query_as(
        "SELECT block_index, source_hash, translated_text FROM chapter_translations
         WHERE book_id = ? AND spine_href = ? AND target_lang = ? AND profile_hash = ?
         ORDER BY block_index ASC, created_at ASC",
    )
    .bind(book_id).bind(spine_href).bind(target_lang).bind(profile_hash)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.block_index, r)).collect())
}

async fn load_book_glossary_entries(db: &DbPool, book_id: &str) -> AppResult<Vec<GlossaryPromptEntry>> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT source_term, target_term, note, status FROM book_glossaries WHERE book_id = ? AND status IN ('confirmed', 'locked')",
    )
    .bind(book_id)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(source_term, target_term, note, status)| GlossaryPromptEntry {
            source_term,
            target_term,
            note,
            locked: status == "locked",
        })
        .collect())
}

pub async fn load_active_translation_jobs_map(
    db: &DbPool,
    translation: &TranslationService,
    book_ids: &[String],
) -> AppResult<HashMap<String, BookTranslationProgressDto>> {
    if book_ids.is_empty() { return Ok(HashMap::new()); }
    let id_set: HashSet<&str> = book_ids.iter().map(String::as_str).collect();
    let rows: Vec<JobRow> = sqlx::query_as(&format!(
        "SELECT {JOB_COLS} FROM translation_jobs WHERE status IN ('queued', 'running', 'paused', 'completed_with_errors') ORDER BY updated_at DESC"
    ))
    .fetch_all(db)
    .await?;

    let mut map = HashMap::new();
    for r in rows {
        if !id_set.contains(r.book_id.as_str()) || map.contains_key(&r.book_id) { continue; }
        let live = translation.get_live_snapshot(&r.id);
        let (total_blocks, completed_blocks, current_chapter_href, current_chapter_title) = match &live {
            Some((p, _, _, _)) => (Some(p.total_blocks), Some(p.completed_blocks), p.current_chapter_href.clone(), p.current_chapter_title.clone()),
            None => (None, None, None, None),
        };
        let failed_blocks_count = live.as_ref().map_or(r.failed_blocks_count, |(_, _, _, f)| r.failed_blocks_count.max(*f));
        map.insert(
            r.book_id,
            BookTranslationProgressDto {
                id: r.id,
                status: r.status,
                total_chapters: r.total_chapters,
                completed_chapters: r.completed_chapters,
                failed_blocks_count,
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
    ranked.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| (b.term.contains(' ') as u8).cmp(&(a.term.contains(' ') as u8)))
            .then_with(|| a.term.cmp(&b.term))
    });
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

async fn load_epub_bytes(state: &AppState, sha256: &str) -> AppResult<Vec<u8>> {
    state
        .storage
        .get_bytes(BlobKind::Book, &epub_blob_key(sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))
}

async fn chapter_title_from_preflight(state: &AppState, book: &BookRow, target_lang: &str, spine_href: &str) -> String {
    state
        .translation
        .get_or_compute_preflight(book, target_lang)
        .await
        .ok()
        .and_then(|p| p.chapters.into_iter().find(|c| normalize_rel_href(&c.spine_href) == spine_href).map(|c| c.title))
        .unwrap_or_else(|| spine_href.to_string())
}

async fn load_chapter_cache_any(db: &DbPool, book_id: &str, spine_href: &str, global_cfg: Option<&ResolvedAiConfig>) -> AppResult<(String, Option<String>, Vec<TranslatedBlockDto>)> {
    if let Some(cfg) = global_cfg {
        let rows: Vec<TranslatedBlockDto> = sqlx::query_as(
            "SELECT block_index, source_hash, translated_text FROM chapter_translations
             WHERE book_id = ? AND spine_href = ? AND target_lang = ? AND profile_hash = ?
             ORDER BY block_index ASC, created_at ASC",
        )
        .bind(book_id).bind(spine_href).bind(&cfg.target_lang).bind(&cfg.profile_hash)
        .fetch_all(db)
        .await?;
        return Ok((cfg.target_lang.clone(), Some(cfg.profile_hash.clone()), rows));
    }
    let rows: Vec<(String, String, i32, String, String)> = sqlx::query_as(
        "SELECT target_lang, profile_hash, block_index, source_hash, translated_text FROM chapter_translations
         WHERE book_id = ? AND spine_href = ? ORDER BY block_index ASC, created_at ASC",
    )
    .bind(book_id).bind(spine_href)
    .fetch_all(db)
    .await?;
    let tl = rows.first().map_or_else(|| "zh-CN".into(), |r| r.0.clone());
    let ph = rows.first().map(|r| r.1.clone());
    let (mut seen, mut list) = (HashSet::new(), Vec::new());
    for (_, _, block_index, source_hash, translated_text) in rows {
        if seen.insert(block_index) {
            list.push(TranslatedBlockDto { block_index, source_hash, translated_text });
        }
    }
    Ok((tl, ph, list))
}

pub async fn get_chapter_translations(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterHrefQuery>,
) -> AppResult<Json<ChapterTranslationsResponse>> {
    let spine_href = normalize_rel_href(&query.href);
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("缺少章节参数 href".into()));
    }
    ensure_book_exists(&state.db, &book_id).await?;
    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let (target_lang, profile_hash, blocks) = load_chapter_cache_any(&state.db, &book_id, &spine_href, global_cfg.as_ref()).await?;
    let count = blocks.len();
    Ok(Json(ChapterTranslationsResponse {
        book_id,
        spine_href,
        target_lang,
        profile_hash,
        total_blocks: count,
        completed_blocks: count,
        complete: !blocks.is_empty(),
        blocks,
    }))
}

fn sse_error_event(e: &LlmError) -> Option<Event> {
    Event::default()
        .event("error")
        .json_data(serde_json::json!({
            "code": e.code(), "message": e.to_string(), "retryable": e.is_retryable(),
            "completed_blocks": 0, "total_blocks": 1
        }))
        .ok()
}

pub async fn lookup_selection_sse(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<LookupRequest>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let book = load_book(&state.db, &book_id).await?;
    let selected = req.selected_text.trim();
    if selected.is_empty() {
        return Err(AppError::BadRequest("选中文本不能为空".into()));
    }
    let cfg = resolve_effective_ai_config(&state.db, &state.config.secret_key, Some(&user.id))
        .await?
        .ok_or_else(|| AppError::BadRequest("AI_NOT_CONFIGURED: 尚未配置 AI 接口，请在设置或管理后台配置".into()))?;

    let is_sentence = selected.split_whitespace().count() > 4 || selected.chars().count() > 60;
    let kind = if is_sentence { "sentence" } else { "word_or_phrase" }.to_string();
    let llm_req = LookupLlmRequest {
        selected_text: selected.into(),
        sentence_context: req.sentence_context.trim().into(),
        book_title: req.book_title.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&book.title).into(),
        chapter_title: req.chapter_title.unwrap_or_default(),
        target_lang: req.target_lang.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&cfg.target_lang).into(),
        is_sentence,
    };

    let (llm, scheduler) = (Arc::clone(&state.llm), Arc::clone(&state.translation.scheduler));
    let stream = async_stream::stream! {
        let _permit = scheduler.acquire(Priority::Interactive).await;
        match llm.stream_lookup(&cfg, llm_req).await {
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
                if let Ok(ev) = Event::default().event("done").json_data(serde_json::json!({ "full_text": full_text, "kind": kind })) {
                    yield Ok(ev);
                }
            }
            Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

// ============================================================================
// Three-State Book Glossary CRUD & Admin Pre-Extraction
// ============================================================================

fn validate_glossary_status(status: &str) -> AppResult<&'static str> {
    match status.trim().to_ascii_lowercase().as_str() {
        "proposed" => Ok("proposed"),
        "confirmed" => Ok("confirmed"),
        "locked" => Ok("locked"),
        _ => Err(AppError::BadRequest("术语状态仅支持 proposed / confirmed / locked".into())),
    }
}

pub async fn list_glossary(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ListGlossaryQuery>,
) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let st = query.status.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(validate_glossary_status).transpose()?;
    let rows: Vec<GlossaryEntryDto> = sqlx::query_as(
        "SELECT id, book_id, source_term, target_term, note, status, updated_by, updated_at
         FROM book_glossaries WHERE book_id = ? AND (? IS NULL OR status = ?) ORDER BY source_term ASC",
    )
    .bind(&book_id).bind(st).bind(st)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_glossary_entry(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let (src, tgt) = (req.source_term.trim(), req.target_term.trim());
    if src.is_empty() || tgt.is_empty() {
        return Err(AppError::BadRequest("原词和译名均不能为空".into()));
    }
    let status = match req.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => validate_glossary_status(s)?,
        None => "confirmed",
    };
    let dup: Option<i64> = sqlx::query_scalar("SELECT 1 FROM book_glossaries WHERE book_id = ? AND source_term = ?")
        .bind(&book_id).bind(src)
        .fetch_optional(&state.db)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict("该书术语表中已存在该原词".into()));
    }
    let (id, note, now) = (Uuid::now_v7().to_string(), req.note.unwrap_or_default().trim().to_string(), Utc::now());
    sqlx::query(
        "INSERT INTO book_glossaries (id, book_id, source_term, target_term, note, status, updated_by, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id).bind(&book_id).bind(src).bind(tgt).bind(&note).bind(status).bind(&user.id).bind(now)
    .execute(&state.db)
    .await?;
    Ok(Json(GlossaryEntryDto {
        id, book_id, source_term: src.into(), target_term: tgt.into(), note, status: status.into(), updated_by: user.id, updated_at: now,
    }))
}

pub async fn update_glossary_entry(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((book_id, entry_id)): Path<(String, String)>,
    Json(req): Json<UpdateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    let mut item: GlossaryEntryDto = sqlx::query_as(
        "SELECT id, book_id, source_term, target_term, note, status, updated_by, updated_at FROM book_glossaries WHERE id = ? AND book_id = ?",
    )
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
    if let Some(st) = req.status { item.status = validate_glossary_status(&st)?.into(); }
    item.updated_by = user.id;
    item.updated_at = Utc::now();

    sqlx::query("UPDATE book_glossaries SET source_term = ?, target_term = ?, note = ?, status = ?, updated_by = ?, updated_at = ? WHERE id = ?")
        .bind(&item.source_term).bind(&item.target_term).bind(&item.note).bind(&item.status).bind(&item.updated_by).bind(item.updated_at).bind(&item.id)
        .execute(&state.db)
        .await?;
    Ok(Json(item))
}

pub async fn delete_glossary_entry(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path((book_id, entry_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let res = sqlx::query("DELETE FROM book_glossaries WHERE id = ? AND book_id = ?")
        .bind(&entry_id).bind(&book_id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("术语条目不存在".into()));
    }
    Ok(Json(OkResponse { ok: true }))
}

pub async fn extract_book_glossary(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    let book = load_book(&state.db, &book_id).await?;
    let cfg = require_global_ai(&state).await?;
    let epub_bytes = load_epub_bytes(&state, &book.sha256).await?;
    let preflight = state.translation.get_or_compute_preflight(&book, &cfg.target_lang).await?;

    let mut archive = EpubArchive::open(&epub_bytes).map_err(|e| AppError::internal(format!("分析书籍章节失败: {e}")))?;
    let chapter_blocks: Vec<Vec<TranslatableBlock>> = preflight
        .chapters
        .iter()
        .filter(|c| !c.auto_skip)
        .filter_map(|c| archive.read_chapter_blocks(&c.spine_href).ok().filter(|b| !b.is_empty()))
        .collect();

    let candidates = extract_proper_noun_candidates(&chapter_blocks);
    if !candidates.is_empty() {
        let permit = state.translation.scheduler.acquire(Priority::Interactive).await;
        let raw = state
            .llm
            .extract_glossary(&cfg, &book.title, &book.description, &candidates)
            .await
            .map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;
        drop(permit);

        let existing: Vec<String> = sqlx::query_scalar("SELECT source_term FROM book_glossaries WHERE book_id = ?")
            .bind(&book_id)
            .fetch_all(&state.db)
            .await?;
        let mut seen: HashSet<String> = existing.into_iter().map(|s| s.to_lowercase()).collect();
        let now = Utc::now();
        for term in parse_glossary_extraction_output(&raw) {
            if seen.insert(term.source_term.to_lowercase()) {
                let _ = sqlx::query(
                    "INSERT OR IGNORE INTO book_glossaries (id, book_id, source_term, target_term, note, status, updated_by, updated_at) VALUES (?, ?, ?, ?, ?, 'proposed', ?, ?)",
                )
                .bind(Uuid::now_v7().to_string()).bind(&book_id).bind(&term.source_term).bind(&term.target_term).bind(&term.note).bind(&admin.id).bind(now)
                .execute(&state.db)
                .await;
            }
        }
    }

    let rows: Vec<GlossaryEntryDto> = sqlx::query_as(
        "SELECT id, book_id, source_term, target_term, note, status, updated_by, updated_at FROM book_glossaries WHERE book_id = ? ORDER BY source_term ASC",
    )
    .bind(&book_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

// ============================================================================
// Admin Background Translation Job Creation & Lifecycle Controls
// ============================================================================

async fn build_job_dto(db: &DbPool, translation: &TranslationService, job: JobRow) -> AppResult<TranslationJobDto> {
    let book_title: String = sqlx::query_scalar("SELECT title FROM books WHERE id = ?")
        .bind(&job.book_id)
        .fetch_optional(db)
        .await?
        .unwrap_or_else(|| "未知书籍".into());
    let skipped_chapters: Vec<String> = serde_json::from_str(&job.skipped_chapters_json).unwrap_or_default();
    let (live, in_tok, out_tok, failed) = match translation.get_live_snapshot(&job.id) {
        Some((p, i, o, f)) => (Some(p), job.actual_input_tokens.max(i), job.actual_output_tokens.max(o), job.failed_blocks_count.max(f)),
        None => (None, job.actual_input_tokens, job.actual_output_tokens, job.failed_blocks_count),
    };
    Ok(TranslationJobDto {
        id: job.id,
        book_id: job.book_id,
        book_title,
        requested_by: job.requested_by,
        target_lang: job.target_lang,
        profile_hash: job.profile_hash,
        status: job.status,
        total_chapters: job.total_chapters,
        completed_chapters: job.completed_chapters,
        skipped_chapters,
        failed_blocks_count: failed,
        estimated_tokens: job.estimated_tokens,
        actual_input_tokens: in_tok,
        actual_output_tokens: out_tok,
        pause_reason: job.pause_reason,
        error_message: job.error_message,
        created_at: job.created_at,
        updated_at: job.updated_at,
        live,
    })
}

pub async fn create_translation_job(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Json(req): Json<CreateTranslationJobRequest>,
) -> AppResult<Json<TranslationJobDto>> {
    let book = load_book(&state.db, &req.book_id).await?;
    let cfg = require_global_ai(&state).await?;
    let target_lang = req.target_lang.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&cfg.target_lang).to_string();
    let profile_hash = compute_profile_hash(&target_lang, &cfg.translate_model, cfg.prompt_version);

    let active: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM translation_jobs WHERE book_id = ? AND profile_hash = ? AND status IN ('queued', 'running', 'paused') LIMIT 1",
    )
    .bind(&book.id).bind(&profile_hash)
    .fetch_optional(&state.db)
    .await?;
    if active.is_some() {
        return Err(AppError::Conflict("该书籍已有进行中或已暂停的后台翻译任务，请直接恢复或取消原任务".into()));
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
        _ => req.skipped_chapters.unwrap_or_else(|| preflight.chapters.iter().filter(|c| c.auto_skip).map(|c| c.spine_href.clone()).collect()),
    };
    let skipped_set: HashSet<&str> = skipped_chapters.iter().map(String::as_str).collect();
    let target_hrefs: Vec<String> = preflight
        .chapters
        .iter()
        .filter(|c| c.block_count > 0 && !skipped_set.contains(c.spine_href.as_str()))
        .map(|c| c.spine_href.clone())
        .collect();
    if target_hrefs.is_empty() {
        return Err(AppError::BadRequest("没有需要翻译的正文章节".into()));
    }

    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    let skipped_json = serde_json::to_string(&skipped_chapters).unwrap_or_else(|_| "[]".into());
    let estimated_tokens = ((preflight.estimated_tokens_min + preflight.estimated_tokens_max) / 2) as i32;

    {
        let _guard = state.translation.write_lock.lock().await;
        sqlx::query("DELETE FROM translation_jobs WHERE book_id = ? AND status IN ('completed', 'completed_with_errors', 'cancelled')")
            .bind(&book.id)
            .execute(&state.db)
            .await?;

        if req.force_retranslate {
            {
                let mut rt = state.translation.rt.lock().unwrap();
                for href in &target_hrefs {
                    rt.failed_block_reasons.remove(&(book.id.clone(), href.clone()));
                }
            }
            for href in &target_hrefs {
                sqlx::query("DELETE FROM chapter_translations WHERE book_id = ? AND spine_href = ? AND target_lang = ? AND profile_hash = ?")
                    .bind(&book.id).bind(href).bind(&target_lang).bind(&profile_hash)
                    .execute(&state.db)
                    .await?;
            }
        }

        sqlx::query(
            "INSERT INTO translation_jobs (id, book_id, requested_by, target_lang, profile_hash, status, total_chapters, completed_chapters, skipped_chapters_json, failed_blocks_count, estimated_tokens, actual_input_tokens, actual_output_tokens, pause_reason, error_message, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, 'queued', ?, 0, ?, 0, ?, 0, 0, NULL, NULL, ?, ?)",
        )
        .bind(&id).bind(&book.id).bind(&admin.id).bind(&target_lang).bind(&profile_hash)
        .bind(target_hrefs.len() as i32).bind(&skipped_json).bind(estimated_tokens).bind(now).bind(now)
        .execute(&state.db)
        .await?;
    }

    state.translation.ensure_worker_started();
    state.translation.wake_worker();

    let created: JobRow = sqlx::query_as(&format!("SELECT {JOB_COLS} FROM translation_jobs WHERE id = ?"))
        .bind(&id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(build_job_dto(&state.db, &state.translation, created).await?))
}

async fn transition_job(
    state: &AppState,
    id: &str,
    allowed_from: &[&str],
    invalid_msg: &str,
    next_status: &str,
    pause_reason: Option<&str>,
    stop_active: bool,
    reset_failed: bool,
    wake: bool,
) -> AppResult<Json<TranslationJobDto>> {
    let updated: JobRow = {
        let _guard = state.translation.write_lock.lock().await;
        let job: JobRow = sqlx::query_as(&format!("SELECT {JOB_COLS} FROM translation_jobs WHERE id = ?"))
            .bind(id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| AppError::NotFound("翻译任务不存在".into()))?;
        if !allowed_from.contains(&job.status.as_str()) {
            return Err(AppError::BadRequest(invalid_msg.replace("{status}", &job.status)));
        }
        if stop_active {
            state.translation.signal_job_stop(id);
            state.translation.finish_live_job(id, next_status == "cancelled");
        }
        let next_failed = if reset_failed { 0 } else { job.failed_blocks_count };
        let clear_err = next_status == "queued";
        sqlx::query(
            "UPDATE translation_jobs SET status = ?, pause_reason = ?, error_message = CASE WHEN ? THEN NULL ELSE error_message END, failed_blocks_count = ?, updated_at = ? WHERE id = ?",
        )
        .bind(next_status).bind(pause_reason).bind(clear_err).bind(next_failed).bind(Utc::now()).bind(id)
        .execute(&state.db)
        .await?;
        sqlx::query_as(&format!("SELECT {JOB_COLS} FROM translation_jobs WHERE id = ?"))
            .bind(id)
            .fetch_one(&state.db)
            .await?
    };
    if wake {
        state.translation.ensure_worker_started();
        state.translation.wake_worker();
    }
    Ok(Json(build_job_dto(&state.db, &state.translation, updated).await?))
}

pub async fn pause_translation_job(State(s): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<TranslationJobDto>> {
    transition_job(&s, &id, &["queued", "running"], "当前状态（{status}）无法暂停", "paused", Some("管理员手动暂停"), true, false, false).await
}

pub async fn resume_translation_job(State(s): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<TranslationJobDto>> {
    transition_job(&s, &id, &["paused"], "当前状态（{status}）无需恢复", "queued", None, false, false, true).await
}

pub async fn cancel_translation_job(State(s): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<TranslationJobDto>> {
    transition_job(&s, &id, &["queued", "running", "paused", "completed_with_errors"], "任务已结束，无需取消", "cancelled", Some("管理员已取消"), true, false, false).await
}

pub async fn retry_failed_translation_job(State(s): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<TranslationJobDto>> {
    transition_job(&s, &id, &["completed_with_errors", "paused"], "仅支持对 completed_with_errors 或 paused 状态任务重试失败块（当前：{status}）", "queued", None, false, true, true).await
}

// ============================================================================
// Book-Centric Admin Translation Workbench, Proofing & Contextual Block Retry
// ============================================================================

pub async fn get_book_translation_workbench(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<AdminBookWorkbenchDto>> {
    let book = load_book(&state.db, &book_id).await?;
    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let target_lang = global_cfg.as_ref().map_or_else(|| "zh-CN".into(), |c| c.target_lang.clone());
    let preflight = state.translation.get_or_compute_preflight(&book, &target_lang).await?;

    let triples: Vec<(String, i32, String)> = match &global_cfg {
        Some(cfg) => {
            sqlx::query_as("SELECT spine_href, block_index, source_hash FROM chapter_translations WHERE book_id = ? AND target_lang = ? AND profile_hash = ?")
                .bind(&book.id).bind(&cfg.target_lang).bind(&cfg.profile_hash)
                .fetch_all(&state.db)
                .await?
        }
        None => {
            sqlx::query_as("SELECT spine_href, block_index, source_hash FROM chapter_translations WHERE book_id = ?")
                .bind(&book.id)
                .fetch_all(&state.db)
                .await?
        }
    };
    let mut cached_by_href: HashMap<String, HashMap<i32, HashSet<String>>> = HashMap::new();
    for (h, idx, sh) in triples {
        cached_by_href.entry(h).or_default().entry(idx).or_default().insert(sh);
    }

    let g_statuses: Vec<String> = sqlx::query_scalar("SELECT status FROM book_glossaries WHERE book_id = ?")
        .bind(&book.id)
        .fetch_all(&state.db)
        .await?;
    let mut glossary_counts = GlossaryCountsDto { total: g_statuses.len() as i32, locked: 0, confirmed: 0, proposed: 0 };
    for st in g_statuses {
        match st.as_str() { "locked" => glossary_counts.locked += 1, "confirmed" => glossary_counts.confirmed += 1, _ => glossary_counts.proposed += 1 }
    }

    let latest: Option<JobRow> = sqlx::query_as(&format!(
        "SELECT {JOB_COLS} FROM translation_jobs WHERE book_id = ? ORDER BY updated_at DESC LIMIT 1"
    ))
    .bind(&book.id)
    .fetch_optional(&state.db)
    .await?;
    let active_job = match latest {
        Some(j) => Some(build_job_dto(&state.db, &state.translation, j).await?),
        None => None,
    };
    let running_href = active_job.as_ref().filter(|j| j.status == "running").and_then(|j| j.live.as_ref()).and_then(|l| l.current_chapter_href.clone());

    let (mut chapters, mut total_body_chapters, mut completed_chapters, mut total_blocks, mut completed_blocks, mut failed_blocks_count) =
        (Vec::with_capacity(preflight.chapters.len()), 0, 0, 0, 0, 0);

    let (active_batches, failed_reasons) = {
        let rt = state.translation.rt.lock().unwrap();
        (rt.active_batch_blocks.clone(), rt.failed_block_reasons.clone())
    };

    for ch in &preflight.chapters {
        if ch.auto_skip || ch.block_count == 0 {
            chapters.push(AdminWorkbenchChapterDto {
                spine_href: ch.spine_href.clone(), title: ch.title.clone(), auto_skip: true, skip_reason: ch.skip_reason.clone(),
                status: "skip".into(), total_blocks: 0, completed_blocks: 0, batching_blocks: 0, failed_blocks: 0, block_states: Vec::new(),
            });
            continue;
        }
        let key = (book.id.clone(), ch.spine_href.clone());
        let cached_map = cached_by_href.get(&ch.spine_href);
        let batching = active_batches.get(&key);
        let failed = failed_reasons.get(&key);

        let (mut states, mut done, mut bat, mut fail) = (Vec::with_capacity(ch.block_count), 0, 0, 0);
        for idx in 0..(ch.block_count as i32) {
            let expected = ch.block_hashes.get(idx as usize).map(String::as_str);
            let is_cached = cached_map.and_then(|m| m.get(&idx)).is_some_and(|hs| expected.map_or(!hs.is_empty(), |e| hs.contains(e)));
            if is_cached { states.push(1); done += 1; }
            else if batching.is_some_and(|s| s.contains(&idx)) { states.push(2); bat += 1; }
            else if failed.is_some_and(|m| m.contains_key(&idx)) { states.push(3); fail += 1; }
            else { states.push(0); }
        }

        let ch_total = ch.block_count as i32;
        let is_running = bat > 0 || running_href.as_deref() == Some(ch.spine_href.as_str());
        let ch_status = if is_running { "running" } else if done >= ch_total && fail == 0 { "completed" } else if done > 0 || fail > 0 { "partial" } else { "untranslated" };
        total_body_chapters += 1;
        if ch_status == "completed" { completed_chapters += 1; }
        total_blocks += ch_total;
        completed_blocks += done;
        failed_blocks_count += fail;

        chapters.push(AdminWorkbenchChapterDto {
            spine_href: ch.spine_href.clone(), title: ch.title.clone(), auto_skip: false, skip_reason: None,
            status: ch_status.into(), total_blocks: ch_total, completed_blocks: done, batching_blocks: bat, failed_blocks: fail, block_states: states,
        });
    }

    let book_status = match active_job.as_ref().map(|j| j.status.as_str()) {
        Some("running" | "queued") => "running",
        Some("paused") => "paused",
        _ if total_body_chapters > 0 && completed_chapters >= total_body_chapters && failed_blocks_count == 0 => "ready",
        _ if completed_blocks > 0 || failed_blocks_count > 0 => "partial",
        _ => "untranslated",
    };
    let (in_tok, out_tok, bpm, eta) = match &active_job {
        Some(j) => (j.actual_input_tokens, j.actual_output_tokens, j.live.as_ref().map_or(0.0, |l| l.blocks_per_minute), j.live.as_ref().and_then(|l| l.eta_seconds)),
        None => (0, 0, 0.0, None),
    };

    Ok(Json(AdminBookWorkbenchDto {
        book_id: book.id, title: book.title, authors: book.authors, language: book.language, description: book.description,
        detected_language_label: preflight.detected_language_label, same_language: preflight.same_language,
        ai_configured: global_cfg.is_some(), target_lang,
        translate_model: global_cfg.as_ref().map(|c| c.translate_model.clone()),
        system_prompt: global_cfg.and_then(|c| c.system_prompt),
        batch_size: MAX_BLOCKS_PER_BATCH as i32,
        estimated_tokens: ((preflight.estimated_tokens_min + preflight.estimated_tokens_max) / 2) as i32,
        status: book_status.into(), active_job, glossary_counts,
        total_body_chapters, completed_chapters, total_blocks, completed_blocks, failed_blocks_count,
        actual_input_tokens: in_tok, actual_output_tokens: out_tok, blocks_per_minute: bpm, eta_seconds: eta, chapters,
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
    let epub_bytes = load_epub_bytes(&state, &book.sha256).await?;
    let source_blocks = extract_chapter_blocks(&epub_bytes, &spine_href)
        .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))?;
    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let target_lang = global_cfg.as_ref().map_or("zh-CN", |c| c.target_lang.as_str());
    let title = chapter_title_from_preflight(&state, &book, target_lang, &spine_href).await;
    let (_, _, cached_list) = load_chapter_cache_any(&state.db, &book.id, &spine_href, global_cfg.as_ref()).await?;
    let cached_map: HashMap<i32, TranslatedBlockDto> = cached_list.into_iter().map(|b| (b.block_index, b)).collect();

    let key = (book.id.clone(), spine_href.clone());
    let (batching, failed) = {
        let rt = state.translation.rt.lock().unwrap();
        (rt.active_batch_blocks.get(&key).cloned().unwrap_or_default(), rt.failed_block_reasons.get(&key).cloned().unwrap_or_default())
    };

    let (mut paragraphs, mut done, mut bat, mut fail) = (Vec::with_capacity(source_blocks.len()), 0, 0, 0);
    for sb in source_blocks {
        let (status, translated, error_reason) = if let Some(c) = cached_map.get(&sb.block_index).filter(|c| c.source_hash == sb.source_hash) {
            done += 1;
            ("translated", Some(c.translated_text.clone()), None)
        } else if batching.contains(&sb.block_index) {
            bat += 1;
            ("batching", None, None)
        } else if let Some(reason) = failed.get(&sb.block_index) {
            fail += 1;
            ("failed", None, Some(reason.clone()))
        } else {
            ("pending", None, None)
        };
        paragraphs.push(AdminProofParagraphDto { block_index: sb.block_index, source: sb.text, translated, status: status.into(), error_reason });
    }

    Ok(Json(AdminChapterProofDto {
        book_id: book.id, spine_href, title, total_blocks: paragraphs.len() as i32,
        completed_blocks: done, batching_blocks: bat, failed_blocks: fail, paragraphs,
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
    let epub_bytes = load_epub_bytes(&state, &book.sha256).await?;
    let source_blocks = extract_chapter_blocks(&epub_bytes, &spine_href)
        .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))?;
    let target = source_blocks.iter().find(|b| b.block_index == req.block_index).ok_or_else(|| AppError::NotFound("段落不存在".into()))?;
    let chapter_title = chapter_title_from_preflight(&state, &book, &cfg.target_lang, &spine_href).await;

    let cached = load_cached_blocks_map(&state.db, &book.id, &spine_href, &cfg.target_lang, &cfg.profile_hash).await?;
    let translated_by_idx: HashMap<i32, String> = cached.into_iter().map(|(k, v)| (k, v.translated_text)).collect();
    let glossary = load_book_glossary_entries(&state.db, &book.id).await?;
    let (ch_ref, truncated) = build_chapter_reference(&source_blocks);
    let ctx = build_batch_context(&source_blocks, &translated_by_idx, target.block_index, target.block_index, &book.title, &book.description, &chapter_title, ch_ref, truncated);

    let permit = state.translation.scheduler.acquire(Priority::Interactive).await;
    let outcome = translate_batch_with_bisection(&state.llm, &cfg, std::slice::from_ref(target), &glossary, &ctx, &state.translation.bisection_opts)
        .await
        .map_err(|e| AppError::BadRequest(format!("重试翻译失败: {e}")))?;
    drop(permit);

    let key = (book.id.clone(), spine_href.clone());
    if let Some(text) = outcome.translated.get(&target.block_index) {
        let dto = TranslatedBlockDto { block_index: target.block_index, source_hash: target.source_hash.clone(), translated_text: text.clone() };
        persist_translated_blocks(&state.db, &state.translation.write_lock, &book.id, &spine_href, &cfg.target_lang, &cfg.profile_hash, &[dto])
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
