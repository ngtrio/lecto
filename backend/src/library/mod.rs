use std::collections::{HashMap, HashSet};

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::db::{ensure_book_exists, DbPool};
use crate::epub::{compute_sha256, EpubArchive, TocItem};
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::storage::{BlobKind, StorageError};
use crate::translation::{load_active_translation_jobs_map, BookTranslationProgressDto};

#[derive(Debug, Clone, FromRow)]
pub struct BookRow {
    pub id: String,
    pub sha256: String,
    pub original_filename: String,
    pub file_size: i64,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub cover_hash: Option<String>,
    pub toc_json: String,
    pub chapter_count: i32,
    pub created_at: DateTime<Utc>,
}

macro_rules! book_cols {
    () => {
        "id, sha256, original_filename, file_size, title, authors, language, description, publisher, isbn, cover_hash, toc_json, chapter_count, created_at"
    };
}

pub async fn load_book(db: &DbPool, id: &str) -> AppResult<BookRow> {
    sqlx::query_as(concat!("SELECT ", book_cols!(), " FROM books WHERE id = ?"))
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
    #[serde(skip)]
    pub last_read_at: Option<DateTime<Utc>>,
}

impl Default for ReadingStateDto {
    fn default() -> Self {
        Self {
            status: "unread".into(),
            anchor: None,
            spine_href: None,
            progression: 0.0,
            total_progression: 0.0,
            bilingual_mode: "original".into(),
            last_read_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BookSummaryDto {
    pub id: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub file_size: i64,
    pub cover_url: Option<String>,
    pub chapter_count: i32,
    pub cached_chapters_count: usize,
    pub active_translation_job: Option<BookTranslationProgressDto>,
    pub state: ReadingStateDto,
    #[serde(skip)]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookDetailDto {
    #[serde(flatten)]
    pub summary: BookSummaryDto,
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
    pub duplicate: bool,
    pub book: BookSummaryDto,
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

pub fn epub_blob_key(sha256: &str) -> String {
    format!("{sha256}.epub")
}

fn make_cover_url(book_id: &str, cover_hash: &Option<String>) -> Option<String> {
    cover_hash.as_ref().map(|h| format!("/api/v1/books/{book_id}/cover?v={}", &h[..h.len().min(12)]))
}

fn group_pairs(pairs: Vec<(String, String)>, id_set: &HashSet<&str>) -> HashMap<String, Vec<String>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for (bid, val) in pairs {
        if id_set.contains(bid.as_str()) {
            map.entry(bid).or_default().push(val);
        }
    }
    map
}

#[derive(FromRow)]
struct UserBookStateRow {
    book_id: String,
    #[sqlx(flatten)]
    state: ReadingStateDto,
}

async fn hydrate_books(
    state: &AppState,
    user_id: &str,
    books: Vec<BookRow>,
) -> AppResult<(Vec<BookSummaryDto>, HashMap<String, Vec<String>>)> {
    if books.is_empty() {
        return Ok((Vec::new(), HashMap::new()));
    }
    let book_ids: Vec<String> = books.iter().map(|b| b.id.clone()).collect();
    let id_set: HashSet<&str> = book_ids.iter().map(String::as_str).collect();

    let cached_map = group_pairs(
        sqlx::query_as("SELECT DISTINCT book_id, spine_href FROM chapter_translations ORDER BY spine_href ASC")
            .fetch_all(&state.db)
            .await?,
        &id_set,
    );

    let mut jobs_map = load_active_translation_jobs_map(&state.db, &state.translation, &book_ids).await?;
    let state_rows: Vec<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, status, anchor, spine_href, progression, total_progression, bilingual_mode, last_read_at
         FROM user_book_states WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    let mut state_map: HashMap<String, ReadingStateDto> = state_rows.into_iter().map(|r| (r.book_id, r.state)).collect();

    let summaries = books
        .into_iter()
        .map(|b| BookSummaryDto {
            cover_url: make_cover_url(&b.id, &b.cover_hash),
            cached_chapters_count: cached_map.get(&b.id).map_or(0, Vec::len),
            active_translation_job: jobs_map.remove(&b.id),
            state: state_map.remove(&b.id).unwrap_or_default(),
            id: b.id,
            title: b.title,
            authors: b.authors,
            language: b.language,
            file_size: b.file_size,
            chapter_count: b.chapter_count,
            created_at: b.created_at,
        })
        .collect();

    Ok((summaries, cached_map))
}

async fn build_book_summary(state: &AppState, user_id: &str, book: BookRow) -> AppResult<BookSummaryDto> {
    let (mut list, _) = hydrate_books(state, user_id, vec![book]).await?;
    Ok(list.pop().unwrap())
}

async fn delete_unreferenced_cover(state: &AppState, cover_hash: &str) {
    let refs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM books WHERE cover_hash = ?")
        .bind(cover_hash)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
    if refs == 0 {
        let _ = state.storage.delete(BlobKind::Cover, cover_hash).await;
    }
}

// ============================================================================
// Admin Book Upload, Metadata & Delete
// ============================================================================

pub async fn upload_books(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    mut multipart: Multipart,
) -> AppResult<Json<UploadBooksResponse>> {
    let mut results = Vec::new();
    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::BadRequest(format!("读取上传表单失败: {e}")))? {
        let filename = field.file_name().map(str::to_string).unwrap_or_else(|| "upload.epub".into());
        if !filename.to_ascii_lowercase().ends_with(".epub") {
            return Err(AppError::BadRequest(format!("MVP 仅支持标准 .epub 格式，不支持文件：{filename}")));
        }
        let bytes = field.bytes().await.map_err(|e| AppError::BadRequest(format!("读取文件字节失败: {e}")))?;
        if bytes.is_empty() {
            return Err(AppError::BadRequest(format!("文件为空：{filename}")));
        }

        let sha256 = compute_sha256(&bytes);
        if let Some(existing) = sqlx::query_as::<_, BookRow>(concat!("SELECT ", book_cols!(), " FROM books WHERE sha256 = ?"))
            .bind(&sha256)
            .fetch_optional(&state.db)
            .await?
        {
            results.push(UploadedBookResult { duplicate: true, book: build_book_summary(&state, &admin.id, existing).await? });
            continue;
        }

        let (inspected, detected_lang) = {
            let mut archive = EpubArchive::open(&bytes).map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;
            let inspected = archive.inspect(&filename, true).map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;
            let detected = if inspected.language.trim().is_empty() {
                archive.preflight(&inspected, "zh-CN").detected_language
            } else {
                inspected.language.clone()
            };
            (inspected, detected)
        };

        state
            .storage
            .put_immutable(BlobKind::Book, &epub_blob_key(&sha256), &bytes)
            .await
            .map_err(|e| AppError::internal(format!("保存电子书文件失败: {e}")))?;

        let cover_hash = if let Some(cover) = &inspected.cover {
            let chash = format!("{}.{}", compute_sha256(&cover.bytes), cover.ext);
            state.storage.put_immutable(BlobKind::Cover, &chash, &cover.bytes).await.map_err(|e| AppError::internal(format!("保存封面失败: {e}")))?;
            Some(chash)
        } else {
            None
        };

        let (now, book_id, file_size, chapter_count) = (Utc::now(), Uuid::now_v7().to_string(), bytes.len() as i64, inspected.spine.len() as i32);
        let toc_json = serde_json::to_string(&inspected.toc).unwrap_or_else(|_| "[]".into());

        sqlx::query(
            "INSERT INTO books (id, sha256, original_filename, file_size, title, authors, language, description, publisher, isbn, cover_hash, toc_json, chapter_count, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&book_id).bind(&sha256).bind(&filename).bind(file_size)
        .bind(&inspected.title).bind(&inspected.authors).bind(&detected_lang).bind(&inspected.description)
        .bind(&inspected.publisher).bind(&inspected.isbn).bind(&cover_hash).bind(&toc_json)
        .bind(chapter_count).bind(now)
        .execute(&state.db)
        .await?;

        results.push(UploadedBookResult {
            duplicate: false,
            book: BookSummaryDto {
                cover_url: make_cover_url(&book_id, &cover_hash),
                id: book_id,
                title: inspected.title,
                authors: inspected.authors,
                language: detected_lang,
                file_size,
                chapter_count,
                cached_chapters_count: 0,
                active_translation_job: None,
                state: ReadingStateDto::default(),
                created_at: now,
            },
        });
    }

    if results.is_empty() {
        return Err(AppError::BadRequest("未检测到上传的 .epub 文件".into()));
    }
    Ok(Json(UploadBooksResponse { results }))
}

pub async fn update_book(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateBookRequest>,
) -> AppResult<Json<BookSummaryDto>> {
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

    sqlx::query("UPDATE books SET title = ?, authors = ?, language = ?, description = ?, publisher = ?, isbn = ? WHERE id = ?")
        .bind(&book.title).bind(&book.authors).bind(&book.language).bind(&book.description)
        .bind(&book.publisher).bind(&book.isbn).bind(&id)
        .execute(&state.db)
        .await?;

    Ok(Json(build_book_summary(&state, &admin.id, book).await?))
}

pub async fn replace_book_cover(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> AppResult<Json<BookSummaryDto>> {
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

    let cover_key = format!("{}.{ext}", compute_sha256(&bytes));
    state.storage.put_immutable(BlobKind::Cover, &cover_key, &bytes).await.map_err(|e| AppError::internal(format!("写入封面失败: {e}")))?;

    let old_cover = book.cover_hash.replace(cover_key);
    sqlx::query("UPDATE books SET cover_hash = ? WHERE id = ?")
        .bind(&book.cover_hash).bind(&id)
        .execute(&state.db)
        .await?;

    if let Some(old) = old_cover.filter(|old| Some(old) != book.cover_hash.as_ref()) {
        delete_unreferenced_cover(&state, &old).await;
    }
    Ok(Json(build_book_summary(&state, &admin.id, book).await?))
}

pub async fn delete_book(State(state): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<OkResponse>> {
    let book = load_book(&state.db, &id).await?;
    sqlx::query("DELETE FROM books WHERE id = ?").bind(&id).execute(&state.db).await?;
    state.translation.evict_book_caches(&book.id, &book.sha256);
    let _ = state.storage.delete(BlobKind::Book, &epub_blob_key(&book.sha256)).await;
    if let Some(ch) = book.cover_hash {
        delete_unreferenced_cover(&state, &ch).await;
    }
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
    let all_books: Vec<BookRow> = sqlx::query_as(concat!("SELECT ", book_cols!(), " FROM books ORDER BY created_at DESC")).fetch_all(&state.db).await?;
    let (mut summaries, _) = hydrate_books(&state, &user.id, all_books).await?;

    let status_counts = StatusCounts {
        all: summaries.len(),
        reading: summaries.iter().filter(|b| b.state.status == "reading").count(),
        unread: summaries.iter().filter(|b| b.state.status == "unread").count(),
        finished: summaries.iter().filter(|b| b.state.status == "finished").count(),
    };

    if let Some(status) = query.status.as_deref().filter(|s| !s.is_empty() && *s != "all") {
        summaries.retain(|b| b.state.status == status);
    }
    if let Some(lang) = query.lang.as_deref().filter(|s| !s.is_empty() && *s != "all") {
        let target = lang.to_ascii_lowercase();
        summaries.retain(|b| {
            let bl = b.language.to_ascii_lowercase();
            bl == target || bl.starts_with(&format!("{target}-"))
        });
    }
    if let Some(q) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let ql = q.to_lowercase();
        summaries.retain(|b| b.title.to_lowercase().contains(&ql) || b.authors.to_lowercase().contains(&ql));
    }

    match query.sort.as_deref().unwrap_or("last_read") {
        "title" => summaries.sort_by_key(|a| a.title.to_lowercase()),
        "author" => summaries.sort_by_key(|a| a.authors.to_lowercase()),
        "added" => summaries.sort_by_key(|a| std::cmp::Reverse(a.created_at)),
        _ => summaries.sort_by(|a, b| b.state.last_read_at.cmp(&a.state.last_read_at).then_with(|| b.created_at.cmp(&a.created_at))),
    }
    if let Some(limit) = query.limit {
        summaries.truncate(limit);
    }
    Ok(Json(BookListResponse { items: summaries, status_counts }))
}

pub async fn get_book_detail(State(state): State<AppState>, AuthUser(user): AuthUser, Path(id): Path<String>) -> AppResult<Json<BookDetailDto>> {
    let book = load_book(&state.db, &id).await?;
    let (original_filename, description, publisher, isbn) = (book.original_filename.clone(), book.description.clone(), book.publisher.clone(), book.isbn.clone());
    let toc: Vec<TocItem> = serde_json::from_str(&book.toc_json).unwrap_or_default();

    let (mut list, mut cached_map) = hydrate_books(&state, &user.id, vec![book]).await?;
    let summary = list.pop().unwrap();
    let cached_spine_hrefs = cached_map.remove(&id).unwrap_or_default();

    let highlights_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM highlights WHERE user_id = ? AND book_id = ?")
        .bind(&user.id).bind(&id)
        .fetch_one(&state.db)
        .await?;
    let glossary_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM book_glossaries WHERE book_id = ?")
        .bind(&id)
        .fetch_one(&state.db)
        .await?;

    Ok(Json(BookDetailDto {
        summary,
        original_filename,
        description,
        publisher,
        isbn,
        cached_spine_hrefs,
        highlights_count: highlights_count as u64,
        glossary_count: glossary_count as u64,
        toc,
    }))
}

pub async fn get_book_file(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let bytes = state.storage.get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256)).await.map_err(|e| match e {
        StorageError::NotFound(_) => AppError::NotFound("电子书文件缺失".into()),
        other => AppError::internal(other.to_string()),
    })?;
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/epub+zip")
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable")
        .body(Body::from(bytes))
        .map_err(|e| AppError::internal(e.to_string()))
}

pub async fn get_book_cover(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let cover_key = book.cover_hash.ok_or_else(|| AppError::NotFound("该书籍无封面图".into()))?;
    let bytes = state.storage.get_bytes(BlobKind::Cover, &cover_key).await.map_err(|_| AppError::NotFound("封面文件不存在".into()))?;
    let mime = mime_guess::from_path(&cover_key).first_or_octet_stream().to_string();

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
    if let Some(st) = req.status.as_deref()
        && !matches!(st, "unread" | "reading" | "finished")
    {
        return Err(AppError::BadRequest("无效的阅读状态".into()));
    }
    if let Some(bm) = req.bilingual_mode.as_deref()
        && !matches!(bm, "original" | "dual" | "translated")
    {
        return Err(AppError::BadRequest("无效的双语模式".into()));
    }

    let now = Utc::now();
    let existing: Option<ReadingStateDto> = sqlx::query_as(
        "SELECT status, anchor, spine_href, progression, total_progression, bilingual_mode, last_read_at
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    )
    .bind(&user.id).bind(&id)
    .fetch_optional(&state.db)
    .await?;

    let mut cur = existing.unwrap_or_else(|| ReadingStateDto { status: "reading".into(), ..Default::default() });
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
    if touched || (cur.status != "unread" && cur.last_read_at.is_none()) {
        cur.last_read_at = Some(now);
    }

    sqlx::query(
        "INSERT INTO user_book_states (user_id, book_id, status, anchor, spine_href, progression, total_progression, bilingual_mode, last_read_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, book_id) DO UPDATE SET
            status = excluded.status, anchor = excluded.anchor, spine_href = excluded.spine_href,
            progression = excluded.progression, total_progression = excluded.total_progression,
            bilingual_mode = excluded.bilingual_mode, last_read_at = excluded.last_read_at",
    )
    .bind(&user.id).bind(&id).bind(&cur.status).bind(&cur.anchor)
    .bind(&cur.spine_href).bind(cur.progression).bind(cur.total_progression).bind(&cur.bilingual_mode).bind(cur.last_read_at)
    .execute(&state.db)
    .await?;

    Ok(Json(cur))
}
