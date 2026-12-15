use std::collections::{HashMap, HashSet};

use axum::body::Body;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    ETAG, IF_NONE_MATCH, RANGE,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::db::{ensure_book_exists, normalize_bilingual_mode, DbPool};
use crate::epub::{compute_sha256, inspect_and_preflight, TocItem, TranslationPreflight};
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::storage::{BlobKind, StorageError};
use crate::translation::{load_active_translation_jobs_map, BookTranslationProgressDto};

#[derive(Debug, Clone, FromRow)]
pub struct BookRow {
    pub id: String,
    pub sha256: String,
    pub format: String,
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
    pub updated_at: DateTime<Utc>,
}

const BOOK_COLS: &str = "id, sha256, format, original_filename, file_size, title, authors, language, description, publisher, isbn, cover_hash, toc_json, chapter_count, created_at, updated_at";

pub async fn load_book(db: &DbPool, id: &str) -> AppResult<BookRow> {
    sqlx::query_as(&format!("SELECT {BOOK_COLS} FROM books WHERE id = ?"))
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".into()))
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ReadingStateDto {
    pub status: String,
    pub locator_cfi: Option<String>,
    pub spine_href: Option<String>,
    pub progression: f64,
    pub total_progression: f64,
    pub bilingual_mode: String,
    pub last_read_at: Option<DateTime<Utc>>,
}

impl Default for ReadingStateDto {
    fn default() -> Self {
        Self {
            status: "unread".into(),
            locator_cfi: None,
            spine_href: None,
            progression: 0.0,
            total_progression: 0.0,
            bilingual_mode: "original".into(),
            last_read_at: None,
        }
    }
}

impl ReadingStateDto {
    pub fn normalized(mut self) -> Self {
        self.bilingual_mode = normalize_bilingual_mode(&self.bilingual_mode);
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BookSummaryDto {
    pub id: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub format: String,
    pub file_size: i64,
    pub has_cover: bool,
    pub cover_url: Option<String>,
    pub chapter_count: i32,
    pub cached_chapters_count: usize,
    pub active_translation_job: Option<BookTranslationProgressDto>,
    pub tags: Vec<String>,
    pub shelf_ids: Vec<String>,
    pub state: ReadingStateDto,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookDetailDto {
    #[serde(flatten)]
    pub summary: BookSummaryDto,
    pub sha256: String,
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
    pub total: usize,
    pub page: usize,
    pub limit: usize,
    pub status_counts: StatusCounts,
}

#[derive(Debug, Deserialize)]
pub struct ListBooksQuery {
    pub status: Option<String>,
    pub shelf_id: Option<String>,
    pub tag: Option<String>,
    pub lang: Option<String>,
    pub q: Option<String>,
    pub sort: Option<String>,
    pub page: Option<usize>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct UploadedBookResult {
    pub filename: String,
    pub duplicate: bool,
    pub book: BookSummaryDto,
    pub preflight: Option<TranslationPreflight>,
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
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateReadingStateRequest {
    pub status: Option<String>,
    pub locator_cfi: Option<String>,
    pub spine_href: Option<String>,
    pub progression: Option<f64>,
    pub total_progression: Option<f64>,
    pub bilingual_mode: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct TagDto {
    pub id: String,
    pub name: String,
    pub book_count: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ShelfDto {
    pub id: String,
    pub name: String,
    pub sort_order: i32,
    pub book_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateShelfRequest {
    pub name: String,
}

pub fn epub_blob_key(sha256: &str) -> String {
    format!("{sha256}.epub")
}

fn make_cover_url(book_id: &str, cover_hash: &Option<String>) -> Option<String> {
    cover_hash.as_ref().map(|h| format!("/api/v1/books/{book_id}/cover?v={}", &h[..h.len().min(12)]))
}

async fn ensure_user_shelf(db: &DbPool, shelf_id: &str, user_id: &str) -> AppResult<()> {
    let ok: Option<i64> = sqlx::query_scalar("SELECT 1 FROM shelves WHERE id = ? AND user_id = ?")
        .bind(shelf_id)
        .bind(user_id)
        .fetch_optional(db)
        .await?;
    ok.map(|_| ()).ok_or_else(|| AppError::NotFound("书架不存在".into()))
}

#[derive(FromRow)]
struct UserBookStateRow {
    book_id: String,
    status: String,
    locator_cfi: Option<String>,
    spine_href: Option<String>,
    progression: f64,
    total_progression: f64,
    bilingual_mode: String,
    last_read_at: Option<DateTime<Utc>>,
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

    let tag_pairs: Vec<(String, String)> = sqlx::query_as(
        "SELECT bt.book_id, t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id ORDER BY t.name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    let mut tags_map: HashMap<String, Vec<String>> = HashMap::new();
    for (bid, name) in tag_pairs {
        if id_set.contains(bid.as_str()) {
            tags_map.entry(bid).or_default().push(name);
        }
    }

    let shelf_pairs: Vec<(String, String)> = sqlx::query_as(
        "SELECT sb.book_id, sb.shelf_id FROM shelf_books sb JOIN shelves s ON s.id = sb.shelf_id WHERE s.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    let mut shelves_map: HashMap<String, Vec<String>> = HashMap::new();
    for (bid, sid) in shelf_pairs {
        if id_set.contains(bid.as_str()) {
            shelves_map.entry(bid).or_default().push(sid);
        }
    }

    let cached_pairs: Vec<(String, String)> =
        sqlx::query_as("SELECT DISTINCT book_id, spine_href FROM chapter_translations ORDER BY spine_href ASC")
            .fetch_all(&state.db)
            .await?;
    let mut cached_map: HashMap<String, Vec<String>> = HashMap::new();
    for (bid, href) in cached_pairs {
        if id_set.contains(bid.as_str()) {
            cached_map.entry(bid).or_default().push(href);
        }
    }

    let mut jobs_map = load_active_translation_jobs_map(&state.db, &state.translation, &book_ids).await?;

    let state_rows: Vec<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, status, locator_cfi, spine_href, progression, total_progression, bilingual_mode, last_read_at
         FROM user_book_states WHERE user_id = ?",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    let mut state_map: HashMap<String, ReadingStateDto> = state_rows
        .into_iter()
        .map(|s| {
            (
                s.book_id,
                ReadingStateDto {
                    status: s.status,
                    locator_cfi: s.locator_cfi,
                    spine_href: s.spine_href,
                    progression: s.progression,
                    total_progression: s.total_progression,
                    bilingual_mode: s.bilingual_mode,
                    last_read_at: s.last_read_at,
                }
                .normalized(),
            )
        })
        .collect();

    let summaries = books
        .into_iter()
        .map(|b| {
            let cover_url = make_cover_url(&b.id, &b.cover_hash);
            let has_cover = b.cover_hash.is_some();
            let cached_chapters_count = cached_map.get(&b.id).map_or(0, Vec::len);
            BookSummaryDto {
                tags: tags_map.remove(&b.id).unwrap_or_default(),
                shelf_ids: shelves_map.remove(&b.id).unwrap_or_default(),
                cached_chapters_count,
                active_translation_job: jobs_map.remove(&b.id),
                state: state_map.remove(&b.id).unwrap_or_default(),
                id: b.id,
                title: b.title,
                authors: b.authors,
                language: b.language,
                format: b.format,
                file_size: b.file_size,
                has_cover,
                cover_url,
                chapter_count: b.chapter_count,
                created_at: b.created_at,
                updated_at: b.updated_at,
            }
        })
        .collect();

    Ok((summaries, cached_map))
}

async fn build_book_summary(state: &AppState, user_id: &str, book: BookRow) -> AppResult<BookSummaryDto> {
    let (mut list, _) = hydrate_books(state, user_id, vec![book]).await?;
    Ok(list.pop().unwrap())
}

async fn sync_book_tags(db: &DbPool, book_id: &str, raw_tags: &[String]) -> AppResult<()> {
    sqlx::query("DELETE FROM book_tags WHERE book_id = ?").bind(book_id).execute(db).await?;
    let mut seen = HashSet::new();
    for raw in raw_tags {
        let norm = raw.trim().to_lowercase();
        if norm.is_empty() || !seen.insert(norm.clone()) {
            continue;
        }
        sqlx::query("INSERT OR IGNORE INTO tags (id, name, created_at) VALUES (?, ?, ?)")
            .bind(Uuid::now_v7().to_string())
            .bind(&norm)
            .bind(Utc::now())
            .execute(db)
            .await?;
        let tag_id: String = sqlx::query_scalar("SELECT id FROM tags WHERE name = ?")
            .bind(&norm)
            .fetch_one(db)
            .await?;
        sqlx::query("INSERT OR IGNORE INTO book_tags (book_id, tag_id) VALUES (?, ?)")
            .bind(book_id)
            .bind(&tag_id)
            .execute(db)
            .await?;
    }
    Ok(())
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
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("读取上传表单失败: {e}")))?
    {
        let filename = field.file_name().map(str::to_string).unwrap_or_else(|| "upload.epub".into());
        if !filename.to_ascii_lowercase().ends_with(".epub") {
            return Err(AppError::BadRequest(format!("MVP 仅支持标准 .epub 格式，不支持文件：{filename}")));
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("读取文件字节失败: {e}")))?;
        if bytes.is_empty() {
            return Err(AppError::BadRequest(format!("文件为空：{filename}")));
        }

        let sha256 = compute_sha256(&bytes);
        if let Some(existing) = sqlx::query_as::<_, BookRow>(&format!("SELECT {BOOK_COLS} FROM books WHERE sha256 = ?"))
            .bind(&sha256)
            .fetch_optional(&state.db)
            .await?
        {
            results.push(UploadedBookResult {
                filename,
                duplicate: true,
                book: build_book_summary(&state, &admin.id, existing).await?,
                preflight: None,
            });
            continue;
        }

        let (inspected, preflight) = inspect_and_preflight(&bytes, &filename, "zh-CN")
            .map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;

        state
            .storage
            .put_immutable(BlobKind::Book, &epub_blob_key(&inspected.sha256), &bytes)
            .await
            .map_err(|e| AppError::internal(format!("保存电子书文件失败: {e}")))?;

        let cover_hash = if let Some(cover) = &inspected.cover {
            let chash = format!("{}.{}", compute_sha256(&cover.bytes), cover.ext);
            state
                .storage
                .put_immutable(BlobKind::Cover, &chash, &cover.bytes)
                .await
                .map_err(|e| AppError::internal(format!("保存封面失败: {e}")))?;
            Some(chash)
        } else {
            None
        };

        let now = Utc::now();
        let book_id = Uuid::now_v7().to_string();
        let language = if inspected.language.trim().is_empty() {
            preflight.detected_language.clone()
        } else {
            inspected.language.clone()
        };
        let toc_json = serde_json::to_string(&inspected.toc).unwrap_or_else(|_| "[]".into());
        let chapter_count = inspected.spine.len() as i32;

        sqlx::query(
            "INSERT INTO books (id, sha256, partial_md5, format, original_filename, file_size, title, authors, language, description, publisher, isbn, cover_hash, toc_json, chapter_count, visibility, uploaded_by, created_at, updated_at)
             VALUES (?, ?, '', 'epub', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'shared', ?, ?, ?)",
        )
        .bind(&book_id)
        .bind(&inspected.sha256)
        .bind(&filename)
        .bind(bytes.len() as i64)
        .bind(&inspected.title)
        .bind(&inspected.authors)
        .bind(&language)
        .bind(&inspected.description)
        .bind(&inspected.publisher)
        .bind(&inspected.isbn)
        .bind(&cover_hash)
        .bind(&toc_json)
        .bind(chapter_count)
        .bind(&admin.id)
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await?;

        let inserted = load_book(&state.db, &book_id).await?;
        results.push(UploadedBookResult {
            filename,
            duplicate: false,
            book: build_book_summary(&state, &admin.id, inserted).await?,
            preflight: Some(preflight),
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
        if t.is_empty() {
            return Err(AppError::BadRequest("书名不能为空".into()));
        }
        book.title = t.to_string();
    }
    if let Some(v) = req.authors { book.authors = v.trim().to_string(); }
    if let Some(v) = req.language { book.language = v.trim().to_string(); }
    if let Some(v) = req.description { book.description = v.trim().to_string(); }
    if let Some(v) = req.publisher { book.publisher = v.trim().to_string(); }
    if let Some(v) = req.isbn { book.isbn = v.trim().to_string(); }
    book.updated_at = Utc::now();

    sqlx::query(
        "UPDATE books SET title = ?, authors = ?, language = ?, description = ?, publisher = ?, isbn = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&book.title)
    .bind(&book.authors)
    .bind(&book.language)
    .bind(&book.description)
    .bind(&book.publisher)
    .bind(&book.isbn)
    .bind(book.updated_at)
    .bind(&id)
    .execute(&state.db)
    .await?;

    if let Some(tag_list) = req.tags {
        sync_book_tags(&state.db, &id, &tag_list).await?;
    }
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
    let bytes = field
        .bytes()
        .await
        .map_err(|e| AppError::BadRequest(format!("读取封面字节失败: {e}")))?;
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return Err(AppError::BadRequest("封面大小需在 1B – 10MB 之间".into()));
    }

    let cover_key = format!("{}.{ext}", compute_sha256(&bytes));
    state
        .storage
        .put_immutable(BlobKind::Cover, &cover_key, &bytes)
        .await
        .map_err(|e| AppError::internal(format!("写入封面失败: {e}")))?;

    book.cover_hash = Some(cover_key);
    book.updated_at = Utc::now();
    sqlx::query("UPDATE books SET cover_hash = ?, updated_at = ? WHERE id = ?")
        .bind(&book.cover_hash)
        .bind(book.updated_at)
        .bind(&id)
        .execute(&state.db)
        .await?;

    Ok(Json(build_book_summary(&state, &admin.id, book).await?))
}

pub async fn delete_book(
    State(state): State<AppState>,
    AdminUser(_): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let book = load_book(&state.db, &id).await?;
    sqlx::query("DELETE FROM books WHERE id = ?").bind(&id).execute(&state.db).await?;
    let _ = state.storage.delete(BlobKind::Book, &epub_blob_key(&book.sha256)).await;
    if let Some(ch) = book.cover_hash {
        let refs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM books WHERE cover_hash = ?")
            .bind(&ch)
            .fetch_one(&state.db)
            .await?;
        if refs == 0 {
            let _ = state.storage.delete(BlobKind::Cover, &ch).await;
        }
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
    let all_books: Vec<BookRow> =
        sqlx::query_as(&format!("SELECT {BOOK_COLS} FROM books ORDER BY created_at DESC"))
            .fetch_all(&state.db)
            .await?;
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
    if let Some(shelf_id) = query.shelf_id.as_deref().filter(|s| !s.is_empty()) {
        summaries.retain(|b| b.shelf_ids.iter().any(|id| id == shelf_id));
    }
    if let Some(tag) = query.tag.as_deref().filter(|s| !s.is_empty()) {
        let target = tag.to_lowercase();
        summaries.retain(|b| b.tags.iter().any(|t| t == &target));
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
        "title" => summaries.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        "author" => summaries.sort_by(|a, b| a.authors.to_lowercase().cmp(&b.authors.to_lowercase())),
        "added" => summaries.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
        _ => summaries.sort_by(|a, b| {
            b.state.last_read_at.cmp(&a.state.last_read_at).then_with(|| b.created_at.cmp(&a.created_at))
        }),
    }

    let total = summaries.len();
    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(60).clamp(1, 200);
    let items = summaries.into_iter().skip((page - 1) * limit).take(limit).collect();

    Ok(Json(BookListResponse { items, total, page, limit, status_counts }))
}

pub async fn get_book_detail(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<BookDetailDto>> {
    let book = load_book(&state.db, &id).await?;
    let sha256 = book.sha256.clone();
    let original_filename = book.original_filename.clone();
    let description = book.description.clone();
    let publisher = book.publisher.clone();
    let isbn = book.isbn.clone();
    let toc: Vec<TocItem> = serde_json::from_str(&book.toc_json).unwrap_or_default();

    let (mut list, mut cached_map) = hydrate_books(&state, &user.id, vec![book]).await?;
    let summary = list.pop().unwrap();
    let cached_spine_hrefs = cached_map.remove(&id).unwrap_or_default();

    let highlights_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM highlights WHERE user_id = ? AND book_id = ?")
            .bind(&user.id)
            .bind(&id)
            .fetch_one(&state.db)
            .await?;
    let glossary_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM book_glossaries WHERE book_id = ?")
            .bind(&id)
            .fetch_one(&state.db)
            .await?;

    Ok(Json(BookDetailDto {
        summary,
        sha256,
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

pub async fn get_book_file(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let etag = format!("\"{}\"", book.sha256);
    const CACHE: &str = "private, max-age=31536000, immutable";

    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if etag_matches(inm, &book.sha256) {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(ETAG, &etag)
                .header(CACHE_CONTROL, CACHE)
                .body(Body::empty())
                .map_err(|e| AppError::internal(e.to_string()));
        }
    }

    let bytes = state
        .storage
        .get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256))
        .await
        .map_err(|e| match e {
            StorageError::NotFound(_) => AppError::NotFound("电子书文件缺失".into()),
            other => AppError::internal(other.to_string()),
        })?;
    let total = bytes.len();

    let mut builder = Response::builder()
        .header(CONTENT_TYPE, "application/epub+zip")
        .header(ACCEPT_RANGES, "bytes")
        .header(ETAG, &etag)
        .header(CACHE_CONTROL, CACHE);

    if let Some((start, end)) = headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| parse_single_range(h, total))
    {
        let slice = bytes[start..=end].to_vec();
        return builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(CONTENT_LENGTH, slice.len())
            .header(CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
            .body(Body::from(slice))
            .map_err(|e| AppError::internal(e.to_string()));
    }

    let safe_name = book.original_filename.replace(['"', '\n', '\r'], "");
    builder = builder
        .status(StatusCode::OK)
        .header(CONTENT_LENGTH, total)
        .header(CONTENT_DISPOSITION, format!("inline; filename=\"{safe_name}\""));
    builder.body(Body::from(bytes)).map_err(|e| AppError::internal(e.to_string()))
}

fn etag_matches(if_none_match: &str, sha256: &str) -> bool {
    if_none_match.split(',').any(|raw| {
        let token = raw.trim();
        token == "*"
            || token
                .strip_prefix("W/")
                .or_else(|| token.strip_prefix("w/"))
                .unwrap_or(token)
                .trim()
                .trim_matches('"')
                == sha256
    })
}

fn parse_single_range(header: &str, total: usize) -> Option<(usize, usize)> {
    let spec = header.strip_prefix("bytes=").filter(|s| total > 0 && !s.contains(','))?;
    let (s, e) = spec.split_once('-')?;
    let start = if s.is_empty() { total.saturating_sub(e.parse::<usize>().ok()?) } else { s.parse().ok()? };
    let end = if e.is_empty() { total - 1 } else { e.parse::<usize>().ok()?.min(total - 1) };
    (start <= end && start < total).then_some((start, end))
}

pub async fn get_book_cover(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let cover_key = book.cover_hash.ok_or_else(|| AppError::NotFound("该书籍无封面图".into()))?;
    let bytes = state
        .storage
        .get_bytes(BlobKind::Cover, &cover_key)
        .await
        .map_err(|_| AppError::NotFound("封面文件不存在".into()))?;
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
    if let Some(st) = req.status.as_deref() {
        if !matches!(st, "unread" | "reading" | "finished") {
            return Err(AppError::BadRequest("无效的阅读状态".into()));
        }
    }
    if let Some(bm) = req.bilingual_mode.as_deref() {
        if !matches!(bm, "original" | "dual" | "translated") {
            return Err(AppError::BadRequest("无效的双语模式".into()));
        }
    }

    let now = Utc::now();
    let existing: Option<ReadingStateDto> = sqlx::query_as(
        "SELECT status, locator_cfi, spine_href, progression, total_progression, bilingual_mode, last_read_at
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    )
    .bind(&user.id)
    .bind(&id)
    .fetch_optional(&state.db)
    .await?;

    let mut cur = existing.map(ReadingStateDto::normalized).unwrap_or_else(|| ReadingStateDto {
        status: "reading".into(),
        ..Default::default()
    });
    let is_new = cur.last_read_at.is_none() && cur.locator_cfi.is_none();

    if let Some(st) = req.status {
        cur.status = st;
        if cur.status == "finished" {
            cur.total_progression = 1.0;
        }
    }
    if req.locator_cfi.is_some() {
        cur.locator_cfi = req.locator_cfi;
        cur.last_read_at = Some(now);
    }
    if req.spine_href.is_some() {
        cur.spine_href = req.spine_href;
    }
    if let Some(p) = req.progression {
        cur.progression = p.clamp(0.0, 1.0);
        cur.last_read_at = Some(now);
    }
    if let Some(tp) = req.total_progression {
        cur.total_progression = tp.clamp(0.0, 1.0);
        cur.last_read_at = Some(now);
    }
    if let Some(bm) = req.bilingual_mode {
        cur.bilingual_mode = bm;
    }
    if is_new && cur.status != "unread" && cur.last_read_at.is_none() {
        cur.last_read_at = Some(now);
    }

    sqlx::query(
        "INSERT INTO user_book_states (id, user_id, book_id, status, locator_cfi, spine_href, progression, total_progression, bilingual_mode, last_read_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, book_id) DO UPDATE SET
            status = excluded.status,
            locator_cfi = excluded.locator_cfi,
            spine_href = excluded.spine_href,
            progression = excluded.progression,
            total_progression = excluded.total_progression,
            bilingual_mode = excluded.bilingual_mode,
            last_read_at = excluded.last_read_at,
            updated_at = excluded.updated_at",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(&user.id)
    .bind(&id)
    .bind(&cur.status)
    .bind(&cur.locator_cfi)
    .bind(&cur.spine_href)
    .bind(cur.progression)
    .bind(cur.total_progression)
    .bind(&cur.bilingual_mode)
    .bind(cur.last_read_at)
    .bind(now)
    .execute(&state.db)
    .await?;

    Ok(Json(cur))
}

pub async fn list_tags(State(state): State<AppState>, AuthUser(_): AuthUser) -> AppResult<Json<Vec<TagDto>>> {
    let out: Vec<TagDto> = sqlx::query_as(
        "SELECT t.id, t.name, COUNT(bt.book_id) AS book_count
         FROM tags t JOIN book_tags bt ON bt.tag_id = t.id
         GROUP BY t.id, t.name ORDER BY t.name ASC",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(out))
}

// ============================================================================
// Personal Shelves CRUD
// ============================================================================

pub async fn list_shelves(State(state): State<AppState>, AuthUser(user): AuthUser) -> AppResult<Json<Vec<ShelfDto>>> {
    let out: Vec<ShelfDto> = sqlx::query_as(
        "SELECT s.id, s.name, s.sort_order, COUNT(sb.book_id) AS book_count, s.created_at
         FROM shelves s LEFT JOIN shelf_books sb ON sb.shelf_id = s.id
         WHERE s.user_id = ?
         GROUP BY s.id ORDER BY s.sort_order ASC, s.created_at ASC",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(out))
}

pub async fn create_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<CreateShelfRequest>,
) -> AppResult<Json<ShelfDto>> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(AppError::BadRequest("书架名称长度需在 1–64 字符之间".into()));
    }
    let dup: Option<i64> = sqlx::query_scalar("SELECT 1 FROM shelves WHERE user_id = ? AND name = ?")
        .bind(&user.id)
        .bind(name)
        .fetch_optional(&state.db)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict("已存在同名书架".into()));
    }

    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    sqlx::query("INSERT INTO shelves (id, user_id, name, sort_order, created_at) VALUES (?, ?, ?, 0, ?)")
        .bind(&id)
        .bind(&user.id)
        .bind(name)
        .bind(now)
        .execute(&state.db)
        .await?;

    Ok(Json(ShelfDto { id, name: name.into(), sort_order: 0, book_count: 0, created_at: now }))
}

pub async fn delete_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let res = sqlx::query("DELETE FROM shelves WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("书架不存在".into()));
    }
    Ok(Json(OkResponse { ok: true }))
}

pub async fn add_book_to_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((shelf_id, book_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    ensure_user_shelf(&state.db, &shelf_id, &user.id).await?;
    ensure_book_exists(&state.db, &book_id).await?;
    sqlx::query("INSERT OR IGNORE INTO shelf_books (shelf_id, book_id, added_at) VALUES (?, ?, ?)")
        .bind(&shelf_id)
        .bind(&book_id)
        .bind(Utc::now())
        .execute(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn remove_book_from_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((shelf_id, book_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    ensure_user_shelf(&state.db, &shelf_id, &user.id).await?;
    sqlx::query("DELETE FROM shelf_books WHERE shelf_id = ? AND book_id = ?")
        .bind(&shelf_id)
        .bind(&book_id)
        .execute(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}
