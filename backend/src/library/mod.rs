use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::db::{ensure_book_exists, DbPool};
use crate::epub::{self, compute_sha256, TocItem};
use crate::error::{AppError, AppResult};
use crate::llm::resolve_target_lang;
use crate::state::AppState;
use crate::storage::{epub_file_name, BookRef, BookTranslationDoc, OpfSidecar};
use crate::translation::BookTranslationProgressDto;

#[derive(Debug, Clone, FromRow)]
pub struct BookRow {
    pub id: String,
    pub storage_dir: String,
    pub epub_filename: String,
    pub cover_filename: Option<String>,
    pub original_filename: String,
    pub file_size: i64,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub chapter_count: i32,
    pub created_at: DateTime<Utc>,
}

impl BookRow {
    pub fn as_ref(&self) -> BookRef<'_> {
        BookRef {
            id: &self.id,
            storage_dir: &self.storage_dir,
            epub_filename: &self.epub_filename,
            cover_filename: self.cover_filename.as_deref(),
        }
    }

    pub fn opf_sidecar(&self) -> OpfSidecar<'_> {
        OpfSidecar {
            id: &self.id,
            title: &self.title,
            authors: &self.authors,
            language: &self.language,
            description: &self.description,
            publisher: &self.publisher,
            isbn: &self.isbn,
            created_at: self.created_at,
            cover_filename: self.cover_filename.as_deref(),
        }
    }
}

pub async fn load_book(db: &DbPool, id: &str) -> AppResult<BookRow> {
    sqlx::query_as("SELECT * FROM books WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".into()))
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ReadingStateDto {
    pub status: String,
    pub anchor: Option<String>,
    pub spine_href: Option<String>,
    pub progression: f64,
    pub total_progression: f64,
    pub bilingual_mode: String,
}

impl Default for ReadingStateDto {
    fn default() -> Self {
        Self {
            status: "unread".into(), anchor: None, spine_href: None,
            progression: 0.0, total_progression: 0.0, bilingual_mode: "original".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BookSummaryDto {
    pub id: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub cover_url: Option<String>,
    pub chapter_count: i32,
    pub cached_chapters_count: usize,
    pub active_translation_job: Option<BookTranslationProgressDto>,
    pub state: ReadingStateDto,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookDetailDto {
    #[serde(flatten)]
    pub summary: BookSummaryDto,
    pub file_size: i64,
    pub original_filename: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub cached_spine_hrefs: Vec<String>,
    pub highlights_count: u64,
    pub glossary_count: u64,
    pub toc: Vec<TocItem>,
}

#[derive(Debug, Serialize)]
pub struct StatusCounts {
    pub all: usize,
    pub reading: usize,
    pub unread: usize,
    pub finished: usize,
}

#[derive(Debug, Serialize)]
pub struct BookListResponse {
    pub items: Vec<BookSummaryDto>,
    pub status_counts: StatusCounts,
}

#[derive(Debug, Deserialize)]
pub struct ListBooksQuery {
    pub status: Option<String>,
    pub lang: Option<String>,
    pub q: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct UploadedBookResult {
    pub id: String,
    pub duplicate: bool,
}

#[derive(Debug, Serialize)]
pub struct UploadBooksResponse {
    pub results: Vec<UploadedBookResult>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateBookRequest {
    pub title: Option<String>,
    pub authors: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub publisher: Option<String>,
    pub isbn: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateReadingStateRequest {
    pub status: Option<String>,
    pub anchor: Option<String>,
    pub spine_href: Option<String>,
    pub progression: Option<f64>,
    pub total_progression: Option<f64>,
    pub bilingual_mode: Option<String>,
}

#[derive(FromRow)]
struct UserBookStateRow {
    book_id: String,
    last_read_at: Option<DateTime<Utc>>,
    #[sqlx(flatten)]
    state: ReadingStateDto,
}

fn to_book_summary(
    state: &AppState,
    b: BookRow,
    doc: &BookTranslationDoc,
    active_translation_job: Option<BookTranslationProgressDto>,
    reading_state: ReadingStateDto,
) -> BookSummaryDto {
    BookSummaryDto {
        cover_url: state.storage.cover_url(b.as_ref()),
        cached_chapters_count: doc.chapters.values().filter(|v| !v.is_empty()).count(),
        active_translation_job,
        state: reading_state,
        id: b.id, title: b.title, authors: b.authors, language: b.language, chapter_count: b.chapter_count,
    }
}

// ============================================================================
// Admin Book Upload, Metadata & Delete
// ============================================================================

pub async fn upload_books(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    mut multipart: Multipart,
) -> AppResult<Json<UploadBooksResponse>> {
    let mut results = Vec::new();
    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::BadRequest(format!("读取上传表单失败: {e}")))? {
        let filename = field.file_name().map(str::to_string).unwrap_or_else(|| "upload.epub".into());
        if !filename.to_ascii_lowercase().ends_with(".epub") {
            return Err(AppError::BadRequest(format!("MVP 仅支持标准 .epub 格式，不支持文件：{filename}")));
        }
        let bytes = field.bytes().await.map_err(|e| AppError::BadRequest(format!("读取文件字节失败: {e}")))?;
        if bytes.is_empty() { return Err(AppError::BadRequest(format!("文件为空：{filename}"))); }

        let id = compute_sha256(&bytes)[..16].to_string();
        let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM books WHERE id = ?").bind(&id).fetch_optional(&state.db).await?;
        if exists.is_some() {
            results.push(UploadedBookResult { id, duplicate: true });
            continue;
        }

        let meta = epub::read_metadata(bytes.clone(), &filename)
            .map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;
        let storage_dir = state.storage.allocate_book_dir(&meta.authors, &meta.title);
        let epub_filename = epub_file_name(&meta.title);
        let cover_filename = meta.cover.as_ref().map(|c| format!("cover.{}", c.ext));

        let row = BookRow {
            id,
            storage_dir,
            epub_filename,
            cover_filename,
            original_filename: filename,
            file_size: bytes.len() as i64,
            title: meta.title,
            authors: meta.authors,
            language: meta.language,
            description: meta.description,
            publisher: meta.publisher,
            isbn: meta.isbn,
            chapter_count: meta.chapter_count,
            created_at: Utc::now(),
        };
        let cover_arg = meta.cover.as_ref().zip(row.cover_filename.as_deref()).map(|(cov, cf)| (cf, cov.bytes.as_slice()));
        state
            .storage
            .write_new_book_bundle(&row.storage_dir, &row.opf_sidecar(), &row.epub_filename, &bytes, cover_arg)
            .await?;

        sqlx::query(
            "INSERT INTO books (id, storage_dir, epub_filename, cover_filename, original_filename, file_size,
                                title, authors, language, description, publisher, isbn, chapter_count, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.id).bind(&row.storage_dir).bind(&row.epub_filename).bind(&row.cover_filename)
        .bind(&row.original_filename).bind(row.file_size).bind(&row.title).bind(&row.authors).bind(&row.language)
        .bind(&row.description).bind(&row.publisher).bind(&row.isbn).bind(row.chapter_count).bind(row.created_at)
        .execute(&state.db)
        .await?;
        results.push(UploadedBookResult { id: row.id, duplicate: false });
    }
    if results.is_empty() { return Err(AppError::BadRequest("未检测到上传的 .epub 文件".into())); }
    Ok(Json(UploadBooksResponse { results }))
}

pub async fn update_book(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateBookRequest>,
) -> AppResult<Json<OkResponse>> {
    let mut book = load_book(&state.db, &id).await?;
    if let Some(title) = req.title {
        let t = title.trim();
        if t.is_empty() { return Err(AppError::BadRequest("书名不能为空".into())); }
        book.title = t.to_string();
    }
    if let Some(v) = req.authors { book.authors = v.trim().to_string(); }
    if let Some(v) = req.language { book.language = v.trim().to_string(); }
    if let Some(v) = req.description { book.description = v.trim().to_string(); }
    if let Some(v) = req.publisher { book.publisher = v.trim().to_string(); }
    if let Some(v) = req.isbn { book.isbn = v.trim().to_string(); }

    let new_dir = state
        .storage
        .update_book_metadata_and_maybe_rename(book.as_ref(), &book.opf_sidecar())
        .await?;
    book.storage_dir = new_dir;

    sqlx::query("UPDATE books SET storage_dir = ?, title = ?, authors = ?, language = ?, description = ?, publisher = ?, isbn = ? WHERE id = ?")
        .bind(&book.storage_dir).bind(&book.title).bind(&book.authors).bind(&book.language)
        .bind(&book.description).bind(&book.publisher).bind(&book.isbn).bind(&id)
        .execute(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn replace_book_cover(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> AppResult<Json<OkResponse>> {
    let mut book = load_book(&state.db, &id).await?;
    let field = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("读取封面上传失败: {e}")))?
        .ok_or_else(|| AppError::BadRequest("缺少封面文件".into()))?;

    let ext = match field.content_type().unwrap_or("image/jpeg") {
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/jpeg" | "image/jpg" => "jpg",
        _ => return Err(AppError::BadRequest("仅支持 JPG / PNG / WebP / GIF 封面图".into())),
    };
    let bytes = field.bytes().await.map_err(|e| AppError::BadRequest(format!("读取封面字节失败: {e}")))?;
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return Err(AppError::BadRequest("封面大小需在 1B – 10MB 之间".into()));
    }

    let new_cover_file = format!("cover.{ext}");
    let old_cover_file = book.cover_filename.replace(new_cover_file.clone());
    state
        .storage
        .replace_book_cover(&book.storage_dir, old_cover_file.as_deref(), &new_cover_file, &bytes, &book.opf_sidecar())
        .await?;

    sqlx::query("UPDATE books SET cover_filename = ? WHERE id = ?")
        .bind(&book.cover_filename).bind(&id)
        .execute(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn delete_book(State(state): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<OkResponse>> {
    let book = load_book(&state.db, &id).await?;
    sqlx::query("DELETE FROM books WHERE id = ?").bind(&id).execute(&state.db).await?;
    state.translation.evict_book_caches(&book.id);
    let _ = state.storage.delete_book_bundle(book.as_ref()).await;
    Ok(Json(OkResponse { ok: true }))
}

// ============================================================================
// Front-end Library Read, Streaming & Personal Organization
// ============================================================================

pub async fn list_books(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Query(query): Query<ListBooksQuery>,
) -> AppResult<Json<BookListResponse>> {
    let all_books: Vec<BookRow> = sqlx::query_as("SELECT * FROM books ORDER BY created_at DESC").fetch_all(&state.db).await?;
    if all_books.is_empty() {
        return Ok(Json(BookListResponse {
            items: Vec::new(),
            status_counts: StatusCounts { all: 0, reading: 0, unread: 0, finished: 0 },
        }));
    }

    let state_rows: Vec<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, last_read_at, status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ?",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let mut state_map: HashMap<String, (ReadingStateDto, Option<DateTime<Utc>>)> =
        state_rows.into_iter().map(|r| (r.book_id, (r.state, r.last_read_at))).collect();

    let mut rows: Vec<(BookRow, ReadingStateDto, Option<DateTime<Utc>>)> = all_books
        .into_iter()
        .map(|b| {
            let (st, lr) = state_map.remove(&b.id).unwrap_or((ReadingStateDto::default(), None));
            (b, st, lr)
        })
        .collect();

    let status_counts = StatusCounts {
        all: rows.len(),
        reading: rows.iter().filter(|(_, s, _)| s.status == "reading").count(),
        unread: rows.iter().filter(|(_, s, _)| s.status == "unread").count(),
        finished: rows.iter().filter(|(_, s, _)| s.status == "finished").count(),
    };

    if let Some(status) = query.status.as_deref().filter(|s| !s.is_empty() && *s != "all") {
        rows.retain(|(_, s, _)| s.status == status);
    }
    if let Some(lang) = query.lang.as_deref().filter(|s| !s.is_empty() && *s != "all") {
        let target = lang.to_ascii_lowercase();
        rows.retain(|(b, _, _)| {
            let bl = b.language.to_ascii_lowercase();
            bl == target || bl.starts_with(&format!("{target}-"))
        });
    }
    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let ql = q.to_lowercase();
        rows.retain(|(b, _, _)| b.title.to_lowercase().contains(&ql) || b.authors.to_lowercase().contains(&ql));
    }

    match query.sort.as_deref().unwrap_or("last_read") {
        "title" => rows.sort_by_key(|(a, _, _)| a.title.to_lowercase()),
        "author" => rows.sort_by_key(|(a, _, _)| a.authors.to_lowercase()),
        "added" => rows.sort_by_key(|(a, _, _)| std::cmp::Reverse(a.created_at)),
        _ => rows.sort_by(|(a, _, al), (b, _, bl)| bl.cmp(al).then_with(|| b.created_at.cmp(&a.created_at))),
    }
    if let Some(limit) = query.limit { rows.truncate(limit); }

    let target_lang = resolve_target_lang(&state.db).await?;
    let mut jobs_map = state.translation.active_jobs_map();
    let mut items = Vec::with_capacity(rows.len());
    for (b, st, _) in rows {
        let doc = state.storage.load_translation_doc(b.as_ref(), &target_lang).await?;
        let job = jobs_map.remove(&b.id);
        items.push(to_book_summary(&state, b, &doc, job, st));
    }
    Ok(Json(BookListResponse { items, status_counts }))
}

pub async fn get_book_detail(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<BookDetailDto>> {
    let book = load_book(&state.db, &id).await?;
    let toc = state.storage.get_manifest(book.as_ref()).await.map(|m| m.toc.clone()).unwrap_or_default();
    let target_lang = resolve_target_lang(&state.db).await?;
    let doc = state.storage.load_translation_doc(book.as_ref(), &target_lang).await?;
    let active_job = state.translation.active_job_progress(&book.id);
    let reading_state = sqlx::query_as::<_, ReadingStateDto>(
        "SELECT status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    )
    .bind(&user.id)
    .bind(&id)
    .fetch_optional(&state.db)
    .await?
    .unwrap_or_default();
    let highlights_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM highlights WHERE user_id = ? AND book_id = ?")
        .bind(&user.id)
        .bind(&id)
        .fetch_one(&state.db)
        .await?;

    let (file_size, original_filename, description, publisher, isbn) = (
        book.file_size, book.original_filename.clone(), book.description.clone(), book.publisher.clone(), book.isbn.clone(),
    );
    let cached_spine_hrefs = doc.chapters.iter().filter(|(_, blks)| !blks.is_empty()).map(|(h, _)| h.clone()).collect();
    let glossary_count = doc.glossary.len() as u64;
    let summary = to_book_summary(&state, book, &doc, active_job, reading_state);

    Ok(Json(BookDetailDto {
        summary, file_size, original_filename, description, publisher, isbn, cached_spine_hrefs,
        highlights_count: highlights_count as u64, glossary_count, toc,
    }))
}

pub async fn get_book_file(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let bytes = state.storage.read_book_epub_bytes(book.as_ref()).await?;
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/epub+zip")
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable")
        .body(Body::from(bytes))
        .map_err(|e| AppError::internal(e.to_string()))
}

pub async fn get_book_cover(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let (bytes, cover_name) = state.storage.read_book_cover_bytes(book.as_ref()).await?;
    let mime = mime_guess::from_path(&cover_name).first_or_octet_stream().to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, "public, max-age=604800, immutable")
        .body(Body::from(bytes))
        .map_err(|e| AppError::internal(e.to_string()))
}

pub async fn upsert_reading_state(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateReadingStateRequest>,
) -> AppResult<Json<ReadingStateDto>> {
    ensure_book_exists(&state.db, &id).await?;
    if let Some(st) = req.status.as_deref() && !matches!(st, "unread" | "reading" | "finished") {
        return Err(AppError::BadRequest("无效的阅读状态".into()));
    }
    if let Some(bm) = req.bilingual_mode.as_deref() && !matches!(bm, "original" | "dual" | "translated") {
        return Err(AppError::BadRequest("无效的双语模式".into()));
    }

    let now = Utc::now();
    let existing: Option<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, last_read_at, status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    )
    .bind(&user.id).bind(&id)
    .fetch_optional(&state.db)
    .await?;

    let (mut cur, mut last_read_at) = match existing {
        Some(row) => (row.state, row.last_read_at),
        None => (ReadingStateDto { status: "reading".into(), ..Default::default() }, None),
    };
    let touched = req.anchor.is_some() || req.progression.is_some() || req.total_progression.is_some();

    if let Some(st) = req.status {
        cur.status = st;
        if cur.status == "finished" { cur.total_progression = 1.0; }
    }
    if req.anchor.is_some() { cur.anchor = req.anchor; }
    if req.spine_href.is_some() { cur.spine_href = req.spine_href; }
    if let Some(p) = req.progression { cur.progression = p.clamp(0.0, 1.0); }
    if let Some(tp) = req.total_progression { cur.total_progression = tp.clamp(0.0, 1.0); }
    if let Some(bm) = req.bilingual_mode { cur.bilingual_mode = bm; }
    if touched || (cur.status != "unread" && last_read_at.is_none()) {
        last_read_at = Some(now);
    }

    sqlx::query(
        "INSERT INTO user_book_states (user_id, book_id, status, anchor, spine_href, progression, total_progression, bilingual_mode, last_read_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, book_id) DO UPDATE SET
            status = excluded.status, anchor = excluded.anchor, spine_href = excluded.spine_href,
            progression = excluded.progression, total_progression = excluded.total_progression,
            bilingual_mode = excluded.bilingual_mode, last_read_at = excluded.last_read_at",
    )
    .bind(&user.id).bind(&id).bind(&cur.status).bind(&cur.anchor).bind(&cur.spine_href)
    .bind(cur.progression).bind(cur.total_progression).bind(&cur.bilingual_mode).bind(last_read_at)
    .execute(&state.db)
    .await?;
    Ok(Json(cur))
}
