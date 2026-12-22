use std::collections::HashMap;

use axum::extract::{Multipart, Path, Query, State};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

use crate::auth::{AdminUser, AuthUser};
use crate::db::{load_book, BookRow};
use crate::epub::{self, compute_sha256};
use crate::error::{bytes_response, require_non_empty, AppError, AppResult, OkResponse};
use crate::llm::resolve_target_lang;
use crate::state::AppState;
use crate::storage::epub_file_name;
use crate::translation::TranslationJobDto;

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
    pub active_translation_job: Option<TranslationJobDto>,
    pub state: ReadingStateDto,
}

#[derive(Debug, Default, Serialize)]
pub struct StatusCounts {
    pub all: usize,
    pub reading: usize,
    pub unread: usize,
    pub finished: usize,
}

#[derive(Debug, Deserialize)]
pub struct ListBooksQuery {
    pub status: Option<String>,
    pub lang: Option<String>,
    pub q: Option<String>,
    pub sort: Option<String>,
    pub limit: Option<usize>,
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
    state: &AppState, b: &BookRow, cached_chapters_count: usize,
    active_translation_job: Option<TranslationJobDto>, reading_state: ReadingStateDto,
) -> BookSummaryDto {
    let cover_url = state.storage.cover_version(b).map(|ver| format!("/api/v1/books/{}/cover?v={ver}", b.id));
    BookSummaryDto {
        cover_url, cached_chapters_count, active_translation_job, state: reading_state,
        id: b.id.clone(), title: b.title.clone(), authors: b.authors.clone(),
        language: b.language.clone(), chapter_count: b.chapter_count,
    }
}

// ============================================================================
// Admin Book Upload, Metadata & Delete
// ============================================================================

pub async fn upload_books(State(state): State<AppState>, AdminUser(_): AdminUser, mut multipart: Multipart) -> AppResult<Json<Value>> {
    let mut results = Vec::new();
    while let Some(field) = multipart.next_field().await.map_err(|e| AppError::BadRequest(format!("读取上传表单失败: {e}")))? {
        let filename = field.file_name().map(str::to_string).unwrap_or_else(|| "upload.epub".into());
        if !filename.to_ascii_lowercase().ends_with(".epub") {
            return Err(AppError::BadRequest(format!("MVP 仅支持标准 .epub 格式，不支持文件：{filename}")));
        }
        let bytes = field.bytes().await.map_err(|e| AppError::BadRequest(format!("读取文件字节失败: {e}")))?;
        if bytes.is_empty() { return Err(AppError::BadRequest(format!("文件为空：{filename}"))); }

        let id = compute_sha256(&bytes)[..16].to_string();
        if sqlx::query_scalar::<_, i64>("SELECT 1 FROM books WHERE id = ?").bind(&id).fetch_optional(&state.db).await?.is_some() {
            results.push(json!({ "id": id, "duplicate": true }));
            continue;
        }
        let meta = epub::read_metadata(bytes.clone(), &filename)
            .map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;
        let row = BookRow {
            id, storage_dir: state.storage.allocate_book_dir(&meta.authors, &meta.title),
            epub_filename: epub_file_name(&meta.title),
            cover_filename: meta.cover.as_ref().map(|c| format!("cover.{}", c.ext)),
            original_filename: filename, file_size: bytes.len() as i64,
            title: meta.title, authors: meta.authors, language: meta.language,
            description: meta.description, publisher: meta.publisher, isbn: meta.isbn,
            chapter_count: meta.chapter_count, created_at: Utc::now(),
        };
        let cover_arg = meta.cover.as_ref().zip(row.cover_filename.as_deref()).map(|(cov, cf)| (cf, cov.bytes.as_slice()));
        state.storage.write_new_book_bundle(&row, &bytes, cover_arg).await?;

        sqlx::query(
            "INSERT INTO books (id, storage_dir, epub_filename, cover_filename, original_filename, file_size,
                                title, authors, language, description, publisher, isbn, chapter_count, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&row.id).bind(&row.storage_dir).bind(&row.epub_filename).bind(&row.cover_filename)
        .bind(&row.original_filename).bind(row.file_size).bind(&row.title).bind(&row.authors).bind(&row.language)
        .bind(&row.description).bind(&row.publisher).bind(&row.isbn).bind(row.chapter_count).bind(row.created_at)
        .execute(&state.db).await?;
        results.push(json!({ "id": row.id, "duplicate": false }));
    }
    if results.is_empty() { return Err(AppError::BadRequest("未检测到上传的 .epub 文件".into())); }
    Ok(Json(json!({ "results": results })))
}

pub async fn update_book(
    State(state): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>, Json(req): Json<UpdateBookRequest>,
) -> AppResult<Json<OkResponse>> {
    let mut book = load_book(&state.db, &id).await?;
    if let Some(title) = req.title { book.title = require_non_empty(&title, "书名不能为空")?.into(); }
    for (dst, val) in [
        (&mut book.authors, req.authors), (&mut book.language, req.language),
        (&mut book.description, req.description), (&mut book.publisher, req.publisher), (&mut book.isbn, req.isbn),
    ] {
        if let Some(v) = val { *dst = v.trim().into(); }
    }
    book.storage_dir = state.storage.update_book_metadata_and_maybe_rename(&book).await?;
    sqlx::query("UPDATE books SET storage_dir = ?, title = ?, authors = ?, language = ?, description = ?, publisher = ?, isbn = ? WHERE id = ?")
        .bind(&book.storage_dir).bind(&book.title).bind(&book.authors).bind(&book.language)
        .bind(&book.description).bind(&book.publisher).bind(&book.isbn).bind(&id)
        .execute(&state.db).await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn replace_book_cover(
    State(state): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>, mut multipart: Multipart,
) -> AppResult<Json<OkResponse>> {
    let mut book = load_book(&state.db, &id).await?;
    let field = multipart.next_field().await.map_err(|e| AppError::BadRequest(format!("读取封面上传失败: {e}")))?
        .ok_or_else(|| AppError::BadRequest("缺少封面文件".into()))?;
    let ext = match field.content_type().unwrap_or("image/jpeg") {
        "image/png" => "png", "image/webp" => "webp", "image/gif" => "gif", "image/jpeg" | "image/jpg" => "jpg",
        _ => return Err(AppError::BadRequest("仅支持 JPG / PNG / WebP / GIF 封面图".into())),
    };
    let bytes = field.bytes().await.map_err(|e| AppError::BadRequest(format!("读取封面字节失败: {e}")))?;
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return Err(AppError::BadRequest("封面大小需在 1B – 10MB 之间".into()));
    }
    let new_cover = format!("cover.{ext}");
    let old_cover = book.cover_filename.replace(new_cover.clone());
    state.storage.replace_book_cover(&book, old_cover.as_deref(), &new_cover, &bytes).await?;
    sqlx::query("UPDATE books SET cover_filename = ? WHERE id = ?").bind(&book.cover_filename).bind(&id).execute(&state.db).await?;
    Ok(Json(OkResponse { ok: true }))
}

pub async fn delete_book(State(state): State<AppState>, AdminUser(_): AdminUser, Path(id): Path<String>) -> AppResult<Json<OkResponse>> {
    let book = load_book(&state.db, &id).await?;
    sqlx::query("DELETE FROM books WHERE id = ?").bind(&id).execute(&state.db).await?;
    state.translation.evict_book_caches(&book.id);
    let _ = state.storage.delete_book_bundle(&book).await;
    Ok(Json(OkResponse { ok: true }))
}

// ============================================================================
// Front-end Library Read, Streaming & Personal Organization
// ============================================================================

pub async fn list_books(
    State(state): State<AppState>, AuthUser(user): AuthUser, Query(query): Query<ListBooksQuery>,
) -> AppResult<Json<Value>> {
    let all_books: Vec<BookRow> = sqlx::query_as("SELECT * FROM books ORDER BY created_at DESC").fetch_all(&state.db).await?;
    if all_books.is_empty() {
        return Ok(Json(json!({ "items": [], "status_counts": StatusCounts::default() })));
    }
    let state_rows: Vec<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, last_read_at, status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ?",
    ).bind(&user.id).fetch_all(&state.db).await?;
    let mut state_map: HashMap<String, (ReadingStateDto, Option<DateTime<Utc>>)> =
        state_rows.into_iter().map(|r| (r.book_id, (r.state, r.last_read_at))).collect();

    let mut status_counts = StatusCounts { all: all_books.len(), ..Default::default() };
    let mut rows: Vec<(BookRow, ReadingStateDto, Option<DateTime<Utc>>)> = all_books.into_iter().map(|b| {
        let (st, lr) = state_map.remove(&b.id).unwrap_or((ReadingStateDto::default(), None));
        match st.status.as_str() {
            "reading" => status_counts.reading += 1, "unread" => status_counts.unread += 1,
            "finished" => status_counts.finished += 1, _ => {}
        }
        (b, st, lr)
    }).collect();

    if let Some(st) = query.status.as_deref().filter(|s| !s.is_empty() && *s != "all") { rows.retain(|(_, s, _)| s.status == st); }
    if let Some(lang) = query.lang.as_deref().filter(|s| !s.is_empty() && *s != "all") {
        let target = lang.to_ascii_lowercase();
        rows.retain(|(b, _, _)| { let bl = b.language.to_ascii_lowercase(); bl == target || bl.starts_with(&format!("{target}-")) });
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
    let mut shelf_job = state.translation.shelf_job();
    let mut items = Vec::with_capacity(rows.len());
    for (b, st, _) in rows {
        let cached = state.storage.cached_chapters_count(&b, &target_lang).await?;
        items.push(to_book_summary(&state, &b, cached, shelf_job.take_if(|j| j.book_id == b.id), st));
    }
    Ok(Json(json!({ "items": items, "status_counts": status_counts })))
}

pub async fn get_book_detail(State(state): State<AppState>, AuthUser(user): AuthUser, Path(id): Path<String>) -> AppResult<Json<Value>> {
    let book = load_book(&state.db, &id).await?;
    let toc = state.storage.get_manifest(&book).await.map(|m| m.toc.clone()).unwrap_or_default();
    let doc = state.storage.load_translation_doc(&book, &resolve_target_lang(&state.db).await?).await?;
    let reading_state: ReadingStateDto = sqlx::query_as(
        "SELECT status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    ).bind(&user.id).bind(&id).fetch_optional(&state.db).await?.unwrap_or_default();
    let highlights_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM highlights WHERE user_id = ? AND book_id = ?")
        .bind(&user.id).bind(&id).fetch_one(&state.db).await?;

    let summary = to_book_summary(&state, &book, doc.cached_chapters_count(), state.translation.active_job_progress(&book.id), reading_state);
    let mut out = serde_json::to_value(summary).map_err(|e| AppError::internal(e.to_string()))?;
    let cached_hrefs: Vec<&String> = doc.chapters.iter().filter(|(_, v)| !v.is_empty()).map(|(h, _)| h).collect();
    if let Some(obj) = out.as_object_mut() {
        obj.extend([
            ("file_size".into(), json!(book.file_size)),
            ("original_filename".into(), json!(book.original_filename)),
            ("description".into(), json!(book.description)),
            ("publisher".into(), json!(book.publisher)),
            ("isbn".into(), json!(book.isbn)),
            ("cached_spine_hrefs".into(), json!(cached_hrefs)),
            ("highlights_count".into(), json!(highlights_count as u64)),
            ("glossary_count".into(), json!(doc.glossary.len() as u64)),
            ("toc".into(), json!(toc)),
        ]);
    }
    Ok(Json(out))
}

pub async fn get_book_file(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    bytes_response(state.storage.read_book_epub_bytes(&book).await?, "application/epub+zip", Some("private, max-age=31536000, immutable"))
}

pub async fn get_book_cover(State(state): State<AppState>, AuthUser(_): AuthUser, Path(id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &id).await?;
    let (bytes, cover_name) = state.storage.read_book_cover_bytes(&book).await?;
    let mime = mime_guess::from_path(&cover_name).first_or_octet_stream().to_string();
    bytes_response(bytes, &mime, Some("public, max-age=604800, immutable"))
}

pub async fn upsert_reading_state(
    State(state): State<AppState>, AuthUser(user): AuthUser, Path(id): Path<String>, Json(req): Json<UpdateReadingStateRequest>,
) -> AppResult<Json<ReadingStateDto>> {
    load_book(&state.db, &id).await?;
    if let Some(st) = req.status.as_deref() && !matches!(st, "unread" | "reading" | "finished") {
        return Err(AppError::BadRequest("无效的阅读状态".into()));
    }
    if let Some(bm) = req.bilingual_mode.as_deref() && !matches!(bm, "original" | "dual" | "translated") {
        return Err(AppError::BadRequest("无效的双语模式".into()));
    }

    let existing: Option<UserBookStateRow> = sqlx::query_as(
        "SELECT book_id, last_read_at, status, anchor, spine_href, progression, total_progression, bilingual_mode
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    ).bind(&user.id).bind(&id).fetch_optional(&state.db).await?;
    let (mut cur, mut last_read_at) = match existing {
        Some(row) => (row.state, row.last_read_at),
        None => (ReadingStateDto { status: "reading".into(), ..Default::default() }, None),
    };
    let touched = req.anchor.is_some() || req.progression.is_some() || req.total_progression.is_some();

    if let Some(st) = req.status { cur.status = st; if cur.status == "finished" { cur.total_progression = 1.0; } }
    if req.anchor.is_some() { cur.anchor = req.anchor; }
    if req.spine_href.is_some() { cur.spine_href = req.spine_href; }
    if let Some(p) = req.progression { cur.progression = p.clamp(0.0, 1.0); }
    if let Some(tp) = req.total_progression { cur.total_progression = tp.clamp(0.0, 1.0); }
    if let Some(bm) = req.bilingual_mode { cur.bilingual_mode = bm; }
    if touched || (cur.status != "unread" && last_read_at.is_none()) { last_read_at = Some(Utc::now()); }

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
    .execute(&state.db).await?;
    Ok(Json(cur))
}
