//! Bilingual translation orchestration:
//! - Admin-only book & chapter translation scheduling (`Background` queue + AIMD throttling)
//! - Interactive priority reserved for user contextual word/sentence lookup (`POST /api/v1/books/{id}/lookup`)
//! - Shared `InFlightRegistry` deduplication (zero duplicate LLM calls)
//! - Short write-only transactions serialized via single-writer lock (SQLite WAL & PG safe)
//! - Read-only chapter cache (`GET /api/v1/books/{id}/chapters/translations?href=...`) for all members
//! - Admin-only SSE single-chapter translate (`POST /api/v1/admin/books/{id}/chapters/translate`)
//! - 3-state book glossary CRUD (`proposed` / `confirmed` / `locked`) & 2-stage candidate pre-extraction
//! - Admin background whole-book translation job queue (`pause`, `resume`, `cancel`, `retry-failed`, `force_retranslate`)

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
use sea_orm::sea_query::OnConflict;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Set, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, oneshot, Mutex as AsyncMutex, Notify};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::entities::{book_glossaries, books, chapter_translations, translation_jobs};
use crate::epub::{
    extract_chapter_blocks, inspect_epub, preflight_translation, TranslatableBlock,
    TranslationPreflight,
};
use crate::error::{AppError, AppResult};
use crate::llm::{
    parse_glossary_extraction_output, resolve_effective_ai_config, resolve_global_ai_config,
    translate_batch_with_bisection, BatchContext, BisectionOptions, GlossaryCandidate,
    GlossaryExtractRequest, GlossaryPromptEntry, LlmAdapter, LlmError, LookupLlmRequest,
    ReadonlyContextPair, ResolvedAiConfig, TranslateInputBlock,
};
use crate::state::AppState;
use crate::storage::{BlobKind, BlobStore};

const MAX_BLOCKS_PER_BATCH: usize = 24;
const MAX_TOKENS_PER_BATCH: usize = 1600;
const BLOCK_MARKUP_OVERHEAD_TOKENS: usize = 8;
const MAX_CHAPTER_REF_TOKENS: usize = 9000;
const SLIDING_WINDOW_BLOCKS: usize = 5;
const MAX_FINISHED_LIVE_JOBS: usize = 20;
const MAX_PREVIEW_PAIRS: usize = 4;
const MAX_PREVIEW_CHARS: usize = 240;

// ============================================================================
// OpenAPI DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TranslatedBlockDto {
    pub block_index: i32,
    pub source_hash: String,
    pub translated_text: String,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ChapterTranslationsQuery {
    pub href: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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

#[derive(Debug, Deserialize, ToSchema)]
pub struct TranslateChapterRequest {
    pub spine_href: String,
    #[serde(default)]
    pub force_retranslate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseCachedBlocksEvent {
    pub spine_href: String,
    pub total_blocks: usize,
    pub blocks: Vec<TranslatedBlockDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseBatchTranslatedEvent {
    pub spine_href: String,
    pub total_blocks: usize,
    pub completed_blocks: usize,
    pub blocks: Vec<TranslatedBlockDto>,
    pub failed_blocks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseChapterDoneEvent {
    pub spine_href: String,
    pub total_blocks: usize,
    pub completed_blocks: usize,
    pub failed_blocks: usize,
    pub from_cache_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseErrorEvent {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub completed_blocks: usize,
    pub total_blocks: usize,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LookupRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub book_title: Option<String>,
    pub chapter_title: Option<String>,
    pub target_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseLookupDeltaEvent {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SseLookupDoneEvent {
    pub full_text: String,
    pub kind: String, // "word_or_phrase" | "sentence"
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GlossaryEntryDto {
    pub id: String,
    pub book_id: String,
    pub source_term: String,
    pub target_term: String,
    pub note: String,
    pub status: String, // "proposed" | "confirmed" | "locked"
    pub updated_by: String,
    pub updated_at: DateTime<Utc>,
}

impl From<book_glossaries::Model> for GlossaryEntryDto {
    fn from(m: book_glossaries::Model) -> Self {
        Self {
            id: m.id,
            book_id: m.book_id,
            source_term: m.source_term,
            target_term: m.target_term,
            note: m.note,
            status: m.status,
            updated_by: m.updated_by,
            updated_at: m.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ListGlossaryQuery {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateGlossaryRequest {
    pub source_term: String,
    pub target_term: String,
    pub note: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateGlossaryRequest {
    pub source_term: Option<String>,
    pub target_term: Option<String>,
    pub note: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TranslationJobChapterProgressDto {
    pub spine_href: String,
    pub title: String,
    pub status: String, // "completed" | "running" | "queued" | "completed_with_errors"
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub failed_blocks: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TranslationPreviewPairDto {
    pub block_index: i32,
    pub source: String,
    pub translated: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct JobLiveProgressDto {
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub current_chapter_href: Option<String>,
    pub current_chapter_title: Option<String>,
    pub current_chapter_total_blocks: i32,
    pub current_chapter_completed_blocks: i32,
    pub blocks_per_minute: f32,
    pub eta_seconds: Option<i32>,
    pub activity_note: Option<String>,
    pub recent_previews: Vec<TranslationPreviewPairDto>,
    pub chapters: Vec<TranslationJobChapterProgressDto>,
    pub last_activity_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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

#[derive(Debug, Deserialize, IntoParams)]
pub struct ListTranslationJobsQuery {
    pub book_id: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateTranslationJobRequest {
    pub book_id: String,
    pub skipped_chapters: Option<Vec<String>>,
    /// Explicit chapters to translate (overrides `skipped_chapters` when non-empty).
    #[serde(default)]
    pub target_chapters: Option<Vec<String>>,
    pub target_lang: Option<String>,
    #[serde(default)]
    pub allow_same_language: bool,
    #[serde(default)]
    pub force_retranslate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GlossaryCountsDto {
    pub total: i32,
    pub locked: i32,
    pub confirmed: i32,
    pub proposed: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminWorkbenchChapterDto {
    pub spine_href: String,
    pub title: String,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    pub status: String, // "completed" | "running" | "partial" | "untranslated" | "skip"
    pub total_blocks: i32,
    pub completed_blocks: i32,
    pub batching_blocks: i32,
    pub failed_blocks: i32,
    /// Per-block positional status: 0=pending, 1=translated, 2=batching, 3=failed.
    pub block_states: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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
    pub status: String, // "untranslated" | "running" | "paused" | "partial" | "ready"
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

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminProofParagraphDto {
    pub block_index: i32,
    pub source: String,
    pub translated: Option<String>,
    pub status: String, // "translated" | "batching" | "pending" | "failed"
    pub error_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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

#[derive(Debug, Deserialize, ToSchema)]
pub struct RetryBlockRequest {
    pub spine_href: String,
    pub block_index: i32,
}

// ============================================================================
// Scheduler (Interactive Lookup/Extract Preempts Background Book Jobs + AIMD)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Background = 0,
    Interactive = 1,
}

struct SchedulerInner {
    max_concurrency: usize,
    effective_limit: usize,
    in_use: usize,
    consecutive_ok: usize,
    interactive_waiters: VecDeque<oneshot::Sender<()>>,
    background_waiters: VecDeque<oneshot::Sender<()>>,
}

pub struct PriorityScheduler {
    inner: Mutex<SchedulerInner>,
}

pub struct SchedulerPermit {
    scheduler: Arc<PriorityScheduler>,
}

impl Drop for SchedulerPermit {
    fn drop(&mut self) {
        self.scheduler.release_slot();
    }
}

impl PriorityScheduler {
    pub fn new(max_concurrency: usize) -> Arc<Self> {
        let cap = max_concurrency.max(1);
        Arc::new(Self {
            inner: Mutex::new(SchedulerInner {
                max_concurrency: cap,
                effective_limit: cap,
                in_use: 0,
                consecutive_ok: 0,
                interactive_waiters: VecDeque::new(),
                background_waiters: VecDeque::new(),
            }),
        })
    }

    pub async fn acquire(self: &Arc<Self>, priority: Priority) -> SchedulerPermit {
        let rx = {
            let mut g = self.inner.lock().unwrap();
            let can_take = g.in_use < g.effective_limit
                && (priority == Priority::Interactive || g.interactive_waiters.is_empty());
            if can_take {
                g.in_use += 1;
                None
            } else {
                let (tx, rx) = oneshot::channel();
                match priority {
                    Priority::Interactive => g.interactive_waiters.push_back(tx),
                    Priority::Background => g.background_waiters.push_back(tx),
                }
                Some(rx)
            }
        };

        if let Some(rx) = rx {
            let _ = rx.await;
        }

        SchedulerPermit {
            scheduler: Arc::clone(self),
        }
    }

    fn release_slot(&self) {
        let mut g = self.inner.lock().unwrap();
        // If effective_limit shrank due to AIMD 429 throttle, drop excess slot first
        if g.in_use > g.effective_limit {
            g.in_use = g.in_use.saturating_sub(1);
            return;
        }
        // Always serve waiting Interactive callers before ANY Background caller
        while let Some(tx) = g.interactive_waiters.pop_front() {
            if tx.send(()).is_ok() {
                return;
            }
        }
        while let Some(tx) = g.background_waiters.pop_front() {
            if tx.send(()).is_ok() {
                return;
            }
        }
        g.in_use = g.in_use.saturating_sub(1);
    }

    /// AIMD multiplicative decrease on 429 rate limit.
    pub fn record_rate_limit(&self) {
        let mut g = self.inner.lock().unwrap();
        g.consecutive_ok = 0;
        g.effective_limit = (g.effective_limit / 2).max(1);
    }

    /// AIMD additive recovery after sustained successes.
    pub fn record_success(&self) {
        let mut g = self.inner.lock().unwrap();
        g.consecutive_ok += 1;
        if g.consecutive_ok >= 4 && g.effective_limit < g.max_concurrency {
            g.effective_limit += 1;
            g.consecutive_ok = 0;
            // Wake one waiting caller if a new slot opened up
            if g.in_use < g.effective_limit {
                while let Some(tx) = g.interactive_waiters.pop_front() {
                    if tx.send(()).is_ok() {
                        g.in_use += 1;
                        return;
                    }
                }
                while let Some(tx) = g.background_waiters.pop_front() {
                    if tx.send(()).is_ok() {
                        g.in_use += 1;
                        return;
                    }
                }
            }
        }
    }
}

// ============================================================================
// In-Flight Chapter Deduplication Registry
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FlightKey {
    book_id: String,
    spine_href: String,
    target_lang: String,
    profile_hash: String,
}

#[derive(Debug, Clone)]
enum InFlightEvent {
    Batch {
        blocks: Vec<TranslatedBlockDto>,
        completed_blocks: usize,
        failed_blocks: usize,
    },
    Done {
        completed_blocks: usize,
        failed_blocks: usize,
    },
    Error(SseErrorEvent),
}

struct InFlightSnapshot {
    produced_blocks: Vec<TranslatedBlockDto>,
    completed_blocks: usize,
    failed_blocks: usize,
    finished: Option<Result<(), SseErrorEvent>>,
}

struct InFlightChapter {
    spine_href: String,
    total_blocks: usize,
    tx: broadcast::Sender<InFlightEvent>,
    snapshot: Mutex<InFlightSnapshot>,
}

impl InFlightChapter {
    fn new(spine_href: String, total_blocks: usize, initial_completed: usize) -> Arc<Self> {
        let (tx, _) = broadcast::channel(128);
        Arc::new(Self {
            spine_href,
            total_blocks,
            tx,
            snapshot: Mutex::new(InFlightSnapshot {
                produced_blocks: Vec::new(),
                completed_blocks: initial_completed,
                failed_blocks: 0,
                finished: None,
            }),
        })
    }

    fn subscribe_with_snapshot(
        &self,
    ) -> (
        Vec<TranslatedBlockDto>,
        usize,
        usize,
        Option<Result<(), SseErrorEvent>>,
        broadcast::Receiver<InFlightEvent>,
    ) {
        let g = self.snapshot.lock().unwrap();
        let rx = self.tx.subscribe();
        (
            g.produced_blocks.clone(),
            g.completed_blocks,
            g.failed_blocks,
            g.finished.clone(),
            rx,
        )
    }

    fn publish_batch(
        &self,
        blocks: Vec<TranslatedBlockDto>,
        completed_blocks: usize,
        failed_blocks: usize,
    ) {
        let mut g = self.snapshot.lock().unwrap();
        g.produced_blocks.extend(blocks.clone());
        g.completed_blocks = completed_blocks;
        g.failed_blocks = failed_blocks;
        let _ = self.tx.send(InFlightEvent::Batch {
            blocks,
            completed_blocks,
            failed_blocks,
        });
    }

    fn publish_done(&self, completed_blocks: usize, failed_blocks: usize) {
        let mut g = self.snapshot.lock().unwrap();
        g.completed_blocks = completed_blocks;
        g.failed_blocks = failed_blocks;
        g.finished = Some(Ok(()));
        let _ = self.tx.send(InFlightEvent::Done {
            completed_blocks,
            failed_blocks,
        });
    }

    fn publish_error(&self, err: SseErrorEvent) {
        let mut g = self.snapshot.lock().unwrap();
        g.completed_blocks = err.completed_blocks;
        g.finished = Some(Err(err.clone()));
        let _ = self.tx.send(InFlightEvent::Error(err));
    }
}

#[derive(Debug, Clone)]
struct JobLiveState {
    started_at: Instant,
    finished: bool,
    newly_translated_blocks: i32,
    actual_input_tokens: i32,
    actual_output_tokens: i32,
    failed_blocks_count: i32,
    progress: JobLiveProgressDto,
}

fn truncate_preview(s: &str) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(MAX_PREVIEW_CHARS - 1).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn recompute_live_rate_and_eta(st: &mut JobLiveState) {
    if st.newly_translated_blocks <= 0 {
        st.progress.blocks_per_minute = 0.0;
        st.progress.eta_seconds = None;
        return;
    }
    let elapsed_secs = st.started_at.elapsed().as_secs_f32().max(0.5);
    let bpm = (st.newly_translated_blocks as f32 / elapsed_secs) * 60.0;
    st.progress.blocks_per_minute = (bpm * 10.0).round() / 10.0;
    if st.finished {
        st.progress.eta_seconds = None;
    } else {
        let remaining = (st.progress.total_blocks - st.progress.completed_blocks).max(0);
        if remaining == 0 {
            st.progress.eta_seconds = Some(0);
        } else if bpm > 0.01 {
            st.progress.eta_seconds = Some(((remaining as f32 / bpm) * 60.0).ceil() as i32);
        } else {
            st.progress.eta_seconds = None;
        }
    }
}

fn prune_finished_live_jobs(map: &mut HashMap<String, JobLiveState>) {
    let mut finished_ids: Vec<(String, DateTime<Utc>)> = map
        .iter()
        .filter(|(_, v)| v.finished)
        .map(|(k, v)| (k.clone(), v.progress.last_activity_at))
        .collect();
    if finished_ids.len() <= MAX_FINISHED_LIVE_JOBS {
        return;
    }
    finished_ids.sort_by_key(|(_, ts)| *ts);
    let excess = finished_ids.len() - MAX_FINISHED_LIVE_JOBS;
    for (id, _) in finished_ids.into_iter().take(excess) {
        map.remove(&id);
    }
}

// ============================================================================
// TranslationService (Shared in AppState)
// ============================================================================

pub struct TranslationService {
    db: DatabaseConnection,
    storage: Arc<dyn BlobStore>,
    llm: Arc<dyn LlmAdapter>,
    secret_key: [u8; 32],
    pub scheduler: Arc<PriorityScheduler>,
    bisection_opts: BisectionOptions,
    write_lock: Arc<AsyncMutex<()>>,
    in_flight: Arc<Mutex<HashMap<FlightKey, Arc<InFlightChapter>>>>,
    live_jobs: Arc<Mutex<HashMap<String, JobLiveState>>>,
    /// Currently in-flight block indices per `(book_id, spine_href)`.
    active_batch_blocks: Arc<Mutex<HashMap<(String, String), HashSet<i32>>>>,
    /// Last recorded failure reasons per `(book_id, spine_href) -> block_index -> reason`.
    failed_block_reasons: Arc<Mutex<HashMap<(String, String), HashMap<i32, String>>>>,
    /// Cached immutable EPUB preflight keyed by `(book_sha256, target_lang)`.
    preflight_cache: Arc<Mutex<HashMap<(String, String), TranslationPreflight>>>,
    job_notify: Arc<Notify>,
    active_job_cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    worker_started: AtomicBool,
}

#[derive(Debug, Default)]
struct ChapterRunStats {
    failed_blocks: usize,
    input_tokens: u32,
    output_tokens: u32,
}

impl TranslationService {
    pub fn new(
        db: DatabaseConnection,
        storage: Arc<dyn BlobStore>,
        llm: Arc<dyn LlmAdapter>,
        secret_key: [u8; 32],
    ) -> Arc<Self> {
        Self::with_options(db, storage, llm, secret_key, 2, BisectionOptions::default())
    }

    pub fn with_options(
        db: DatabaseConnection,
        storage: Arc<dyn BlobStore>,
        llm: Arc<dyn LlmAdapter>,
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
            bisection_opts,
            write_lock: Arc::new(AsyncMutex::new(())),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            live_jobs: Arc::new(Mutex::new(HashMap::new())),
            active_batch_blocks: Arc::new(Mutex::new(HashMap::new())),
            failed_block_reasons: Arc::new(Mutex::new(HashMap::new())),
            preflight_cache: Arc::new(Mutex::new(HashMap::new())),
            job_notify: Arc::new(Notify::new()),
            active_job_cancels: Arc::new(Mutex::new(HashMap::new())),
            worker_started: AtomicBool::new(false),
        })
    }

    fn set_active_batch_blocks(&self, book_id: &str, spine_href: &str, indices: HashSet<i32>) {
        let mut map = self.active_batch_blocks.lock().unwrap();
        let key = (book_id.to_string(), spine_href.to_string());
        if indices.is_empty() {
            map.remove(&key);
        } else {
            map.insert(key, indices);
        }
    }

    fn get_active_batch_blocks(&self, book_id: &str, spine_href: &str) -> HashSet<i32> {
        self.active_batch_blocks
            .lock()
            .unwrap()
            .get(&(book_id.to_string(), spine_href.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    fn record_block_failures(&self, book_id: &str, spine_href: &str, failures: &[(i32, String)]) {
        if failures.is_empty() {
            return;
        }
        let mut map = self.failed_block_reasons.lock().unwrap();
        let entry = map
            .entry((book_id.to_string(), spine_href.to_string()))
            .or_default();
        for (idx, reason) in failures {
            entry.insert(*idx, reason.clone());
        }
    }

    fn clear_block_failures(&self, book_id: &str, spine_href: &str, indices: &[i32]) {
        if indices.is_empty() {
            return;
        }
        let mut map = self.failed_block_reasons.lock().unwrap();
        let key = (book_id.to_string(), spine_href.to_string());
        if let Some(entry) = map.get_mut(&key) {
            for idx in indices {
                entry.remove(idx);
            }
            if entry.is_empty() {
                map.remove(&key);
            }
        }
    }

    fn clear_chapter_failures(&self, book_id: &str, spine_href: &str) {
        self.failed_block_reasons
            .lock()
            .unwrap()
            .remove(&(book_id.to_string(), spine_href.to_string()));
    }

    fn get_chapter_failures(&self, book_id: &str, spine_href: &str) -> HashMap<i32, String> {
        self.failed_block_reasons
            .lock()
            .unwrap()
            .get(&(book_id.to_string(), spine_href.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    async fn get_or_compute_preflight(
        &self,
        book: &books::Model,
        target_lang: &str,
    ) -> AppResult<TranslationPreflight> {
        let key = (book.sha256.clone(), target_lang.to_string());
        if let Some(cached) = self.preflight_cache.lock().unwrap().get(&key).cloned() {
            return Ok(cached);
        }
        let epub_bytes = self
            .storage
            .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
            .await
            .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;
        let preflight = preflight_translation(&epub_bytes, &book.original_filename, target_lang)
            .map_err(|e| AppError::internal(format!("分析书籍章节失败: {e}")))?;
        let mut map = self.preflight_cache.lock().unwrap();
        if map.len() > 64 {
            map.clear();
        }
        map.insert(key, preflight.clone());
        Ok(preflight)
    }

    /// Starts the background whole-book translation worker once (with crash recovery).
    pub fn ensure_worker_started(self: &Arc<Self>) {
        if self.worker_started.swap(true, Ordering::SeqCst) {
            return;
        }
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            svc.recover_stale_running_jobs().await;
            svc.background_worker_loop().await;
        });
    }

    async fn recover_stale_running_jobs(&self) {
        let stale = translation_jobs::Entity::find()
            .filter(translation_jobs::Column::Status.eq("running"))
            .all(&self.db)
            .await
            .unwrap_or_default();
        for job in stale {
            let mut active: translation_jobs::ActiveModel = job.into();
            active.status = Set("queued".to_string());
            active.updated_at = Set(Utc::now());
            let _ = active.update(&self.db).await;
        }
    }

    fn wake_worker(&self) {
        self.job_notify.notify_one();
    }

    fn signal_job_stop(&self, job_id: &str) {
        if let Some(flag) = self.active_job_cancels.lock().unwrap().get(job_id) {
            flag.store(true, Ordering::SeqCst);
        }
    }

    pub fn get_live_snapshot(&self, job_id: &str) -> Option<(JobLiveProgressDto, i32, i32, i32)> {
        let map = self.live_jobs.lock().unwrap();
        map.get(job_id).map(|st| {
            (
                st.progress.clone(),
                st.actual_input_tokens,
                st.actual_output_tokens,
                st.failed_blocks_count,
            )
        })
    }

    fn init_live_job(
        &self,
        job_id: &str,
        chapters: Vec<TranslationJobChapterProgressDto>,
        total_blocks: i32,
        completed_blocks: i32,
        actual_input_tokens: i32,
        actual_output_tokens: i32,
    ) {
        let mut map = self.live_jobs.lock().unwrap();
        map.insert(
            job_id.to_string(),
            JobLiveState {
                started_at: Instant::now(),
                finished: false,
                newly_translated_blocks: 0,
                actual_input_tokens,
                actual_output_tokens,
                failed_blocks_count: 0,
                progress: JobLiveProgressDto {
                    total_blocks,
                    completed_blocks,
                    current_chapter_href: None,
                    current_chapter_title: None,
                    current_chapter_total_blocks: 0,
                    current_chapter_completed_blocks: 0,
                    blocks_per_minute: 0.0,
                    eta_seconds: None,
                    activity_note: Some("正在准备章节与术语表…".to_string()),
                    recent_previews: Vec::new(),
                    chapters,
                    last_activity_at: Utc::now(),
                },
            },
        );
    }

    fn mark_live_chapter_running(
        &self,
        job_id: &str,
        ch_idx: usize,
        spine_href: &str,
        title: &str,
        total_blocks: i32,
        completed_blocks: i32,
    ) {
        let mut map = self.live_jobs.lock().unwrap();
        if let Some(st) = map.get_mut(job_id) {
            if let Some(ch) = st.progress.chapters.get_mut(ch_idx) {
                ch.status = "running".to_string();
                ch.total_blocks = total_blocks;
                ch.completed_blocks = completed_blocks;
            }
            st.progress.current_chapter_href = Some(spine_href.to_string());
            st.progress.current_chapter_title = Some(title.to_string());
            st.progress.current_chapter_total_blocks = total_blocks;
            st.progress.current_chapter_completed_blocks = completed_blocks;
            st.progress.activity_note = Some(format!(
                "正在翻译：{}（{}/{} 段）",
                title, completed_blocks, total_blocks
            ));
            st.progress.last_activity_at = Utc::now();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_live_batch(
        &self,
        job_id: &str,
        ch_idx: usize,
        ch_title: &str,
        ch_total: i32,
        ch_completed: i32,
        newly_done: i32,
        newly_failed: i32,
        in_tok: i32,
        out_tok: i32,
        rate_limited: bool,
        previews: Vec<TranslationPreviewPairDto>,
    ) {
        let mut map = self.live_jobs.lock().unwrap();
        if let Some(st) = map.get_mut(job_id) {
            if let Some(ch) = st.progress.chapters.get_mut(ch_idx) {
                ch.completed_blocks = ch_completed;
                ch.failed_blocks = ch.failed_blocks.saturating_add(newly_failed);
            }
            st.progress.completed_blocks = st
                .progress
                .completed_blocks
                .saturating_add(newly_done)
                .min(st.progress.total_blocks);
            st.progress.current_chapter_completed_blocks = ch_completed;
            st.newly_translated_blocks = st.newly_translated_blocks.saturating_add(newly_done);
            st.actual_input_tokens = st.actual_input_tokens.saturating_add(in_tok);
            st.actual_output_tokens = st.actual_output_tokens.saturating_add(out_tok);
            st.failed_blocks_count = st.failed_blocks_count.saturating_add(newly_failed);

            for pair in previews {
                st.progress.recent_previews.push(pair);
            }
            if st.progress.recent_previews.len() > MAX_PREVIEW_PAIRS {
                let drop_n = st.progress.recent_previews.len() - MAX_PREVIEW_PAIRS;
                st.progress.recent_previews.drain(..drop_n);
            }

            st.progress.activity_note = Some(if rate_limited {
                "触发限流，降速重试中".to_string()
            } else {
                format!("正在翻译：{}（{}/{} 段）", ch_title, ch_completed, ch_total)
            });
            st.progress.last_activity_at = Utc::now();
            recompute_live_rate_and_eta(st);
        }
    }

    fn mark_live_chapter_done(&self, job_id: &str, ch_idx: usize, ch_completed: i32, ch_failed: i32) {
        let mut map = self.live_jobs.lock().unwrap();
        if let Some(st) = map.get_mut(job_id) {
            if let Some(ch) = st.progress.chapters.get_mut(ch_idx) {
                ch.completed_blocks = ch_completed;
                ch.failed_blocks = ch_failed;
                ch.status = if ch_failed > 0 {
                    "completed_with_errors".to_string()
                } else {
                    "completed".to_string()
                };
            }
            st.progress.last_activity_at = Utc::now();
            recompute_live_rate_and_eta(st);
        }
    }

    fn finish_live_job(&self, job_id: &str, clear_current: bool, activity_note: Option<String>) {
        let mut map = self.live_jobs.lock().unwrap();
        if let Some(st) = map.get_mut(job_id) {
            st.finished = true;
            st.progress.eta_seconds = None;
            if clear_current {
                st.progress.current_chapter_href = None;
                st.progress.current_chapter_title = None;
                st.progress.current_chapter_total_blocks = 0;
                st.progress.current_chapter_completed_blocks = 0;
            }
            if activity_note.is_some() {
                st.progress.activity_note = activity_note;
            }
            st.progress.last_activity_at = Utc::now();
            recompute_live_rate_and_eta(st);
        }
        prune_finished_live_jobs(&mut map);
    }

    async fn background_worker_loop(self: Arc<Self>) {
        loop {
            let next_job = translation_jobs::Entity::find()
                .filter(translation_jobs::Column::Status.eq("queued"))
                .order_by_asc(translation_jobs::Column::CreatedAt)
                .one(&self.db)
                .await;

            match next_job {
                Ok(Some(job)) => {
                    self.execute_background_job(job).await;
                }
                Ok(None) => {
                    self.job_notify.notified().await;
                }
                Err(e) => {
                    tracing::error!(error = %e, "failed to poll translation_jobs");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    }

    async fn execute_background_job(&self, job: translation_jobs::Model) {
        let job_id = job.id.clone();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_job_cancels
            .lock()
            .unwrap()
            .insert(job_id.clone(), Arc::clone(&cancel_flag));

        let res = self.run_background_job_inner(job, &cancel_flag).await;
        if let Err(e) = res {
            tracing::error!(job_id = %job_id, error = %e, "background translation job failed unexpectedly");
        }

        self.active_job_cancels.lock().unwrap().remove(&job_id);
    }

    async fn run_background_job_inner(
        &self,
        job: translation_jobs::Model,
        cancel_flag: &Arc<AtomicBool>,
    ) -> AppResult<()> {
        let job_id = job.id.clone();
        let now = Utc::now();

        // Transition queued -> running atomically under write_lock so pause/cancel cannot race
        {
            let _guard = self.write_lock.lock().await;
            let Some(fresh) = translation_jobs::Entity::find_by_id(&job_id)
                .one(&self.db)
                .await?
            else {
                return Ok(());
            };
            if fresh.status != "queued" {
                return Ok(());
            }
            let mut active: translation_jobs::ActiveModel = fresh.into();
            active.status = Set("running".to_string());
            active.pause_reason = Set(None);
            active.error_message = Set(None);
            active.updated_at = Set(now);
            active.update(&self.db).await?;
        }

        let Some(mut cfg) = resolve_global_ai_config(&self.db, &self.secret_key).await? else {
            self.mark_job_paused(&job_id, "未配置全局 AI 接口，请配置后继续".to_string(), None)
                .await?;
            return Ok(());
        };
        if !job.target_lang.trim().is_empty() && cfg.target_lang != job.target_lang {
            cfg.target_lang = job.target_lang.clone();
            cfg.profile_hash = job.profile_hash.clone();
        }

        let Some(book) = books::Entity::find_by_id(&job.book_id).one(&self.db).await? else {
            self.mark_job_status(&job_id, "cancelled", Some("关联书籍已被删除".to_string()), None)
                .await?;
            return Ok(());
        };

        let epub_bytes = match self
            .storage
            .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
            .await
        {
            Ok(b) => b,
            Err(e) => {
                self.mark_job_paused(&job_id, format!("读取 EPUB 原文件失败: {e}"), Some(e.to_string()))
                    .await?;
                return Ok(());
            }
        };

        let inspected = match inspect_epub(&epub_bytes, &book.original_filename) {
            Ok(i) => i,
            Err(e) => {
                self.mark_job_paused(&job_id, format!("解析 EPUB 目录失败: {e}"), Some(e.to_string()))
                    .await?;
                return Ok(());
            }
        };

        let skipped: HashSet<String> = serde_json::from_value::<Vec<String>>(job.skipped_chapters_json.clone())
            .unwrap_or_default()
            .into_iter()
            .collect();

        // Build ordered list of translatable spine chapters with non-zero blocks
        let mut target_chapters: Vec<(String, String, Vec<TranslatableBlock>)> = Vec::new();
        for sp in &inspected.spine {
            if skipped.contains(&sp.href) {
                continue;
            }
            if let Ok(blocks) = extract_chapter_blocks(&epub_bytes, &sp.href) {
                if !blocks.is_empty() {
                    let title = if sp.title.trim().is_empty() {
                        sp.href.clone()
                    } else {
                        sp.title.clone()
                    };
                    target_chapters.push((sp.href.clone(), title, blocks));
                }
            }
        }

        // Snapshot already-cached block hashes across the book in 1 query for accurate initial live progress
        let existing_rows = chapter_translations::Entity::find()
            .filter(chapter_translations::Column::BookId.eq(&book.id))
            .filter(chapter_translations::Column::TargetLang.eq(&cfg.target_lang))
            .filter(chapter_translations::Column::ProfileHash.eq(&cfg.profile_hash))
            .order_by_asc(chapter_translations::Column::CreatedAt)
            .all(&self.db)
            .await?;
        let mut existing_by_href: HashMap<String, HashMap<i32, String>> = HashMap::new();
        for r in existing_rows {
            existing_by_href
                .entry(r.spine_href)
                .or_default()
                .insert(r.block_index, r.source_hash);
        }

        let mut init_chapters = Vec::with_capacity(target_chapters.len());
        let mut init_total_blocks = 0i32;
        let mut init_completed_blocks = 0i32;
        for (href, title, blocks) in &target_chapters {
            let total = blocks.len() as i32;
            let cached_map = existing_by_href.get(href);
            let done = blocks
                .iter()
                .filter(|b| {
                    cached_map
                        .and_then(|m| m.get(&b.block_index))
                        .is_some_and(|sh| sh == &b.source_hash)
                })
                .count() as i32;
            init_total_blocks += total;
            init_completed_blocks += done;
            init_chapters.push(TranslationJobChapterProgressDto {
                spine_href: href.clone(),
                title: title.clone(),
                status: if done >= total && total > 0 {
                    "completed".to_string()
                } else {
                    "queued".to_string()
                },
                total_blocks: total,
                completed_blocks: done,
                failed_blocks: 0,
            });
        }

        let total_chapters = target_chapters.len() as i32;
        let mut completed_chapters = 0i32;
        let mut total_failed_blocks = 0i32;
        let mut total_in_tokens = job.actual_input_tokens;
        let mut total_out_tokens = job.actual_output_tokens;

        self.init_live_job(
            &job_id,
            init_chapters,
            init_total_blocks,
            init_completed_blocks,
            total_in_tokens,
            total_out_tokens,
        );

        for (ch_idx, (spine_href, ch_title, blocks)) in target_chapters.into_iter().enumerate() {
            if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped_in_db(&job_id).await? {
                self.finish_live_job(&job_id, false, None);
                return Ok(());
            }

            let cached = load_cached_blocks_map(
                &self.db,
                &book.id,
                &spine_href,
                &cfg.target_lang,
                &cfg.profile_hash,
            )
            .await?;

            let missing: Vec<TranslateInputBlock> = blocks
                .iter()
                .filter(|b| {
                    cached
                        .get(&b.block_index)
                        .is_none_or(|c| c.source_hash != b.source_hash)
                })
                .map(|b| TranslateInputBlock {
                    block_index: b.block_index,
                    source_hash: b.source_hash.clone(),
                    text: b.text.clone(),
                })
                .collect();

            if missing.is_empty() {
                self.mark_live_chapter_done(&job_id, ch_idx, blocks.len() as i32, 0);
                completed_chapters += 1;
                self.update_job_progress(
                    &job_id,
                    total_chapters,
                    completed_chapters,
                    total_failed_blocks,
                    total_in_tokens,
                    total_out_tokens,
                )
                .await?;
                continue;
            }

            let key = FlightKey {
                book_id: book.id.clone(),
                spine_href: spine_href.clone(),
                target_lang: cfg.target_lang.clone(),
                profile_hash: cfg.profile_hash.clone(),
            };

            let initial_completed = blocks.len().saturating_sub(missing.len());
            self.mark_live_chapter_running(
                &job_id,
                ch_idx,
                &spine_href,
                &ch_title,
                blocks.len() as i32,
                initial_completed as i32,
            );

            // Check if another admin request is already translating this exact chapter
            let existing_flight = {
                let map = self.in_flight.lock().unwrap();
                map.get(&key).cloned()
            };

            if let Some(flight) = existing_flight {
                let (_, _, _, finished, mut rx) = flight.subscribe_with_snapshot();
                if finished.is_none() {
                    while let Ok(ev) = rx.recv().await {
                        match ev {
                            InFlightEvent::Done {
                                completed_blocks: ch_done,
                                failed_blocks,
                            } => {
                                total_failed_blocks += failed_blocks as i32;
                                self.mark_live_chapter_done(
                                    &job_id,
                                    ch_idx,
                                    ch_done as i32,
                                    failed_blocks as i32,
                                );
                                break;
                            }
                            InFlightEvent::Error(err) => {
                                self.finish_live_job(&job_id, false, Some(err.message.clone()));
                                self.mark_job_paused(
                                    &job_id,
                                    err.message.clone(),
                                    Some(err.message),
                                )
                                .await?;
                                return Ok(());
                            }
                            InFlightEvent::Batch {
                                blocks: batch_blocks,
                                completed_blocks: ch_done,
                                ..
                            } => {
                                self.record_live_batch(
                                    &job_id,
                                    ch_idx,
                                    &ch_title,
                                    blocks.len() as i32,
                                    ch_done as i32,
                                    batch_blocks.len() as i32,
                                    0,
                                    0,
                                    0,
                                    false,
                                    Vec::new(),
                                );
                            }
                        }
                    }
                }
                completed_chapters += 1;
                self.update_job_progress(
                    &job_id,
                    total_chapters,
                    completed_chapters,
                    total_failed_blocks,
                    total_in_tokens,
                    total_out_tokens,
                )
                .await?;
                continue;
            }

            let flight = InFlightChapter::new(spine_href.clone(), blocks.len(), initial_completed);
            self.in_flight
                .lock()
                .unwrap()
                .insert(key.clone(), Arc::clone(&flight));

            let run_res = self
                .execute_chapter_flight(
                    &book.id,
                    &book.title,
                    &book.description,
                    &spine_href,
                    &ch_title,
                    &cfg,
                    &blocks,
                    &cached,
                    initial_completed,
                    missing,
                    &flight,
                    Some(cancel_flag),
                    Some((&job_id, ch_idx, &ch_title)),
                )
                .await;

            self.in_flight.lock().unwrap().remove(&key);

            match run_res {
                Ok(stats) => {
                    total_in_tokens = total_in_tokens.saturating_add(stats.input_tokens as i32);
                    total_out_tokens = total_out_tokens.saturating_add(stats.output_tokens as i32);
                    total_failed_blocks += stats.failed_blocks as i32;

                    if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped_in_db(&job_id).await? {
                        self.finish_live_job(&job_id, false, None);
                        // Save partial token progress before exiting cleanly
                        self.update_job_progress(
                            &job_id,
                            total_chapters,
                            completed_chapters,
                            total_failed_blocks,
                            total_in_tokens,
                            total_out_tokens,
                        )
                        .await?;
                        return Ok(());
                    }

                    let ch_done = blocks.len().saturating_sub(stats.failed_blocks) as i32;
                    self.mark_live_chapter_done(&job_id, ch_idx, ch_done, stats.failed_blocks as i32);

                    completed_chapters += 1;
                    self.update_job_progress(
                        &job_id,
                        total_chapters,
                        completed_chapters,
                        total_failed_blocks,
                        total_in_tokens,
                        total_out_tokens,
                    )
                    .await?;
                }
                Err(llm_err) => {
                    let pause_msg = if llm_err.is_fatal_circuit_break() {
                        format!("熔断暂停：{}", llm_err)
                    } else {
                        format!("限流或上游异常自动暂停（可断点续翻）：{}", llm_err)
                    };
                    self.finish_live_job(&job_id, false, Some(pause_msg.clone()));
                    self.mark_job_paused(&job_id, pause_msg, Some(llm_err.to_string()))
                        .await?;
                    return Ok(());
                }
            }
        }

        // Re-check status before finalizing in case user paused/cancelled right at the end
        if cancel_flag.load(Ordering::SeqCst) || self.is_job_stopped_in_db(&job_id).await? {
            self.finish_live_job(&job_id, false, None);
            return Ok(());
        }

        let final_status = if total_failed_blocks > 0 {
            "completed_with_errors"
        } else {
            "completed"
        };
        let done_note = if total_failed_blocks > 0 {
            format!("已完成（{} 个段落跳过，可单独重试）", total_failed_blocks)
        } else {
            "翻译已完成".to_string()
        };
        self.finish_live_job(&job_id, true, Some(done_note));
        if let Some(m) = translation_jobs::Entity::find_by_id(&job_id)
            .one(&self.db)
            .await?
        {
            let mut active: translation_jobs::ActiveModel = m.into();
            active.status = Set(final_status.to_string());
            active.total_chapters = Set(total_chapters);
            active.completed_chapters = Set(completed_chapters);
            active.failed_blocks_count = Set(total_failed_blocks);
            active.actual_input_tokens = Set(total_in_tokens);
            active.actual_output_tokens = Set(total_out_tokens);
            active.pause_reason = Set(None);
            active.updated_at = Set(Utc::now());
            active.update(&self.db).await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_chapter_flight(
        &self,
        book_id: &str,
        book_title: &str,
        book_description: &str,
        spine_href: &str,
        chapter_title: &str,
        cfg: &ResolvedAiConfig,
        all_blocks: &[TranslatableBlock],
        initial_cached_map: &HashMap<i32, TranslatedBlockDto>,
        initial_completed: usize,
        missing: Vec<TranslateInputBlock>,
        flight: &Arc<InFlightChapter>,
        bg_cancel_flag: Option<&Arc<AtomicBool>>,
        live_ctx: Option<(&str, usize, &str)>,
    ) -> Result<ChapterRunStats, LlmError> {
        let glossary_rows = book_glossaries::Entity::find()
            .filter(book_glossaries::Column::BookId.eq(book_id))
            .filter(book_glossaries::Column::Status.is_in(["confirmed", "locked"]))
            .all(&self.db)
            .await
            .map_err(|e| LlmError::InvalidResponse(format!("加载术语表失败: {e}")))?;

        let glossary: Vec<GlossaryPromptEntry> = glossary_rows
            .into_iter()
            .map(|g| GlossaryPromptEntry {
                source_term: g.source_term,
                target_term: g.target_term,
                note: g.note,
                locked: g.status == "locked",
            })
            .collect();

        let source_hash_by_idx: HashMap<i32, String> = all_blocks
            .iter()
            .map(|b| (b.block_index, b.source_hash.clone()))
            .collect();
        let source_text_by_idx: HashMap<i32, String> = all_blocks
            .iter()
            .map(|b| (b.block_index, b.text.clone()))
            .collect();

        // Seed translated lookup map from SQLite cache so mid-chapter resume keeps full 3-block sliding context
        let mut translated_by_idx: HashMap<i32, String> = initial_cached_map
            .iter()
            .map(|(idx, dto)| (*idx, dto.translated_text.clone()))
            .collect();

        let batches = split_into_batches(missing);
        let mut stats = ChapterRunStats::default();
        let mut completed_count = initial_completed;

        for batch in batches {
            if let Some(flag) = bg_cancel_flag {
                if flag.load(Ordering::SeqCst) {
                    self.set_active_batch_blocks(book_id, spine_href, HashSet::new());
                    flight.publish_done(completed_count, stats.failed_blocks);
                    return Ok(stats);
                }
            }

            let batch_indices: HashSet<i32> = batch.iter().map(|b| b.block_index).collect();
            let first_idx = batch.first().map(|b| b.block_index).unwrap_or(0);
            let last_idx = batch.last().map(|b| b.block_index).unwrap_or(first_idx);
            let batch_ctx = build_surrounding_context(
                all_blocks,
                &translated_by_idx,
                first_idx,
                last_idx,
                book_title,
                book_description,
                chapter_title,
            );

            self.set_active_batch_blocks(book_id, spine_href, batch_indices);
            let permit = self.scheduler.acquire(Priority::Background).await;

            let batch_res = translate_batch_with_bisection(
                self.llm.as_ref(),
                cfg,
                &batch,
                &glossary,
                &batch_ctx,
                &self.bisection_opts,
            )
            .await;

            // Release scheduler permit & clear in-flight markers BEFORE any database I/O
            drop(permit);
            self.set_active_batch_blocks(book_id, spine_href, HashSet::new());

            match batch_res {
                Ok(outcome) => {
                    if outcome.rate_limited_count > 0 {
                        self.scheduler.record_rate_limit();
                    } else {
                        self.scheduler.record_success();
                    }

                    let newly_failed = outcome.failed.len();
                    if newly_failed > 0 {
                        let fail_pairs: Vec<(i32, String)> = outcome
                            .failed
                            .iter()
                            .map(|f| (f.block_index, f.reason.clone()))
                            .collect();
                        self.record_block_failures(book_id, spine_href, &fail_pairs);
                    }
                    stats.input_tokens = stats.input_tokens.saturating_add(outcome.input_tokens);
                    stats.output_tokens = stats.output_tokens.saturating_add(outcome.output_tokens);
                    stats.failed_blocks += newly_failed;

                    let mut newly_done = 0usize;
                    let mut preview_pairs: Vec<TranslationPreviewPairDto> = Vec::new();

                    if !outcome.translated.is_empty() {
                        let mut persisted_dtos: Vec<TranslatedBlockDto> = outcome
                            .translated
                            .into_iter()
                            .filter_map(|(idx, text)| {
                                let sh = source_hash_by_idx.get(&idx)?.clone();
                                Some(TranslatedBlockDto {
                                    block_index: idx,
                                    source_hash: sh,
                                    translated_text: text,
                                })
                            })
                            .collect();
                        persisted_dtos.sort_by_key(|b| b.block_index);

                        persist_translated_blocks(
                            &self.db,
                            &self.write_lock,
                            book_id,
                            spine_href,
                            &cfg.target_lang,
                            &cfg.profile_hash,
                            &persisted_dtos,
                        )
                        .await
                        .map_err(|e| LlmError::InvalidResponse(format!("写入译文缓存失败: {e}")))?;

                        let cleared_indices: Vec<i32> =
                            persisted_dtos.iter().map(|b| b.block_index).collect();
                        self.clear_block_failures(book_id, spine_href, &cleared_indices);

                        for b in &persisted_dtos {
                            translated_by_idx.insert(b.block_index, b.translated_text.clone());
                        }

                        // Capture up to latest 4 bilingual pairs for live admin preview
                        preview_pairs = persisted_dtos
                            .iter()
                            .rev()
                            .take(MAX_PREVIEW_PAIRS)
                            .rev()
                            .filter_map(|b| {
                                let src = source_text_by_idx.get(&b.block_index)?;
                                Some(TranslationPreviewPairDto {
                                    block_index: b.block_index,
                                    source: truncate_preview(src),
                                    translated: truncate_preview(&b.translated_text),
                                })
                            })
                            .collect();

                        newly_done = persisted_dtos.len();
                        completed_count += newly_done;
                        flight.publish_batch(persisted_dtos, completed_count, stats.failed_blocks);
                    }

                    if let Some((job_id, ch_idx, ch_title)) = live_ctx {
                        self.record_live_batch(
                            job_id,
                            ch_idx,
                            ch_title,
                            all_blocks.len() as i32,
                            completed_count as i32,
                            newly_done as i32,
                            newly_failed as i32,
                            outcome.input_tokens as i32,
                            outcome.output_tokens as i32,
                            outcome.rate_limited_count > 0,
                            preview_pairs,
                        );
                    }
                }
                Err(e) => {
                    if matches!(e, LlmError::RateLimited { .. }) {
                        self.scheduler.record_rate_limit();
                    }
                    flight.publish_error(SseErrorEvent {
                        code: e.code().to_string(),
                        message: e.to_string(),
                        retryable: e.is_retryable(),
                        completed_blocks: completed_count,
                        total_blocks: all_blocks.len(),
                    });
                    return Err(e);
                }
            }
        }

        flight.publish_done(completed_count, stats.failed_blocks);
        Ok(stats)
    }

    async fn is_job_stopped_in_db(&self, job_id: &str) -> AppResult<bool> {
        let Some(job) = translation_jobs::Entity::find_by_id(job_id)
            .one(&self.db)
            .await?
        else {
            return Ok(true);
        };
        Ok(matches!(job.status.as_str(), "paused" | "cancelled"))
    }

    async fn update_job_progress(
        &self,
        job_id: &str,
        total_chapters: i32,
        completed_chapters: i32,
        failed_blocks_count: i32,
        actual_input_tokens: i32,
        actual_output_tokens: i32,
    ) -> AppResult<()> {
        let _guard = self.write_lock.lock().await;
        if let Some(m) = translation_jobs::Entity::find_by_id(job_id)
            .one(&self.db)
            .await?
        {
            let mut active: translation_jobs::ActiveModel = m.into();
            active.total_chapters = Set(total_chapters);
            active.completed_chapters = Set(completed_chapters);
            active.failed_blocks_count = Set(failed_blocks_count);
            active.actual_input_tokens = Set(actual_input_tokens);
            active.actual_output_tokens = Set(actual_output_tokens);
            active.updated_at = Set(Utc::now());
            active.update(&self.db).await?;
        }
        Ok(())
    }

    async fn mark_job_paused(
        &self,
        job_id: &str,
        reason: String,
        err: Option<String>,
    ) -> AppResult<()> {
        self.mark_job_status(job_id, "paused", Some(reason), err)
            .await
    }

    async fn mark_job_status(
        &self,
        job_id: &str,
        status: &str,
        pause_reason: Option<String>,
        error_message: Option<String>,
    ) -> AppResult<()> {
        let _guard = self.write_lock.lock().await;
        if let Some(m) = translation_jobs::Entity::find_by_id(job_id)
            .one(&self.db)
            .await?
        {
            let mut active: translation_jobs::ActiveModel = m.into();
            active.status = Set(status.to_string());
            active.pause_reason = Set(pause_reason);
            active.error_message = Set(error_message);
            active.updated_at = Set(Utc::now());
            active.update(&self.db).await?;
        }
        Ok(())
    }
}

/// Builds chapter-wide cached context + surrounding sliding window for a batch or single-block retry:
/// - static full-chapter plain source reference (up to 36K chars, cached across every batch in the chapter)
/// - up to 5 immediately preceding translated blocks (`readonly_context`)
/// - next 2 source blocks as `lookahead_sources` when the chapter exceeds the full-chapter reference cap.
fn build_surrounding_context(
    all_blocks: &[TranslatableBlock],
    translated_by_idx: &HashMap<i32, String>,
    start_block_idx: i32,
    end_block_idx: i32,
    book_title: &str,
    book_description: &str,
    chapter_title: &str,
) -> BatchContext {
    let mut prev_pairs: Vec<ReadonlyContextPair> = all_blocks
        .iter()
        .filter(|b| b.block_index < start_block_idx)
        .rev()
        .filter_map(|b| {
            let tr = translated_by_idx.get(&b.block_index)?;
            Some(ReadonlyContextPair {
                source: b.text.clone(),
                translated: tr.clone(),
            })
        })
        .take(SLIDING_WINDOW_BLOCKS)
        .collect();
    prev_pairs.reverse();

    // Build static chapter-wide reference (identical for every batch in this chapter -> hits Prompt Cache)
    let mut chapter_ref = String::new();
    let mut ref_truncated = false;
    let mut ref_tokens = 0usize;
    for b in all_blocks {
        let blk_tokens = estimate_tokens(&b.text) + 1; // +1 for paragraph break
        if ref_tokens + blk_tokens > MAX_CHAPTER_REF_TOKENS {
            ref_truncated = true;
            break;
        }
        if !chapter_ref.is_empty() {
            chapter_ref.push_str("\n\n");
        }
        chapter_ref.push_str(&b.text);
        ref_tokens += blk_tokens;
    }

    // Full-chapter reference already includes all following text unless truncated on huge chapters
    let lookahead_sources: Vec<String> = if ref_truncated {
        all_blocks
            .iter()
            .filter(|b| b.block_index > end_block_idx)
            .take(2)
            .map(|b| b.text.clone())
            .collect()
    } else {
        Vec::new()
    };

    BatchContext {
        book_title: Some(book_title.to_string()),
        book_description: if book_description.trim().is_empty() {
            None
        } else {
            Some(book_description.to_string())
        },
        chapter_title: if chapter_title.trim().is_empty() {
            None
        } else {
            Some(chapter_title.to_string())
        },
        chapter_reference: if chapter_ref.is_empty() {
            None
        } else {
            Some(chapter_ref)
        },
        readonly_context: prev_pairs,
        lookahead_sources,
    }
}

#[inline]
fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{3000}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF00}'..='\u{FFEF}'
            | '\u{20000}'..='\u{2FA1F}'
    )
}

/// Lightweight cross-language token estimator for batch/context budgeting
/// (zero external tokenizer dependency; ~±10% accuracy on natural book prose).
/// - ASCII alphanumerics/whitespace: 0.25 token/char (~4 chars/token)
/// - CJK ideographs/kana/hangul/fullwidth: 1.00 token/char (conservative upper bound)
/// - Other chars (ASCII punctuation, XML/HTML markup, accented Latin): 0.50 token/char
fn estimate_tokens(text: &str) -> usize {
    let quarter_tokens: usize = text
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch.is_ascii_whitespace() {
                1
            } else if is_cjk(ch) {
                4
            } else {
                2
            }
        })
        .sum();
    quarter_tokens.div_ceil(4)
}

#[inline]
fn estimate_block_batch_tokens(text: &str) -> usize {
    estimate_tokens(text) + BLOCK_MARKUP_OVERHEAD_TOKENS
}

fn split_into_batches(blocks: Vec<TranslateInputBlock>) -> Vec<Vec<TranslateInputBlock>> {
    let mut batches: Vec<Vec<TranslateInputBlock>> = Vec::new();
    let mut current: Vec<TranslateInputBlock> = Vec::new();
    let mut current_tokens = 0usize;

    for blk in blocks {
        let blk_tokens = estimate_block_batch_tokens(&blk.text);
        if !current.is_empty()
            && (current.len() >= MAX_BLOCKS_PER_BATCH
                || current_tokens + blk_tokens > MAX_TOKENS_PER_BATCH)
        {
            batches.push(std::mem::take(&mut current));
            current_tokens = 0;
        }
        current_tokens += blk_tokens;
        current.push(blk);
    }
    if !current.is_empty() {
        batches.push(current);
    }

    // Avoid orphan 1-2 block tail batch when it fits comfortably inside the preceding batch
    if batches.len() >= 2 {
        let last_len = batches.last().map_or(0, Vec::len);
        if last_len <= 2 {
            let prev = &batches[batches.len() - 2];
            let last = &batches[batches.len() - 1];
            let combined_blocks = prev.len() + last.len();
            let combined_tokens: usize = prev
                .iter()
                .chain(last.iter())
                .map(|b| estimate_block_batch_tokens(&b.text))
                .sum();
            if combined_blocks <= MAX_BLOCKS_PER_BATCH + 2
                && combined_tokens <= (MAX_TOKENS_PER_BATCH * 12) / 10
            {
                let tail = batches.pop().unwrap();
                batches.last_mut().unwrap().extend(tail);
            }
        }
    }

    batches
}

/// Persists a translated batch in a single short write-only transaction serialized through
/// `write_lock` (write-first transaction avoids SQLite DEFERRED->write SQLITE_BUSY upgrades
/// and works identically on both SQLite WAL and PostgreSQL). Never holds a transaction across LLM I/O.
async fn persist_translated_blocks(
    db: &DatabaseConnection,
    write_lock: &AsyncMutex<()>,
    book_id: &str,
    spine_href: &str,
    target_lang: &str,
    profile_hash: &str,
    blocks: &[TranslatedBlockDto],
) -> Result<(), sea_orm::DbErr> {
    if blocks.is_empty() {
        return Ok(());
    }
    let _guard = write_lock.lock().await;
    let txn = db.begin().await?;
    let now = Utc::now();

    for b in blocks {
        // Evict any stale-source_hash cache rows for the same block slot before upserting
        chapter_translations::Entity::delete_many()
            .filter(chapter_translations::Column::BookId.eq(book_id))
            .filter(chapter_translations::Column::SpineHref.eq(spine_href))
            .filter(chapter_translations::Column::TargetLang.eq(target_lang))
            .filter(chapter_translations::Column::ProfileHash.eq(profile_hash))
            .filter(chapter_translations::Column::BlockIndex.eq(b.block_index))
            .filter(chapter_translations::Column::SourceHash.ne(&b.source_hash))
            .exec(&txn)
            .await?;

        let model = chapter_translations::ActiveModel {
            id: Set(Uuid::now_v7().to_string()),
            book_id: Set(book_id.to_string()),
            spine_href: Set(spine_href.to_string()),
            target_lang: Set(target_lang.to_string()),
            profile_hash: Set(profile_hash.to_string()),
            block_index: Set(b.block_index),
            source_hash: Set(b.source_hash.clone()),
            translated_text: Set(b.translated_text.clone()),
            created_at: Set(now),
        };

        chapter_translations::Entity::insert(model)
            .on_conflict(
                OnConflict::columns([
                    chapter_translations::Column::BookId,
                    chapter_translations::Column::SpineHref,
                    chapter_translations::Column::TargetLang,
                    chapter_translations::Column::ProfileHash,
                    chapter_translations::Column::BlockIndex,
                    chapter_translations::Column::SourceHash,
                ])
                .update_columns([
                    chapter_translations::Column::TranslatedText,
                    chapter_translations::Column::CreatedAt,
                ])
                .to_owned(),
            )
            .exec_without_returning(&txn)
            .await?;
    }

    txn.commit().await?;
    Ok(())
}

async fn load_cached_blocks_map(
    db: &DatabaseConnection,
    book_id: &str,
    spine_href: &str,
    target_lang: &str,
    profile_hash: &str,
) -> AppResult<HashMap<i32, TranslatedBlockDto>> {
    let rows = chapter_translations::Entity::find()
        .filter(chapter_translations::Column::BookId.eq(book_id))
        .filter(chapter_translations::Column::SpineHref.eq(spine_href))
        .filter(chapter_translations::Column::TargetLang.eq(target_lang))
        .filter(chapter_translations::Column::ProfileHash.eq(profile_hash))
        .order_by_asc(chapter_translations::Column::BlockIndex)
        .order_by_asc(chapter_translations::Column::CreatedAt)
        .all(db)
        .await?;

    let mut map = HashMap::with_capacity(rows.len());
    for r in rows {
        map.insert(
            r.block_index,
            TranslatedBlockDto {
                block_index: r.block_index,
                source_hash: r.source_hash,
                translated_text: r.translated_text,
            },
        );
    }
    Ok(map)
}

/// Shared helper used by `library` to surface non-admin book translation progress badges
/// on `BookSummaryDto` & `BookDetailDto` for all members.
pub async fn load_active_translation_jobs_map(
    db: &DatabaseConnection,
    translation: &TranslationService,
    book_ids: &[String],
) -> AppResult<HashMap<String, BookTranslationProgressDto>> {
    if book_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = translation_jobs::Entity::find()
        .filter(translation_jobs::Column::BookId.is_in(book_ids.iter().cloned()))
        .filter(translation_jobs::Column::Status.is_in([
            "pending_glossary",
            "queued",
            "running",
            "paused",
            "completed_with_errors",
        ]))
        .order_by_desc(translation_jobs::Column::UpdatedAt)
        .all(db)
        .await?;

    let mut map: HashMap<String, BookTranslationProgressDto> = HashMap::new();
    for r in rows {
        let live = translation.get_live_snapshot(&r.id);
        let (total_blocks, completed_blocks, current_chapter_href, current_chapter_title) =
            match &live {
                Some((p, _, _, _)) => (
                    Some(p.total_blocks),
                    Some(p.completed_blocks),
                    p.current_chapter_href.clone(),
                    p.current_chapter_title.clone(),
                ),
                None => (None, None, None, None),
            };
        let failed_blocks_count = live
            .as_ref()
            .map(|(_, _, _, f)| r.failed_blocks_count.max(*f))
            .unwrap_or(r.failed_blocks_count);
        map.entry(r.book_id).or_insert(BookTranslationProgressDto {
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
        });
    }
    Ok(map)
}

// ============================================================================
// Pure Rust Stage-1 Glossary Candidate Scanner (0 Token)
// ============================================================================

pub fn extract_proper_noun_candidates(
    chapter_blocks: &[Vec<TranslatableBlock>],
) -> Vec<GlossaryCandidate> {
    let stopwords: HashSet<&str> = [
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
    ]
    .into_iter()
    .collect();

    struct Stat {
        canonical: String,
        count: usize,
        mid_sentence_hits: usize,
        sample: String,
    }

    let mut stats: HashMap<String, Stat> = HashMap::new();

    for blocks in chapter_blocks {
        for blk in blocks {
            let tokens: Vec<&str> = blk.text.split_whitespace().collect();
            let mut i = 0usize;
            while i < tokens.len() {
                let is_sentence_start = i == 0
                    || tokens[i - 1].ends_with(['.', '!', '?', '—', ':', '"', '”', '“']);
                let clean_first = trim_token_punct(tokens[i]);
                if is_capitalized_word(clean_first) {
                    // Greedily combine up to 3 consecutive capitalized words (e.g. "Solis Basin", "Master Vaelen")
                    let mut phrase = vec![clean_first];
                    let mut j = i + 1;
                    while j < tokens.len() && phrase.len() < 3 {
                        if tokens[j - 1].ends_with([',', '.', ';', ':', '!', '?', ')']) {
                            break;
                        }
                        let next_clean = trim_token_punct(tokens[j]);
                        if is_capitalized_word(next_clean) {
                            phrase.push(next_clean);
                            j += 1;
                        } else {
                            break;
                        }
                    }

                    let joined = phrase.join(" ");
                    let lower = joined.to_lowercase();
                    let is_stop = phrase.len() == 1 && stopwords.contains(lower.as_str());
                    if !is_stop && joined.len() >= 3 {
                        let entry = stats.entry(lower).or_insert_with(|| Stat {
                            canonical: joined.clone(),
                            count: 0,
                            mid_sentence_hits: 0,
                            sample: blk.text.chars().take(180).collect(),
                        });
                        entry.count += 1;
                        if !is_sentence_start || phrase.len() >= 2 {
                            entry.mid_sentence_hits += 1;
                        }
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
        .filter(|s| s.mid_sentence_hits > 0 || s.count >= 2)
        .map(|s| GlossaryCandidate {
            term: s.canonical,
            count: s.count,
            sample_sentence: s.sample,
        })
        .collect();

    ranked.sort_by(|a, b| {
        let a_multi = a.term.contains(' ') as usize;
        let b_multi = b.term.contains(' ') as usize;
        b.count
            .cmp(&a.count)
            .then_with(|| b_multi.cmp(&a_multi))
            .then_with(|| a.term.cmp(&b.term))
    });
    ranked.truncate(80);
    ranked
}

fn trim_token_punct(tok: &str) -> &str {
    let trimmed = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-');
    trimmed
        .strip_suffix("'s")
        .or_else(|| trimmed.strip_suffix("’s"))
        .unwrap_or(trimmed)
}

fn is_capitalized_word(w: &str) -> bool {
    let mut chars = w.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    !rest.is_empty() && rest.iter().any(|c| c.is_ascii_lowercase())
}

// ============================================================================
// HTTP & SSE Handlers
// ============================================================================

fn normalize_href(href: &str) -> String {
    href.split('#').next().unwrap_or(href).trim().to_string()
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/chapters/translations",
    params(
        ("id" = String, Path, description = "Book ID"),
        ChapterTranslationsQuery
    ),
    responses((status = 200, body = ChapterTranslationsResponse)),
    tag = "translation"
)]
pub async fn get_chapter_translations(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterTranslationsQuery>,
) -> AppResult<Json<ChapterTranslationsResponse>> {
    let spine_href = normalize_href(&query.href);
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("缺少章节参数 href".to_string()));
    }

    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    // Shared book translations are always produced by admin using the global AI configuration.
    // Query DB directly without re-reading or re-parsing the EPUB blob; frontend validates block
    // alignment and completeness against the live iframe DOM via `source_hash`.
    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;

    let (target_lang, profile_hash, blocks) = match global_cfg {
        Some(cfg) => {
            let rows = chapter_translations::Entity::find()
                .filter(chapter_translations::Column::BookId.eq(&book_id))
                .filter(chapter_translations::Column::SpineHref.eq(&spine_href))
                .filter(chapter_translations::Column::TargetLang.eq(&cfg.target_lang))
                .filter(chapter_translations::Column::ProfileHash.eq(&cfg.profile_hash))
                .order_by_asc(chapter_translations::Column::BlockIndex)
                .all(&state.db)
                .await?;
            let list: Vec<TranslatedBlockDto> = rows
                .into_iter()
                .map(|r| TranslatedBlockDto {
                    block_index: r.block_index,
                    source_hash: r.source_hash,
                    translated_text: r.translated_text,
                })
                .collect();
            (cfg.target_lang, Some(cfg.profile_hash), list)
        }
        None => {
            let rows = chapter_translations::Entity::find()
                .filter(chapter_translations::Column::BookId.eq(&book_id))
                .filter(chapter_translations::Column::SpineHref.eq(&spine_href))
                .order_by_asc(chapter_translations::Column::BlockIndex)
                .all(&state.db)
                .await?;
            let tl = rows
                .first()
                .map(|r| r.target_lang.clone())
                .unwrap_or_else(|| "zh-CN".to_string());
            let ph = rows.first().map(|r| r.profile_hash.clone());
            let mut seen = HashSet::new();
            let mut list = Vec::new();
            for r in rows {
                if seen.insert(r.block_index) {
                    list.push(TranslatedBlockDto {
                        block_index: r.block_index,
                        source_hash: r.source_hash,
                        translated_text: r.translated_text,
                    });
                }
            }
            (tl, ph, list)
        }
    };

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

#[utoipa::path(
    post,
    path = "/api/v1/admin/books/{id}/chapters/translate",
    params(("id" = String, Path, description = "Book ID")),
    request_body = TranslateChapterRequest,
    responses(
        (status = 200, description = "Admin-only SSE stream emitting cached_blocks, batch_translated, done, error events", body = String, content_type = "text/event-stream")
    ),
    tag = "admin"
)]
pub async fn translate_chapter_sse(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<TranslateChapterRequest>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let spine_href = normalize_href(&req.spine_href);
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("spine_href 不能为空".to_string()));
    }

    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let epub_bytes = state
        .storage
        .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let source_blocks = extract_chapter_blocks(&epub_bytes, &spine_href)
        .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))?;
    let total_blocks = source_blocks.len();

    let cfg = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| {
            AppError::BadRequest(
                "AI_NOT_CONFIGURED: 尚未配置全局 AI 接口，请先在管理后台配置".to_string(),
            )
        })?;

    let key = FlightKey {
        book_id: book_id.clone(),
        spine_href: spine_href.clone(),
        target_lang: cfg.target_lang.clone(),
        profile_hash: cfg.profile_hash.clone(),
    };

    if req.force_retranslate {
        let _guard = state.translation.write_lock.lock().await;
        chapter_translations::Entity::delete_many()
            .filter(chapter_translations::Column::BookId.eq(&book_id))
            .filter(chapter_translations::Column::SpineHref.eq(&spine_href))
            .filter(chapter_translations::Column::TargetLang.eq(&cfg.target_lang))
            .filter(chapter_translations::Column::ProfileHash.eq(&cfg.profile_hash))
            .exec(&state.db)
            .await?;
        // Remove any previous flight handle so retranslate starts cleanly
        state.translation.in_flight.lock().unwrap().remove(&key);
    }

    let cached_map = load_cached_blocks_map(
        &state.db,
        &book_id,
        &spine_href,
        &cfg.target_lang,
        &cfg.profile_hash,
    )
    .await?;

    let mut initial_cached: Vec<TranslatedBlockDto> = Vec::new();
    let mut missing: Vec<TranslateInputBlock> = Vec::new();

    for sb in &source_blocks {
        if let Some(c) = cached_map.get(&sb.block_index) {
            if c.source_hash == sb.source_hash {
                initial_cached.push(c.clone());
                continue;
            }
        }
        missing.push(TranslateInputBlock {
            block_index: sb.block_index,
            source_hash: sb.source_hash.clone(),
            text: sb.text.clone(),
        });
    }

    // Fast path vs active/new flight unified into a single opaque stream type
    let active_flight = if missing.is_empty() {
        None
    } else {
        // Coalesce with any in-flight admin translation for this chapter (zero duplicate LLM calls)
        let (flight, spawned_new) = {
            let mut map = state.translation.in_flight.lock().unwrap();
            if let Some(existing) = map.get(&key) {
                (Arc::clone(existing), false)
            } else {
                let f = InFlightChapter::new(
                    spine_href.clone(),
                    total_blocks,
                    initial_cached.len(),
                );
                map.insert(key.clone(), Arc::clone(&f));
                (f, true)
            }
        };

        // Subscribe BEFORE spawning so we never miss a broadcast event
        let (already_produced, snap_completed, snap_failed, snap_finished, rx) =
            flight.subscribe_with_snapshot();

        if spawned_new {
            let svc = Arc::clone(&state.translation);
            let f_clone = Arc::clone(&flight);
            let key_clone = key.clone();
            let book_id_clone = book_id.clone();
            let book_title_clone = book.title.clone();
            let book_desc_clone = book.description.clone();
            let href_clone = spine_href.clone();
            let initial_len = initial_cached.len();
            let cached_snapshot = cached_map.clone();
            tokio::spawn(async move {
                let _ = svc
                    .execute_chapter_flight(
                        &book_id_clone,
                        &book_title_clone,
                        &book_desc_clone,
                        &href_clone,
                        &href_clone,
                        &cfg,
                        &source_blocks,
                        &cached_snapshot,
                        initial_len,
                        missing,
                        &f_clone,
                        None,
                        None,
                    )
                    .await;
                svc.in_flight.lock().unwrap().remove(&key_clone);
            });
        }

        // Merge DB cached + any blocks produced in-flight prior to our subscription
        let mut seen_indices: HashSet<i32> = initial_cached.iter().map(|b| b.block_index).collect();
        for b in already_produced {
            if seen_indices.insert(b.block_index) {
                initial_cached.push(b);
            }
        }
        initial_cached.sort_by_key(|b| b.block_index);

        Some((
            flight,
            seen_indices,
            snap_completed,
            snap_failed,
            snap_finished,
            rx,
        ))
    };

    let stream = async_stream::stream! {
        let Some((
            flight,
            mut seen_indices,
            snap_completed,
            snap_failed,
            snap_finished,
            mut rx,
        )) = active_flight else {
            let completed = initial_cached.len();
            let cached_ev = SseCachedBlocksEvent {
                spine_href: spine_href.clone(),
                total_blocks,
                blocks: initial_cached,
            };
            if let Ok(ev) = Event::default().event("cached_blocks").json_data(cached_ev) {
                yield Ok(ev);
            }
            let done_ev = SseChapterDoneEvent {
                spine_href,
                total_blocks,
                completed_blocks: completed,
                failed_blocks: 0,
                from_cache_only: true,
            };
            if let Ok(ev) = Event::default().event("done").json_data(done_ev) {
                yield Ok(ev);
            }
            return;
        };

        let cached_ev = SseCachedBlocksEvent {
            spine_href: flight.spine_href.clone(),
            total_blocks: flight.total_blocks,
            blocks: initial_cached,
        };
        if let Ok(ev) = Event::default().event("cached_blocks").json_data(cached_ev) {
            yield Ok(ev);
        }

        // If the coalesced flight finished right as we subscribed, emit terminal event immediately
        if let Some(term) = snap_finished {
            match term {
                Ok(()) => {
                    let done_ev = SseChapterDoneEvent {
                        spine_href: flight.spine_href.clone(),
                        total_blocks: flight.total_blocks,
                        completed_blocks: snap_completed,
                        failed_blocks: snap_failed,
                        from_cache_only: false,
                    };
                    if let Ok(ev) = Event::default().event("done").json_data(done_ev) {
                        yield Ok(ev);
                    }
                }
                Err(err_ev) => {
                    if let Ok(ev) = Event::default().event("error").json_data(err_ev) {
                        yield Ok(ev);
                    }
                }
            }
            return;
        }

        loop {
            match rx.recv().await {
                Ok(InFlightEvent::Batch {
                    blocks,
                    completed_blocks,
                    failed_blocks,
                }) => {
                    let fresh: Vec<TranslatedBlockDto> = blocks
                        .into_iter()
                        .filter(|b| seen_indices.insert(b.block_index))
                        .collect();
                    if !fresh.is_empty() {
                        let ev_data = SseBatchTranslatedEvent {
                            spine_href: flight.spine_href.clone(),
                            total_blocks: flight.total_blocks,
                            completed_blocks,
                            blocks: fresh,
                            failed_blocks,
                        };
                        if let Ok(ev) = Event::default().event("batch_translated").json_data(ev_data) {
                            yield Ok(ev);
                        }
                    }
                }
                Ok(InFlightEvent::Done {
                    completed_blocks,
                    failed_blocks,
                }) => {
                    let done_ev = SseChapterDoneEvent {
                        spine_href: flight.spine_href.clone(),
                        total_blocks: flight.total_blocks,
                        completed_blocks,
                        failed_blocks,
                        from_cache_only: false,
                    };
                    if let Ok(ev) = Event::default().event("done").json_data(done_ev) {
                        yield Ok(ev);
                    }
                    break;
                }
                Ok(InFlightEvent::Error(err_ev)) => {
                    if let Ok(ev) = Event::default().event("error").json_data(err_ev) {
                        yield Ok(ev);
                    }
                    break;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    };

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[utoipa::path(
    post,
    path = "/api/v1/books/{id}/lookup",
    params(("id" = String, Path, description = "Book ID")),
    request_body = LookupRequest,
    responses(
        (status = 200, description = "SSE stream emitting delta, done, error events", body = String, content_type = "text/event-stream")
    ),
    tag = "translation"
)]
pub async fn lookup_selection_sse(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<LookupRequest>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let selected = req.selected_text.trim();
    if selected.is_empty() {
        return Err(AppError::BadRequest("选中文本不能为空".to_string()));
    }

    let cfg = resolve_effective_ai_config(&state.db, &state.config.secret_key, Some(&user.id))
        .await?
        .ok_or_else(|| {
            AppError::BadRequest(
                "AI_NOT_CONFIGURED: 尚未配置 AI 接口，请在设置或管理后台配置".to_string(),
            )
        })?;

    let word_count = selected.split_whitespace().count();
    let is_sentence = word_count > 4 || selected.chars().count() > 60;
    let kind = if is_sentence {
        "sentence"
    } else {
        "word_or_phrase"
    }
    .to_string();

    let llm_req = LookupLlmRequest {
        selected_text: selected.to_string(),
        sentence_context: req.sentence_context.trim().to_string(),
        book_title: req
            .book_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&book.title)
            .to_string(),
        chapter_title: req.chapter_title.unwrap_or_default(),
        target_lang: req
            .target_lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.target_lang)
            .to_string(),
        is_sentence,
    };

    let llm = Arc::clone(&state.llm);
    let scheduler = Arc::clone(&state.translation.scheduler);

    let stream = async_stream::stream! {
        let _permit = scheduler.acquire(Priority::Interactive).await;
        match llm.stream_lookup(&cfg, llm_req).await {
            Ok(mut delta_stream) => {
                let mut full_text = String::new();
                while let Some(item) = delta_stream.next().await {
                    match item {
                        Ok(chunk) => {
                            if !chunk.is_empty() {
                                full_text.push_str(&chunk);
                                if let Ok(ev) = Event::default()
                                    .event("delta")
                                    .json_data(SseLookupDeltaEvent { text: chunk })
                                {
                                    yield Ok(ev);
                                }
                            }
                        }
                        Err(e) => {
                            if let Ok(ev) = Event::default().event("error").json_data(SseErrorEvent {
                                code: e.code().to_string(),
                                message: e.to_string(),
                                retryable: e.is_retryable(),
                                completed_blocks: 0,
                                total_blocks: 1,
                            }) {
                                yield Ok(ev);
                            }
                            return;
                        }
                    }
                }
                if let Ok(ev) = Event::default()
                    .event("done")
                    .json_data(SseLookupDoneEvent { full_text, kind })
                {
                    yield Ok(ev);
                }
            }
            Err(e) => {
                if let Ok(ev) = Event::default().event("error").json_data(SseErrorEvent {
                    code: e.code().to_string(),
                    message: e.to_string(),
                    retryable: e.is_retryable(),
                    completed_blocks: 0,
                    total_blocks: 1,
                }) {
                    yield Ok(ev);
                }
            }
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
        _ => Err(AppError::BadRequest(
            "术语状态仅支持 proposed / confirmed / locked".to_string(),
        )),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/glossary",
    params(
        ("id" = String, Path, description = "Book ID"),
        ListGlossaryQuery
    ),
    responses((status = 200, body = Vec<GlossaryEntryDto>)),
    tag = "translation"
)]
pub async fn list_glossary(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ListGlossaryQuery>,
) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let mut q = book_glossaries::Entity::find()
        .filter(book_glossaries::Column::BookId.eq(&book_id));
    if let Some(st) = query.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let valid = validate_glossary_status(st)?;
        q = q.filter(book_glossaries::Column::Status.eq(valid));
    }

    let rows = q
        .order_by_asc(book_glossaries::Column::SourceTerm)
        .all(&state.db)
        .await?;
    Ok(Json(rows.into_iter().map(GlossaryEntryDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/v1/books/{id}/glossary",
    params(("id" = String, Path, description = "Book ID")),
    request_body = CreateGlossaryRequest,
    responses((status = 200, body = GlossaryEntryDto)),
    tag = "translation"
)]
pub async fn create_glossary_entry(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let source_term = req.source_term.trim();
    let target_term = req.target_term.trim();
    if source_term.is_empty() || target_term.is_empty() {
        return Err(AppError::BadRequest("原词和译名均不能为空".to_string()));
    }
    let status = match req.status.as_deref() {
        Some(s) if !s.trim().is_empty() => validate_glossary_status(s)?,
        _ => "confirmed",
    };

    let dup = book_glossaries::Entity::find()
        .filter(book_glossaries::Column::BookId.eq(&book_id))
        .filter(book_glossaries::Column::SourceTerm.eq(source_term))
        .one(&state.db)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict("该书术语表中已存在该原词".to_string()));
    }

    let created = book_glossaries::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        book_id: Set(book_id),
        source_term: Set(source_term.to_string()),
        target_term: Set(target_term.to_string()),
        note: Set(req.note.unwrap_or_default().trim().to_string()),
        status: Set(status.to_string()),
        updated_by: Set(user.id),
        updated_at: Set(Utc::now()),
    }
    .insert(&state.db)
    .await?;

    Ok(Json(GlossaryEntryDto::from(created)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/books/{id}/glossary/{entry_id}",
    params(
        ("id" = String, Path, description = "Book ID"),
        ("entry_id" = String, Path, description = "Glossary Entry ID")
    ),
    request_body = UpdateGlossaryRequest,
    responses((status = 200, body = GlossaryEntryDto)),
    tag = "translation"
)]
pub async fn update_glossary_entry(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((book_id, entry_id)): Path<(String, String)>,
    Json(req): Json<UpdateGlossaryRequest>,
) -> AppResult<Json<GlossaryEntryDto>> {
    let existing = book_glossaries::Entity::find_by_id(&entry_id)
        .filter(book_glossaries::Column::BookId.eq(&book_id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("术语条目不存在".to_string()))?;

    let mut active: book_glossaries::ActiveModel = existing.into();
    if let Some(src) = req.source_term {
        let s = src.trim();
        if s.is_empty() {
            return Err(AppError::BadRequest("原词不能为空".to_string()));
        }
        active.source_term = Set(s.to_string());
    }
    if let Some(tgt) = req.target_term {
        let t = tgt.trim();
        if t.is_empty() {
            return Err(AppError::BadRequest("译名不能为空".to_string()));
        }
        active.target_term = Set(t.to_string());
    }
    if let Some(note) = req.note {
        active.note = Set(note.trim().to_string());
    }
    if let Some(st) = req.status {
        let valid = validate_glossary_status(&st)?;
        active.status = Set(valid.to_string());
    }
    active.updated_by = Set(user.id);
    active.updated_at = Set(Utc::now());

    let updated = active.update(&state.db).await?;
    Ok(Json(GlossaryEntryDto::from(updated)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/books/{id}/glossary/{entry_id}",
    params(
        ("id" = String, Path, description = "Book ID"),
        ("entry_id" = String, Path, description = "Glossary Entry ID")
    ),
    responses((status = 200, body = OkResponse)),
    tag = "translation"
)]
pub async fn delete_glossary_entry(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
    Path((book_id, entry_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let existing = book_glossaries::Entity::find_by_id(&entry_id)
        .filter(book_glossaries::Column::BookId.eq(&book_id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("术语条目不存在".to_string()))?;

    book_glossaries::Entity::delete_by_id(existing.id)
        .exec(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/books/{id}/glossary/extract",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = Vec<GlossaryEntryDto>)),
    tag = "admin"
)]
pub async fn extract_book_glossary(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<GlossaryEntryDto>>> {
    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let cfg = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| {
            AppError::BadRequest("尚未配置全局 AI 接口，请先在「全局 AI 接口」中配置".to_string())
        })?;

    let epub_bytes = state
        .storage
        .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let preflight = preflight_translation(&epub_bytes, &book.original_filename, &cfg.target_lang)
        .map_err(|e| AppError::internal(format!("分析书籍章节失败: {e}")))?;

    let mut chapter_blocks = Vec::new();
    for ch in &preflight.chapters {
        if ch.auto_skip {
            continue;
        }
        if let Ok(blocks) = extract_chapter_blocks(&epub_bytes, &ch.spine_href) {
            if !blocks.is_empty() {
                chapter_blocks.push(blocks);
            }
        }
    }

    let candidates = extract_proper_noun_candidates(&chapter_blocks);

    if !candidates.is_empty() {
        let permit = state
            .translation
            .scheduler
            .acquire(Priority::Interactive)
            .await;
        let llm_resp = state
            .llm
            .extract_glossary(
                &cfg,
                GlossaryExtractRequest {
                    book_title: book.title.clone(),
                    book_description: book.description.clone(),
                    target_lang: cfg.target_lang.clone(),
                    candidates,
                },
            )
            .await
            .map_err(|e| AppError::BadRequest(format!("术语预提取失败: {e}")))?;
        drop(permit);

        let extracted = parse_glossary_extraction_output(&llm_resp.raw_content);
        let existing_rows = book_glossaries::Entity::find()
            .filter(book_glossaries::Column::BookId.eq(&book_id))
            .all(&state.db)
            .await?;
        let mut existing_terms: HashSet<String> = existing_rows
            .into_iter()
            .map(|r| r.source_term.to_lowercase())
            .collect();

        let now = Utc::now();
        for term in extracted {
            if existing_terms.insert(term.source_term.to_lowercase()) {
                let _ = book_glossaries::ActiveModel {
                    id: Set(Uuid::now_v7().to_string()),
                    book_id: Set(book_id.clone()),
                    source_term: Set(term.source_term),
                    target_term: Set(term.target_term),
                    note: Set(term.note),
                    status: Set("proposed".to_string()),
                    updated_by: Set(admin.id.clone()),
                    updated_at: Set(now),
                }
                .insert(&state.db)
                .await;
            }
        }
    }

    let all_entries = book_glossaries::Entity::find()
        .filter(book_glossaries::Column::BookId.eq(&book_id))
        .order_by_asc(book_glossaries::Column::SourceTerm)
        .all(&state.db)
        .await?;

    Ok(Json(all_entries.into_iter().map(GlossaryEntryDto::from).collect()))
}

// ============================================================================
// Admin Background Translation Jobs Queue & Lifecycle Controls
// ============================================================================

async fn build_job_dto(
    db: &DatabaseConnection,
    translation: &TranslationService,
    job: translation_jobs::Model,
) -> AppResult<TranslationJobDto> {
    let book_title = books::Entity::find_by_id(&job.book_id)
        .one(db)
        .await?
        .map(|b| b.title)
        .unwrap_or_else(|| "未知书籍".to_string());
    let skipped_chapters: Vec<String> =
        serde_json::from_value(job.skipped_chapters_json).unwrap_or_default();
    let live_snap = translation.get_live_snapshot(&job.id);
    let (live, actual_input_tokens, actual_output_tokens, failed_blocks_count) = match live_snap {
        Some((p, in_tok, out_tok, failed)) => (
            Some(p),
            job.actual_input_tokens.max(in_tok),
            job.actual_output_tokens.max(out_tok),
            job.failed_blocks_count.max(failed),
        ),
        None => (
            None,
            job.actual_input_tokens,
            job.actual_output_tokens,
            job.failed_blocks_count,
        ),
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
        failed_blocks_count,
        estimated_tokens: job.estimated_tokens,
        actual_input_tokens,
        actual_output_tokens,
        pause_reason: job.pause_reason,
        error_message: job.error_message,
        created_at: job.created_at,
        updated_at: job.updated_at,
        live,
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/translation-jobs",
    params(ListTranslationJobsQuery),
    responses((status = 200, body = Vec<TranslationJobDto>)),
    tag = "admin"
)]
pub async fn list_translation_jobs(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ListTranslationJobsQuery>,
) -> AppResult<Json<Vec<TranslationJobDto>>> {
    let mut q = translation_jobs::Entity::find();
    if let Some(book_id) = query.book_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        q = q.filter(translation_jobs::Column::BookId.eq(book_id));
    }
    let rows = q
        .order_by_desc(translation_jobs::Column::CreatedAt)
        .all(&state.db)
        .await?;

    let book_ids: Vec<String> = rows.iter().map(|r| r.book_id.clone()).collect();
    let book_list = if book_ids.is_empty() {
        Vec::new()
    } else {
        books::Entity::find()
            .filter(books::Column::Id.is_in(book_ids))
            .all(&state.db)
            .await?
    };
    let titles: HashMap<String, String> =
        book_list.into_iter().map(|b| (b.id, b.title)).collect();

    let dtos = rows
        .into_iter()
        .map(|job| {
            let skipped_chapters: Vec<String> =
                serde_json::from_value(job.skipped_chapters_json).unwrap_or_default();
            let live_snap = state.translation.get_live_snapshot(&job.id);
            let (live, actual_input_tokens, actual_output_tokens, failed_blocks_count) =
                match live_snap {
                    Some((p, in_tok, out_tok, failed)) => (
                        Some(p),
                        job.actual_input_tokens.max(in_tok),
                        job.actual_output_tokens.max(out_tok),
                        job.failed_blocks_count.max(failed),
                    ),
                    None => (
                        None,
                        job.actual_input_tokens,
                        job.actual_output_tokens,
                        job.failed_blocks_count,
                    ),
                };
            TranslationJobDto {
                book_title: titles
                    .get(&job.book_id)
                    .cloned()
                    .unwrap_or_else(|| "未知书籍".to_string()),
                id: job.id,
                book_id: job.book_id,
                requested_by: job.requested_by,
                target_lang: job.target_lang,
                profile_hash: job.profile_hash,
                status: job.status,
                total_chapters: job.total_chapters,
                completed_chapters: job.completed_chapters,
                skipped_chapters,
                failed_blocks_count,
                estimated_tokens: job.estimated_tokens,
                actual_input_tokens,
                actual_output_tokens,
                pause_reason: job.pause_reason,
                error_message: job.error_message,
                created_at: job.created_at,
                updated_at: job.updated_at,
                live,
            }
        })
        .collect();

    Ok(Json(dtos))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/translation-jobs",
    request_body = CreateTranslationJobRequest,
    responses((status = 200, body = TranslationJobDto)),
    tag = "admin"
)]
pub async fn create_translation_job(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Json(req): Json<CreateTranslationJobRequest>,
) -> AppResult<Json<TranslationJobDto>> {
    let book = books::Entity::find_by_id(&req.book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let cfg = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| {
            AppError::BadRequest("尚未配置全局 AI 接口，请先在「全局 AI 接口」中配置".to_string())
        })?;

    let target_lang = req
        .target_lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.target_lang)
        .to_string();

    let profile_hash =
        crate::llm::compute_profile_hash(&target_lang, &cfg.translate_model, cfg.prompt_version);

    let existing_active = translation_jobs::Entity::find()
        .filter(translation_jobs::Column::BookId.eq(&book.id))
        .filter(translation_jobs::Column::ProfileHash.eq(&profile_hash))
        .filter(translation_jobs::Column::Status.is_in(["queued", "running", "paused"]))
        .one(&state.db)
        .await?;
    if existing_active.is_some() {
        return Err(AppError::Conflict(
            "该书籍已有进行中或已暂停的后台翻译任务，请直接恢复或取消原任务".to_string(),
        ));
    }

    let epub_bytes = state
        .storage
        .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let preflight = preflight_translation(&epub_bytes, &book.original_filename, &target_lang)
        .map_err(|e| AppError::internal(format!("入库体检失败: {e}")))?;

    if preflight.same_language && !req.allow_same_language {
        return Err(AppError::BadRequest(format!(
            "探测到正文语种（{}）与目标语种（{}）一致，已自动防呆跳过翻译",
            preflight.detected_language_label, target_lang
        )));
    }

    let skipped_chapters: Vec<String> = match req.target_chapters {
        Some(targets) if !targets.is_empty() => {
            let target_set: HashSet<String> =
                targets.into_iter().map(|h| normalize_href(&h)).collect();
            preflight
                .chapters
                .iter()
                .filter(|c| !target_set.contains(&normalize_href(&c.spine_href)))
                .map(|c| c.spine_href.clone())
                .collect()
        }
        _ => match req.skipped_chapters {
            Some(custom) => custom,
            None => preflight
                .chapters
                .iter()
                .filter(|c| c.auto_skip)
                .map(|c| c.spine_href.clone())
                .collect(),
        },
    };
    let skipped_set: HashSet<&str> = skipped_chapters.iter().map(String::as_str).collect();
    let target_hrefs: Vec<String> = preflight
        .chapters
        .iter()
        .filter(|c| c.block_count > 0 && !skipped_set.contains(c.spine_href.as_str()))
        .map(|c| c.spine_href.clone())
        .collect();
    let total_chapters = target_hrefs.len() as i32;

    if total_chapters == 0 {
        return Err(AppError::BadRequest("没有需要翻译的正文章节".to_string()));
    }

    // 1 book = 1 translation record: prune completed/cancelled historical job rows for this book
    {
        let _guard = state.translation.write_lock.lock().await;
        translation_jobs::Entity::delete_many()
            .filter(translation_jobs::Column::BookId.eq(&book.id))
            .filter(translation_jobs::Column::Status.is_in([
                "completed",
                "completed_with_errors",
                "cancelled",
            ]))
            .exec(&state.db)
            .await?;
    }

    if req.force_retranslate {
        let _guard = state.translation.write_lock.lock().await;
        chapter_translations::Entity::delete_many()
            .filter(chapter_translations::Column::BookId.eq(&book.id))
            .filter(chapter_translations::Column::TargetLang.eq(&target_lang))
            .filter(chapter_translations::Column::ProfileHash.eq(&profile_hash))
            .filter(chapter_translations::Column::SpineHref.is_in(target_hrefs.iter().cloned()))
            .exec(&state.db)
            .await?;
        let mut inflight = state.translation.in_flight.lock().unwrap();
        for href in &target_hrefs {
            state.translation.clear_chapter_failures(&book.id, href);
            inflight.remove(&FlightKey {
                book_id: book.id.clone(),
                spine_href: href.clone(),
                target_lang: target_lang.clone(),
                profile_hash: profile_hash.clone(),
            });
        }
    }

    let estimated_tokens =
        ((preflight.estimated_tokens_min + preflight.estimated_tokens_max) / 2) as i32;

    let now = Utc::now();
    let created = translation_jobs::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        book_id: Set(book.id),
        requested_by: Set(admin.id),
        target_lang: Set(target_lang),
        profile_hash: Set(profile_hash),
        status: Set("queued".to_string()),
        total_chapters: Set(total_chapters),
        completed_chapters: Set(0),
        skipped_chapters_json: Set(serde_json::to_value(&skipped_chapters).unwrap_or_default()),
        failed_blocks_count: Set(0),
        estimated_tokens: Set(estimated_tokens),
        actual_input_tokens: Set(0),
        actual_output_tokens: Set(0),
        pause_reason: Set(None),
        error_message: Set(None),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    state.translation.ensure_worker_started();
    state.translation.wake_worker();

    Ok(Json(
        build_job_dto(&state.db, &state.translation, created).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/translation-jobs/{id}/pause",
    params(("id" = String, Path, description = "Translation Job ID")),
    responses((status = 200, body = TranslationJobDto)),
    tag = "admin"
)]
pub async fn pause_translation_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let _guard = state.translation.write_lock.lock().await;
    let job = translation_jobs::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".to_string()))?;

    if !matches!(job.status.as_str(), "queued" | "running" | "pending_glossary") {
        return Err(AppError::BadRequest(format!(
            "当前状态（{}）无法暂停",
            job.status
        )));
    }

    state.translation.signal_job_stop(&id);
    state
        .translation
        .finish_live_job(&id, false, Some("管理员手动暂停".to_string()));
    let mut active: translation_jobs::ActiveModel = job.into();
    active.status = Set("paused".to_string());
    active.pause_reason = Set(Some("管理员手动暂停".to_string()));
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;
    drop(_guard);

    Ok(Json(
        build_job_dto(&state.db, &state.translation, updated).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/translation-jobs/{id}/resume",
    params(("id" = String, Path, description = "Translation Job ID")),
    responses((status = 200, body = TranslationJobDto)),
    tag = "admin"
)]
pub async fn resume_translation_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let job = translation_jobs::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".to_string()))?;

    if !matches!(job.status.as_str(), "paused" | "pending_glossary") {
        return Err(AppError::BadRequest(format!(
            "当前状态（{}）无需恢复",
            job.status
        )));
    }

    let mut active: translation_jobs::ActiveModel = job.into();
    active.status = Set("queued".to_string());
    active.pause_reason = Set(None);
    active.error_message = Set(None);
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    state.translation.ensure_worker_started();
    state.translation.wake_worker();

    Ok(Json(
        build_job_dto(&state.db, &state.translation, updated).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/translation-jobs/{id}/cancel",
    params(("id" = String, Path, description = "Translation Job ID")),
    responses((status = 200, body = TranslationJobDto)),
    tag = "admin"
)]
pub async fn cancel_translation_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let _guard = state.translation.write_lock.lock().await;
    let job = translation_jobs::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".to_string()))?;

    if matches!(job.status.as_str(), "completed" | "cancelled") {
        return Err(AppError::BadRequest("任务已结束，无需取消".to_string()));
    }

    state.translation.signal_job_stop(&id);
    state
        .translation
        .finish_live_job(&id, true, Some("管理员已取消".to_string()));
    let mut active: translation_jobs::ActiveModel = job.into();
    active.status = Set("cancelled".to_string());
    active.pause_reason = Set(Some("管理员已取消".to_string()));
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;
    drop(_guard);

    Ok(Json(
        build_job_dto(&state.db, &state.translation, updated).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/translation-jobs/{id}/retry-failed",
    params(("id" = String, Path, description = "Translation Job ID")),
    responses((status = 200, body = TranslationJobDto)),
    tag = "admin"
)]
pub async fn retry_failed_translation_job(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<TranslationJobDto>> {
    let job = translation_jobs::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("翻译任务不存在".to_string()))?;

    if !matches!(job.status.as_str(), "completed_with_errors" | "paused") {
        return Err(AppError::BadRequest(format!(
            "仅支持对 completed_with_errors 或 paused 状态任务重试失败块（当前：{}）",
            job.status
        )));
    }

    let mut active: translation_jobs::ActiveModel = job.into();
    active.status = Set("queued".to_string());
    active.failed_blocks_count = Set(0);
    active.pause_reason = Set(None);
    active.error_message = Set(None);
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    state.translation.ensure_worker_started();
    state.translation.wake_worker();

    Ok(Json(
        build_job_dto(&state.db, &state.translation, updated).await?,
    ))
}

// ============================================================================
// Book-Centric Admin Translation Workbench, Proofing & Contextual Block Retry
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/admin/books/{id}/translation-workbench",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = AdminBookWorkbenchDto)),
    tag = "admin"
)]
pub async fn get_book_translation_workbench(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<AdminBookWorkbenchDto>> {
    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let target_lang = global_cfg
        .as_ref()
        .map(|c| c.target_lang.clone())
        .unwrap_or_else(|| "zh-CN".to_string());

    let preflight = state
        .translation
        .get_or_compute_preflight(&book, &target_lang)
        .await?;

    // Fetch cached translated `(spine_href, block_index, source_hash)` triples so stale
    // cache rows (e.g. after extractor normalization fixes) accurately surface as missing.
    let mut cached_by_href: HashMap<String, HashMap<i32, HashSet<String>>> = HashMap::new();
    let cached_triples: Vec<(String, i32, String)> = match &global_cfg {
        Some(cfg) => chapter_translations::Entity::find()
            .select_only()
            .column(chapter_translations::Column::SpineHref)
            .column(chapter_translations::Column::BlockIndex)
            .column(chapter_translations::Column::SourceHash)
            .filter(chapter_translations::Column::BookId.eq(&book.id))
            .filter(chapter_translations::Column::TargetLang.eq(&cfg.target_lang))
            .filter(chapter_translations::Column::ProfileHash.eq(&cfg.profile_hash))
            .into_tuple()
            .all(&state.db)
            .await?,
        None => chapter_translations::Entity::find()
            .select_only()
            .column(chapter_translations::Column::SpineHref)
            .column(chapter_translations::Column::BlockIndex)
            .column(chapter_translations::Column::SourceHash)
            .filter(chapter_translations::Column::BookId.eq(&book.id))
            .into_tuple()
            .all(&state.db)
            .await?,
    };
    for (href, idx, source_hash) in cached_triples {
        cached_by_href
            .entry(href)
            .or_default()
            .entry(idx)
            .or_default()
            .insert(source_hash);
    }

    // Glossary counts
    let glossary_rows = book_glossaries::Entity::find()
        .select_only()
        .column(book_glossaries::Column::Status)
        .filter(book_glossaries::Column::BookId.eq(&book.id))
        .into_tuple::<String>()
        .all(&state.db)
        .await?;
    let mut glossary_counts = GlossaryCountsDto {
        total: glossary_rows.len() as i32,
        locked: 0,
        confirmed: 0,
        proposed: 0,
    };
    for st in glossary_rows {
        match st.as_str() {
            "locked" => glossary_counts.locked += 1,
            "confirmed" => glossary_counts.confirmed += 1,
            _ => glossary_counts.proposed += 1,
        }
    }

    // Latest single job for this book (active/paused first, else most recently updated)
    let latest_job_model = translation_jobs::Entity::find()
        .filter(translation_jobs::Column::BookId.eq(&book.id))
        .order_by_desc(translation_jobs::Column::UpdatedAt)
        .one(&state.db)
        .await?;
    let active_job = match latest_job_model {
        Some(m) => Some(build_job_dto(&state.db, &state.translation, m).await?),
        None => None,
    };

    let running_href = active_job
        .as_ref()
        .filter(|j| j.status == "running")
        .and_then(|j| j.live.as_ref())
        .and_then(|l| l.current_chapter_href.clone());

    let mut chapters = Vec::with_capacity(preflight.chapters.len());
    let mut total_body_chapters = 0i32;
    let mut completed_chapters = 0i32;
    let mut total_blocks = 0i32;
    let mut completed_blocks = 0i32;
    let mut failed_blocks_count = 0i32;

    for ch in &preflight.chapters {
        if ch.auto_skip || ch.block_count == 0 {
            chapters.push(AdminWorkbenchChapterDto {
                spine_href: ch.spine_href.clone(),
                title: ch.title.clone(),
                auto_skip: true,
                skip_reason: ch.skip_reason.clone(),
                status: "skip".to_string(),
                total_blocks: 0,
                completed_blocks: 0,
                batching_blocks: 0,
                failed_blocks: 0,
                block_states: Vec::new(),
            });
            continue;
        }

        let cached_map = cached_by_href.get(&ch.spine_href);
        let batching_set = state
            .translation
            .get_active_batch_blocks(&book.id, &ch.spine_href);
        let failed_map = state
            .translation
            .get_chapter_failures(&book.id, &ch.spine_href);

        let mut block_states = Vec::with_capacity(ch.block_count);
        let mut ch_done = 0i32;
        let mut ch_batching = 0i32;
        let mut ch_failed = 0i32;

        for idx in 0..(ch.block_count as i32) {
            let expected_hash = ch.block_hashes.get(idx as usize).map(String::as_str);
            let is_cached = cached_map
                .and_then(|m| m.get(&idx))
                .is_some_and(|hashes| match expected_hash {
                    Some(eh) => hashes.contains(eh),
                    None => !hashes.is_empty(),
                });
            if is_cached {
                block_states.push(1);
                ch_done += 1;
            } else if batching_set.contains(&idx) {
                block_states.push(2);
                ch_batching += 1;
            } else if failed_map.contains_key(&idx) {
                block_states.push(3);
                ch_failed += 1;
            } else {
                block_states.push(0);
            }
        }

        let ch_total = ch.block_count as i32;
        let is_running_ch = ch_batching > 0
            || running_href
                .as_deref()
                .is_some_and(|h| h == ch.spine_href.as_str());
        let ch_status = if is_running_ch {
            "running"
        } else if ch_done >= ch_total && ch_failed == 0 {
            "completed"
        } else if ch_done > 0 || ch_failed > 0 {
            "partial"
        } else {
            "untranslated"
        };

        total_body_chapters += 1;
        if ch_status == "completed" {
            completed_chapters += 1;
        }
        total_blocks += ch_total;
        completed_blocks += ch_done;
        failed_blocks_count += ch_failed;

        chapters.push(AdminWorkbenchChapterDto {
            spine_href: ch.spine_href.clone(),
            title: ch.title.clone(),
            auto_skip: false,
            skip_reason: None,
            status: ch_status.to_string(),
            total_blocks: ch_total,
            completed_blocks: ch_done,
            batching_blocks: ch_batching,
            failed_blocks: ch_failed,
            block_states,
        });
    }

    let book_status = match active_job.as_ref().map(|j| j.status.as_str()) {
        Some("running") | Some("queued") => "running",
        Some("paused") => "paused",
        _ if total_body_chapters > 0
            && completed_chapters >= total_body_chapters
            && failed_blocks_count == 0 =>
        {
            "ready"
        }
        _ if completed_blocks > 0 || failed_blocks_count > 0 => "partial",
        _ => "untranslated",
    };

    let (actual_input_tokens, actual_output_tokens, blocks_per_minute, eta_seconds) =
        match &active_job {
            Some(j) => (
                j.actual_input_tokens,
                j.actual_output_tokens,
                j.live.as_ref().map(|l| l.blocks_per_minute).unwrap_or(0.0),
                j.live.as_ref().and_then(|l| l.eta_seconds),
            ),
            None => (0, 0, 0.0, None),
        };

    let estimated_tokens =
        ((preflight.estimated_tokens_min + preflight.estimated_tokens_max) / 2) as i32;

    Ok(Json(AdminBookWorkbenchDto {
        book_id: book.id,
        title: book.title,
        authors: book.authors,
        language: book.language,
        description: book.description,
        detected_language_label: preflight.detected_language_label,
        same_language: preflight.same_language,
        ai_configured: global_cfg.is_some(),
        target_lang,
        translate_model: global_cfg.as_ref().map(|c| c.translate_model.clone()),
        system_prompt: global_cfg.and_then(|c| c.system_prompt),
        batch_size: MAX_BLOCKS_PER_BATCH as i32,
        estimated_tokens,
        status: book_status.to_string(),
        active_job,
        glossary_counts,
        total_body_chapters,
        completed_chapters,
        total_blocks,
        completed_blocks,
        failed_blocks_count,
        actual_input_tokens,
        actual_output_tokens,
        blocks_per_minute,
        eta_seconds,
        chapters,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/books/{id}/chapters/proof",
    params(
        ("id" = String, Path, description = "Book ID"),
        ChapterTranslationsQuery
    ),
    responses((status = 200, body = AdminChapterProofDto)),
    tag = "admin"
)]
pub async fn get_chapter_proof(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterTranslationsQuery>,
) -> AppResult<Json<AdminChapterProofDto>> {
    let spine_href = normalize_href(&query.href);
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("缺少章节参数 href".to_string()));
    }

    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let epub_bytes = state
        .storage
        .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let source_blocks = extract_chapter_blocks(&epub_bytes, &spine_href)
        .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))?;

    let global_cfg = resolve_global_ai_config(&state.db, &state.config.secret_key).await?;
    let target_lang = global_cfg
        .as_ref()
        .map(|c| c.target_lang.clone())
        .unwrap_or_else(|| "zh-CN".to_string());
    let title = state
        .translation
        .get_or_compute_preflight(&book, &target_lang)
        .await
        .ok()
        .and_then(|p| {
            p.chapters
                .into_iter()
                .find(|c| normalize_href(&c.spine_href) == spine_href)
                .map(|c| c.title)
        })
        .unwrap_or_else(|| spine_href.clone());

    let cached_map: HashMap<i32, TranslatedBlockDto> = match &global_cfg {
        Some(cfg) => {
            load_cached_blocks_map(
                &state.db,
                &book.id,
                &spine_href,
                &cfg.target_lang,
                &cfg.profile_hash,
            )
            .await?
        }
        None => {
            let rows = chapter_translations::Entity::find()
                .filter(chapter_translations::Column::BookId.eq(&book.id))
                .filter(chapter_translations::Column::SpineHref.eq(&spine_href))
                .order_by_asc(chapter_translations::Column::BlockIndex)
                .all(&state.db)
                .await?;
            let mut m = HashMap::new();
            for r in rows {
                m.entry(r.block_index).or_insert(TranslatedBlockDto {
                    block_index: r.block_index,
                    source_hash: r.source_hash,
                    translated_text: r.translated_text,
                });
            }
            m
        }
    };

    let batching_set = state
        .translation
        .get_active_batch_blocks(&book.id, &spine_href);
    let failed_map = state
        .translation
        .get_chapter_failures(&book.id, &spine_href);

    let mut paragraphs = Vec::with_capacity(source_blocks.len());
    let mut completed_blocks = 0i32;
    let mut batching_blocks = 0i32;
    let mut failed_blocks = 0i32;

    for sb in source_blocks {
        if let Some(c) = cached_map.get(&sb.block_index) {
            if c.source_hash == sb.source_hash {
                completed_blocks += 1;
                paragraphs.push(AdminProofParagraphDto {
                    block_index: sb.block_index,
                    source: sb.text,
                    translated: Some(c.translated_text.clone()),
                    status: "translated".to_string(),
                    error_reason: None,
                });
                continue;
            }
        }
        if batching_set.contains(&sb.block_index) {
            batching_blocks += 1;
            paragraphs.push(AdminProofParagraphDto {
                block_index: sb.block_index,
                source: sb.text,
                translated: None,
                status: "batching".to_string(),
                error_reason: None,
            });
        } else if let Some(reason) = failed_map.get(&sb.block_index) {
            failed_blocks += 1;
            paragraphs.push(AdminProofParagraphDto {
                block_index: sb.block_index,
                source: sb.text,
                translated: None,
                status: "failed".to_string(),
                error_reason: Some(reason.clone()),
            });
        } else {
            paragraphs.push(AdminProofParagraphDto {
                block_index: sb.block_index,
                source: sb.text,
                translated: None,
                status: "pending".to_string(),
                error_reason: None,
            });
        }
    }

    Ok(Json(AdminChapterProofDto {
        book_id: book.id,
        spine_href,
        title,
        total_blocks: paragraphs.len() as i32,
        completed_blocks,
        batching_blocks,
        failed_blocks,
        paragraphs,
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/admin/books/{id}/chapters/retry-block",
    params(("id" = String, Path, description = "Book ID")),
    request_body = RetryBlockRequest,
    responses((status = 200, body = AdminProofParagraphDto)),
    tag = "admin"
)]
pub async fn retry_chapter_block(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(book_id): Path<String>,
    Json(req): Json<RetryBlockRequest>,
) -> AppResult<Json<AdminProofParagraphDto>> {
    let spine_href = normalize_href(&req.spine_href);
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("spine_href 不能为空".to_string()));
    }

    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let cfg = resolve_global_ai_config(&state.db, &state.config.secret_key)
        .await?
        .ok_or_else(|| {
            AppError::BadRequest("尚未配置全局 AI 接口，请先在「全局 AI」中配置".to_string())
        })?;

    let epub_bytes = state
        .storage
        .get_bytes(BlobKind::Book, &format!("{}.epub", book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let source_blocks = extract_chapter_blocks(&epub_bytes, &spine_href)
        .map_err(|e| AppError::BadRequest(format!("章节不存在或解析失败: {e}")))?;

    let target_block = source_blocks
        .iter()
        .find(|b| b.block_index == req.block_index)
        .ok_or_else(|| AppError::NotFound("段落不存在".to_string()))?;

    let chapter_title = state
        .translation
        .get_or_compute_preflight(&book, &cfg.target_lang)
        .await
        .ok()
        .and_then(|p| {
            p.chapters
                .into_iter()
                .find(|c| normalize_href(&c.spine_href) == spine_href)
                .map(|c| c.title)
        })
        .unwrap_or_else(|| spine_href.clone());

    let cached_map = load_cached_blocks_map(
        &state.db,
        &book.id,
        &spine_href,
        &cfg.target_lang,
        &cfg.profile_hash,
    )
    .await?;
    let translated_by_idx: HashMap<i32, String> = cached_map
        .into_iter()
        .map(|(k, v)| (k, v.translated_text))
        .collect();

    let glossary_rows = book_glossaries::Entity::find()
        .filter(book_glossaries::Column::BookId.eq(&book.id))
        .filter(book_glossaries::Column::Status.is_in(["confirmed", "locked"]))
        .all(&state.db)
        .await?;
    let glossary: Vec<GlossaryPromptEntry> = glossary_rows
        .into_iter()
        .map(|g| GlossaryPromptEntry {
            source_term: g.source_term,
            target_term: g.target_term,
            note: g.note,
            locked: g.status == "locked",
        })
        .collect();

    // Always inject surrounding 3 preceding translated paragraphs + 1 following source lookahead
    let batch_ctx = build_surrounding_context(
        &source_blocks,
        &translated_by_idx,
        target_block.block_index,
        target_block.block_index,
        &book.title,
        &book.description,
        &chapter_title,
    );

    let input = vec![TranslateInputBlock {
        block_index: target_block.block_index,
        source_hash: target_block.source_hash.clone(),
        text: target_block.text.clone(),
    }];

    let permit = state
        .translation
        .scheduler
        .acquire(Priority::Interactive)
        .await;
    let outcome = translate_batch_with_bisection(
        state.llm.as_ref(),
        &cfg,
        &input,
        &glossary,
        &batch_ctx,
        &state.translation.bisection_opts,
    )
    .await
    .map_err(|e| AppError::BadRequest(format!("重试翻译失败: {e}")))?;
    drop(permit);

    if let Some(text) = outcome.translated.get(&target_block.block_index) {
        let dto = TranslatedBlockDto {
            block_index: target_block.block_index,
            source_hash: target_block.source_hash.clone(),
            translated_text: text.clone(),
        };
        persist_translated_blocks(
            &state.db,
            &state.translation.write_lock,
            &book.id,
            &spine_href,
            &cfg.target_lang,
            &cfg.profile_hash,
            &[dto],
        )
        .await
        .map_err(|e| AppError::internal(format!("写入译文失败: {e}")))?;
        state
            .translation
            .clear_block_failures(&book.id, &spine_href, &[target_block.block_index]);

        return Ok(Json(AdminProofParagraphDto {
            block_index: target_block.block_index,
            source: target_block.text.clone(),
            translated: Some(text.clone()),
            status: "translated".to_string(),
            error_reason: None,
        }));
    }

    let reason = outcome
        .failed
        .first()
        .map(|f| f.reason.clone())
        .unwrap_or_else(|| "模型未返回有效译文".to_string());
    state.translation.record_block_failures(
        &book.id,
        &spine_href,
        &[(target_block.block_index, reason.clone())],
    );

    Ok(Json(AdminProofParagraphDto {
        block_index: target_block.block_index,
        source: target_block.text.clone(),
        translated: None,
        status: "failed".to_string(),
        error_reason: Some(reason),
    }))
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn priority_scheduler_strictly_preempts_background_with_interactive() {
        let sched = PriorityScheduler::new(1);
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        // Hold the sole concurrency slot
        let hold = sched.acquire(Priority::Background).await;

        let s1 = Arc::clone(&sched);
        let o1 = Arc::clone(&order);
        let bg_task = tokio::spawn(async move {
            let _p = s1.acquire(Priority::Background).await;
            o1.lock().unwrap().push("bg");
        });

        // Give bg_task a moment to enqueue first
        tokio::time::sleep(Duration::from_millis(15)).await;

        let s2 = Arc::clone(&sched);
        let o2 = Arc::clone(&order);
        let fg_task = tokio::spawn(async move {
            let _p = s2.acquire(Priority::Interactive).await;
            o2.lock().unwrap().push("interactive");
        });

        tokio::time::sleep(Duration::from_millis(15)).await;

        // Release slot -> Interactive MUST wake before Background despite arriving later!
        drop(hold);
        fg_task.await.unwrap();
        bg_task.await.unwrap();

        assert_eq!(*order.lock().unwrap(), vec!["interactive", "bg"]);
    }

    #[test]
    fn proper_noun_candidate_scanner_extracts_names_and_ignores_stopwords() {
        let blocks = vec![vec![
            TranslatableBlock {
                block_index: 0,
                source_hash: "a".to_string(),
                text: "Before dawn broke over Solis Basin, Mira met Master Vaelen at the observatory.".to_string(),
            },
            TranslatableBlock {
                block_index: 1,
                source_hash: "b".to_string(),
                text: "The wind from Solis Basin reminded Mira of Master Vaelen's warning.".to_string(),
            },
        ]];
        let cands = extract_proper_noun_candidates(&blocks);
        let terms: Vec<&str> = cands.iter().map(|c| c.term.as_str()).collect();
        assert!(terms.contains(&"Solis Basin"), "got: {terms:?}");
        assert!(terms.contains(&"Master Vaelen"), "got: {terms:?}");
        assert!(terms.contains(&"Mira"), "got: {terms:?}");
        assert!(!terms.contains(&"Before"), "stopword leaked: {terms:?}");
        assert!(!terms.contains(&"The"), "stopword leaked: {terms:?}");
    }

    #[test]
    fn estimate_tokens_weights_ascii_and_cjk_differently() {
        let en = "The wind from Solis Basin reminded Mira of Master Vaelen's warning.";
        let en_tokens = estimate_tokens(en);
        // 67 ASCII chars -> ~17-18 estimated tokens (~4 chars/token)
        assert!((15..=20).contains(&en_tokens), "got: {en_tokens}");

        let zh = "来自索利斯盆地的风让米拉想起了瓦伦大师的警告。";
        let zh_tokens = estimate_tokens(zh);
        // 23 CJK chars -> 23 estimated tokens (conservative ~1 char/token)
        assert_eq!(zh_tokens, zh.chars().count());
    }

    #[test]
    fn split_into_batches_keeps_long_paragraphs_grouped_and_merges_orphan_tail() {
        // 5 long English paragraphs (~1100 ASCII chars each = ~1415 est tokens) must fit in 1 batch
        let long_paras: Vec<TranslateInputBlock> = (0..5)
            .map(|i| TranslateInputBlock {
                block_index: i,
                source_hash: format!("h{i}"),
                text: "a".repeat(1100),
            })
            .collect();
        let batches = split_into_batches(long_paras);
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].len(), 5);

        // CJK chapters split at ~1600 CJK chars (not 6500 CJK chars!)
        let cjk_paras: Vec<TranslateInputBlock> = (0..6)
            .map(|i| TranslateInputBlock {
                block_index: i,
                source_hash: format!("c{i}"),
                text: "汉".repeat(500),
            })
            .collect();
        let cjk_batches = split_into_batches(cjk_paras);
        assert_eq!(cjk_batches.len(), 2);
        assert_eq!(cjk_batches[0].len(), 3);
        assert_eq!(cjk_batches[1].len(), 3);

        // 25 short paragraphs: 1-block orphan tail folds into batch 1 (24 + 1 <= 26)
        let short_paras: Vec<TranslateInputBlock> = (0..25)
            .map(|i| TranslateInputBlock {
                block_index: i,
                source_hash: format!("s{i}"),
                text: "A short literary sentence.".to_string(),
            })
            .collect();
        let short_batches = split_into_batches(short_paras);
        assert_eq!(short_batches.len(), 1);
        assert_eq!(short_batches[0].len(), 25);

        // 50 tiny dialogue lines hit MAX_BLOCKS_PER_BATCH (24) safety fuse instead of cramming into 1 batch
        let dialogue: Vec<TranslateInputBlock> = (0..50)
            .map(|i| TranslateInputBlock {
                block_index: i,
                source_hash: format!("d{i}"),
                text: "Yes.".to_string(),
            })
            .collect();
        let dialogue_batches = split_into_batches(dialogue);
        assert_eq!(dialogue_batches.len(), 2);
        assert_eq!(dialogue_batches[0].len(), 24);
        assert_eq!(dialogue_batches[1].len(), 26);
    }
}
