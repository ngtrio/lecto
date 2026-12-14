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
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect, Set,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{AdminUser, AuthUser, OkResponse};
use crate::entities::{
    book_glossaries, book_tags, books, chapter_translations, highlights, shelf_books, shelves,
    tags, user_book_states,
};
use crate::epub::{compute_sha256, inspect_epub, preflight_translation, TocItem, TranslationPreflight};
use crate::error::{AppError, AppResult};
use crate::state::AppState;
use crate::storage::{BlobKind, StorageError};
use crate::translation::{load_active_translation_jobs_map, BookTranslationProgressDto};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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
            status: "unread".to_string(),
            locator_cfi: None,
            spine_href: None,
            progression: 0.0,
            total_progression: 0.0,
            bilingual_mode: "original".to_string(),
            last_read_at: None,
        }
    }
}

impl From<user_book_states::Model> for ReadingStateDto {
    fn from(m: user_book_states::Model) -> Self {
        let bilingual_mode = match m.bilingual_mode.as_str() {
            "original" | "dual" | "translated" => m.bilingual_mode,
            "mask" => "dual".to_string(),
            _ => "original".to_string(),
        };
        Self {
            status: m.status,
            locator_cfi: m.locator_cfi,
            spine_href: m.spine_href,
            progression: m.progression,
            total_progression: m.total_progression,
            bilingual_mode,
            last_read_at: m.last_read_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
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

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BookDetailDto {
    pub id: String,
    pub sha256: String,
    pub original_filename: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub format: String,
    pub file_size: i64,
    pub has_cover: bool,
    pub cover_url: Option<String>,
    pub chapter_count: i32,
    pub cached_chapters_count: usize,
    pub cached_spine_hrefs: Vec<String>,
    pub active_translation_job: Option<BookTranslationProgressDto>,
    pub highlights_count: u64,
    pub glossary_count: u64,
    pub toc: Vec<TocItem>,
    pub tags: Vec<String>,
    pub shelf_ids: Vec<String>,
    pub state: ReadingStateDto,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StatusCounts {
    pub all: usize,
    pub reading: usize,
    pub unread: usize,
    pub finished: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BookListResponse {
    pub items: Vec<BookSummaryDto>,
    pub total: usize,
    pub page: usize,
    pub limit: usize,
    pub status_counts: StatusCounts,
}

#[derive(Debug, Deserialize, IntoParams)]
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

#[derive(Debug, Serialize, ToSchema)]
pub struct UploadedBookResult {
    pub filename: String,
    pub duplicate: bool,
    pub book: BookSummaryDto,
    pub preflight: Option<TranslationPreflight>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UploadBooksResponse {
    pub results: Vec<UploadedBookResult>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateBookRequest {
    pub title: Option<String>,
    pub authors: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub publisher: Option<String>,
    pub isbn: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateReadingStateRequest {
    pub status: Option<String>,
    pub locator_cfi: Option<String>,
    pub spine_href: Option<String>,
    pub progression: Option<f64>,
    pub total_progression: Option<f64>,
    pub bilingual_mode: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TagDto {
    pub id: String,
    pub name: String,
    pub book_count: usize,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ShelfDto {
    pub id: String,
    pub name: String,
    pub sort_order: i32,
    pub book_count: usize,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateShelfRequest {
    pub name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateShelfRequest {
    pub name: Option<String>,
    pub sort_order: Option<i32>,
}

fn epub_blob_key(sha256: &str) -> String {
    format!("{sha256}.epub")
}

fn make_cover_url(book_id: &str, cover_hash: &Option<String>) -> Option<String> {
    cover_hash
        .as_ref()
        .map(|h| format!("/api/v1/books/{book_id}/cover?v={}", &h[..h.len().min(12)]))
}

async fn load_book_tags_map(
    state: &AppState,
    book_ids: &[String],
) -> AppResult<HashMap<String, Vec<String>>> {
    if book_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let joins = book_tags::Entity::find()
        .filter(book_tags::Column::BookId.is_in(book_ids.iter().cloned()))
        .all(&state.db)
        .await?;
    let all_tags = tags::Entity::find().all(&state.db).await?;
    let tag_name_by_id: HashMap<String, String> =
        all_tags.into_iter().map(|t| (t.id, t.name)).collect();

    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for j in joins {
        if let Some(name) = tag_name_by_id.get(&j.tag_id) {
            map.entry(j.book_id).or_default().push(name.clone());
        }
    }
    for v in map.values_mut() {
        v.sort();
    }
    Ok(map)
}

async fn load_user_shelves_map(
    state: &AppState,
    user_id: &str,
) -> AppResult<HashMap<String, Vec<String>>> {
    let user_shelves = shelves::Entity::find()
        .filter(shelves::Column::UserId.eq(user_id))
        .all(&state.db)
        .await?;
    let shelf_ids: Vec<String> = user_shelves.into_iter().map(|s| s.id).collect();
    if shelf_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let joins = shelf_books::Entity::find()
        .filter(shelf_books::Column::ShelfId.is_in(shelf_ids))
        .all(&state.db)
        .await?;

    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for j in joins {
        map.entry(j.book_id).or_default().push(j.shelf_id);
    }
    Ok(map)
}

async fn load_cached_chapters_map(
    state: &AppState,
    book_ids: &[String],
) -> AppResult<HashMap<String, HashSet<String>>> {
    if book_ids.is_empty() {
        return Ok(HashMap::new());
    }
    // Fetch only DISTINCT (book_id, spine_href) pairs — never load `translated_text` blobs here.
    let pairs: Vec<(String, String)> = chapter_translations::Entity::find()
        .filter(chapter_translations::Column::BookId.is_in(book_ids.iter().cloned()))
        .select_only()
        .column(chapter_translations::Column::BookId)
        .column(chapter_translations::Column::SpineHref)
        .distinct()
        .into_tuple()
        .all(&state.db)
        .await?;
    let mut map: HashMap<String, HashSet<String>> = HashMap::new();
    for (book_id, spine_href) in pairs {
        map.entry(book_id).or_default().insert(spine_href);
    }
    Ok(map)
}

async fn build_book_summary(
    state: &AppState,
    user_id: &str,
    book: books::Model,
) -> AppResult<BookSummaryDto> {
    let ids = vec![book.id.clone()];
    let mut tags_map = load_book_tags_map(state, &ids).await?;
    let mut shelves_map = load_user_shelves_map(state, user_id).await?;
    let mut cached_map = load_cached_chapters_map(state, &ids).await?;
    let mut jobs_map = load_active_translation_jobs_map(&state.db, &state.translation, &ids).await?;
    let ubs = user_book_states::Entity::find()
        .filter(user_book_states::Column::UserId.eq(user_id))
        .filter(user_book_states::Column::BookId.eq(&book.id))
        .one(&state.db)
        .await?;

    let cover_url = make_cover_url(&book.id, &book.cover_hash);
    let has_cover = book.cover_hash.is_some();
    Ok(BookSummaryDto {
        tags: tags_map.remove(&book.id).unwrap_or_default(),
        shelf_ids: shelves_map.remove(&book.id).unwrap_or_default(),
        cached_chapters_count: cached_map.remove(&book.id).map(|s| s.len()).unwrap_or(0),
        active_translation_job: jobs_map.remove(&book.id),
        state: ubs.map(ReadingStateDto::from).unwrap_or_default(),
        id: book.id,
        title: book.title,
        authors: book.authors,
        language: book.language,
        format: book.format,
        file_size: book.file_size,
        has_cover,
        cover_url,
        chapter_count: book.chapter_count,
        created_at: book.created_at,
        updated_at: book.updated_at,
    })
}

async fn sync_book_tags(state: &AppState, book_id: &str, raw_tags: &[String]) -> AppResult<()> {
    book_tags::Entity::delete_many()
        .filter(book_tags::Column::BookId.eq(book_id))
        .exec(&state.db)
        .await?;

    let mut seen = HashSet::new();
    for raw in raw_tags {
        let norm = raw.trim().to_lowercase();
        if norm.is_empty() || !seen.insert(norm.clone()) {
            continue;
        }
        let tag_id = match tags::Entity::find()
            .filter(tags::Column::Name.eq(&norm))
            .one(&state.db)
            .await?
        {
            Some(existing) => existing.id,
            None => {
                let id = Uuid::now_v7().to_string();
                tags::ActiveModel {
                    id: Set(id.clone()),
                    name: Set(norm),
                    created_at: Set(Utc::now()),
                }
                .insert(&state.db)
                .await?;
                id
            }
        };

        book_tags::ActiveModel {
            book_id: Set(book_id.to_string()),
            tag_id: Set(tag_id),
        }
        .insert(&state.db)
        .await?;
    }
    Ok(())
}

// ============================================================================
// Admin Book Upload, Preflight, Metadata & Delete
// ============================================================================

#[utoipa::path(
    post,
    path = "/api/v1/admin/books/upload",
    responses((status = 200, body = UploadBooksResponse)),
    tag = "admin"
)]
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
        let filename = field
            .file_name()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "upload.epub".to_string());

        if !filename.to_ascii_lowercase().ends_with(".epub") {
            return Err(AppError::BadRequest(format!(
                "MVP 仅支持标准 .epub 格式，不支持文件：{filename}"
            )));
        }

        let bytes = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("读取文件字节失败: {e}")))?;
        if bytes.is_empty() {
            return Err(AppError::BadRequest(format!("文件为空：{filename}")));
        }

        let sha256 = compute_sha256(&bytes);
        if let Some(existing) = books::Entity::find()
            .filter(books::Column::Sha256.eq(&sha256))
            .one(&state.db)
            .await?
        {
            let summary = build_book_summary(&state, &admin.id, existing).await?;
            results.push(UploadedBookResult {
                filename,
                duplicate: true,
                book: summary,
                preflight: None,
            });
            continue;
        }

        let inspected = inspect_epub(&bytes, &filename)
            .map_err(|e| AppError::BadRequest(format!("解析 EPUB 失败（{filename}）: {e}")))?;
        let preflight = preflight_translation(&bytes, &filename, "zh-CN").ok();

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
        let normalized_lang = if inspected.language.trim().is_empty() {
            preflight
                .as_ref()
                .map(|p| p.detected_language.clone())
                .unwrap_or_default()
        } else {
            inspected.language.clone()
        };

        let inserted = books::ActiveModel {
            id: Set(book_id),
            sha256: Set(inspected.sha256),
            partial_md5: Set(inspected.partial_md5),
            format: Set("epub".to_string()),
            original_filename: Set(filename.clone()),
            file_size: Set(bytes.len() as i64),
            title: Set(inspected.title),
            authors: Set(inspected.authors),
            language: Set(normalized_lang),
            description: Set(inspected.description),
            publisher: Set(inspected.publisher),
            isbn: Set(inspected.isbn),
            cover_hash: Set(cover_hash),
            toc_json: Set(serde_json::to_value(&inspected.toc).unwrap_or_default()),
            chapter_count: Set(inspected.spine.len() as i32),
            visibility: Set("shared".to_string()),
            uploaded_by: Set(admin.id.clone()),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&state.db)
        .await?;

        let summary = build_book_summary(&state, &admin.id, inserted).await?;
        results.push(UploadedBookResult {
            filename,
            duplicate: false,
            book: summary,
            preflight,
        });
    }

    if results.is_empty() {
        return Err(AppError::BadRequest("未检测到上传的 .epub 文件".to_string()));
    }

    Ok(Json(UploadBooksResponse { results }))
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/books/{id}/translation-preflight",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = TranslationPreflight)),
    tag = "admin"
)]
pub async fn get_translation_preflight(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<TranslationPreflight>> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let bytes = state
        .storage
        .get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256))
        .await
        .map_err(|e| AppError::internal(format!("读取原书失败: {e}")))?;

    let report = preflight_translation(&bytes, &book.original_filename, "zh-CN")
        .map_err(|e| AppError::internal(format!("体检解析失败: {e}")))?;

    Ok(Json(report))
}

#[utoipa::path(
    patch,
    path = "/api/v1/admin/books/{id}",
    params(("id" = String, Path, description = "Book ID")),
    request_body = UpdateBookRequest,
    responses((status = 200, body = BookSummaryDto)),
    tag = "admin"
)]
pub async fn update_book(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateBookRequest>,
) -> AppResult<Json<BookSummaryDto>> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let mut active: books::ActiveModel = book.into();
    if let Some(title) = req.title {
        let t = title.trim();
        if t.is_empty() {
            return Err(AppError::BadRequest("书名不能为空".to_string()));
        }
        active.title = Set(t.to_string());
    }
    if let Some(authors) = req.authors {
        active.authors = Set(authors.trim().to_string());
    }
    if let Some(language) = req.language {
        active.language = Set(language.trim().to_string());
    }
    if let Some(description) = req.description {
        active.description = Set(description.trim().to_string());
    }
    if let Some(publisher) = req.publisher {
        active.publisher = Set(publisher.trim().to_string());
    }
    if let Some(isbn) = req.isbn {
        active.isbn = Set(isbn.trim().to_string());
    }
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    if let Some(tag_list) = req.tags {
        sync_book_tags(&state, &id, &tag_list).await?;
    }

    let summary = build_book_summary(&state, &admin.id, updated).await?;
    Ok(Json(summary))
}

#[utoipa::path(
    put,
    path = "/api/v1/admin/books/{id}/cover",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = BookSummaryDto)),
    tag = "admin"
)]
pub async fn replace_book_cover(
    State(state): State<AppState>,
    AdminUser(admin): AdminUser,
    Path(id): Path<String>,
    mut multipart: Multipart,
) -> AppResult<Json<BookSummaryDto>> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let field = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("读取封面上传失败: {e}")))?
        .ok_or_else(|| AppError::BadRequest("缺少封面文件".to_string()))?;

    let content_type = field.content_type().unwrap_or("image/jpeg").to_string();
    let ext = match content_type.as_str() {
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/jpeg" | "image/jpg" => "jpg",
        _ => return Err(AppError::BadRequest("仅支持 JPG / PNG / WebP / GIF 封面图".to_string())),
    };

    let bytes = field
        .bytes()
        .await
        .map_err(|e| AppError::BadRequest(format!("读取封面字节失败: {e}")))?;
    if bytes.is_empty() || bytes.len() > 10 * 1024 * 1024 {
        return Err(AppError::BadRequest("封面大小需在 1B – 10MB 之间".to_string()));
    }

    let cover_key = format!("{}.{ext}", compute_sha256(&bytes));
    state
        .storage
        .put_immutable(BlobKind::Cover, &cover_key, &bytes)
        .await
        .map_err(|e| AppError::internal(format!("写入封面失败: {e}")))?;

    let mut active: books::ActiveModel = book.into();
    active.cover_hash = Set(Some(cover_key));
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    Ok(Json(build_book_summary(&state, &admin.id, updated).await?))
}

#[utoipa::path(
    delete,
    path = "/api/v1/admin/books/{id}",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = OkResponse)),
    tag = "admin"
)]
pub async fn delete_book(
    State(state): State<AppState>,
    AdminUser(_admin): AdminUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    books::Entity::delete_by_id(&id).exec(&state.db).await?;

    // Clean up immutable files
    let _ = state
        .storage
        .delete(BlobKind::Book, &epub_blob_key(&book.sha256))
        .await;
    if let Some(ch) = book.cover_hash {
        let other_refs = books::Entity::find()
            .filter(books::Column::CoverHash.eq(&ch))
            .count(&state.db)
            .await?;
        if other_refs == 0 {
            let _ = state.storage.delete(BlobKind::Cover, &ch).await;
        }
    }

    Ok(Json(OkResponse { ok: true }))
}

// ============================================================================
// Front-end Library Read, Streaming & Personal Organization
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/books",
    params(ListBooksQuery),
    responses((status = 200, body = BookListResponse)),
    tag = "library"
)]
pub async fn list_books(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Query(query): Query<ListBooksQuery>,
) -> AppResult<Json<BookListResponse>> {
    let all_books = books::Entity::find()
        .order_by_desc(books::Column::CreatedAt)
        .all(&state.db)
        .await?;

    let book_ids: Vec<String> = all_books.iter().map(|b| b.id.clone()).collect();
    let mut tags_map = load_book_tags_map(&state, &book_ids).await?;
    let mut shelves_map = load_user_shelves_map(&state, &user.id).await?;
    let mut cached_map = load_cached_chapters_map(&state, &book_ids).await?;
    let mut jobs_map = load_active_translation_jobs_map(&state.db, &state.translation, &book_ids).await?;

    let states = user_book_states::Entity::find()
        .filter(user_book_states::Column::UserId.eq(&user.id))
        .all(&state.db)
        .await?;
    let mut state_map: HashMap<String, ReadingStateDto> = states
        .into_iter()
        .map(|s| (s.book_id.clone(), ReadingStateDto::from(s)))
        .collect();

    let mut summaries: Vec<BookSummaryDto> = all_books
        .into_iter()
        .map(|b| {
            let cover_url = make_cover_url(&b.id, &b.cover_hash);
            let has_cover = b.cover_hash.is_some();
            BookSummaryDto {
                tags: tags_map.remove(&b.id).unwrap_or_default(),
                shelf_ids: shelves_map.remove(&b.id).unwrap_or_default(),
                cached_chapters_count: cached_map.remove(&b.id).map(|s| s.len()).unwrap_or(0),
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

    let status_counts = StatusCounts {
        all: summaries.len(),
        reading: summaries.iter().filter(|b| b.state.status == "reading").count(),
        unread: summaries.iter().filter(|b| b.state.status == "unread").count(),
        finished: summaries.iter().filter(|b| b.state.status == "finished").count(),
    };

    // Apply filters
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
        summaries.retain(|b| {
            b.title.to_lowercase().contains(&ql) || b.authors.to_lowercase().contains(&ql)
        });
    }

    // Apply sort
    match query.sort.as_deref().unwrap_or("last_read") {
        "title" => summaries.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        "author" => summaries.sort_by(|a, b| a.authors.to_lowercase().cmp(&b.authors.to_lowercase())),
        "added" => summaries.sort_by(|a, b| b.created_at.cmp(&a.created_at)),
        _ => summaries.sort_by(|a, b| {
            b.state
                .last_read_at
                .cmp(&a.state.last_read_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        }),
    }

    let total = summaries.len();
    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(60).clamp(1, 200);
    let start = (page - 1) * limit;
    let items = if start < total {
        summaries.into_iter().skip(start).take(limit).collect()
    } else {
        Vec::new()
    };

    Ok(Json(BookListResponse {
        items,
        total,
        page,
        limit,
        status_counts,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = BookDetailDto)),
    tag = "library"
)]
pub async fn get_book_detail(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<BookDetailDto>> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let ids = vec![book.id.clone()];
    let mut tags_map = load_book_tags_map(&state, &ids).await?;
    let mut shelves_map = load_user_shelves_map(&state, &user.id).await?;
    let mut cached_map = load_cached_chapters_map(&state, &ids).await?;
    let mut jobs_map = load_active_translation_jobs_map(&state.db, &state.translation, &ids).await?;
    let cached_set = cached_map.remove(&book.id).unwrap_or_default();
    let mut cached_spine_hrefs: Vec<String> = cached_set.into_iter().collect();
    cached_spine_hrefs.sort();

    let ubs = user_book_states::Entity::find()
        .filter(user_book_states::Column::UserId.eq(&user.id))
        .filter(user_book_states::Column::BookId.eq(&book.id))
        .one(&state.db)
        .await?;

    let highlights_count = highlights::Entity::find()
        .filter(highlights::Column::UserId.eq(&user.id))
        .filter(highlights::Column::BookId.eq(&book.id))
        .count(&state.db)
        .await?;

    let glossary_count = book_glossaries::Entity::find()
        .filter(book_glossaries::Column::BookId.eq(&book.id))
        .count(&state.db)
        .await?;

    let toc: Vec<TocItem> = serde_json::from_value(book.toc_json).unwrap_or_default();
    let cover_url = make_cover_url(&book.id, &book.cover_hash);
    let has_cover = book.cover_hash.is_some();

    Ok(Json(BookDetailDto {
        cached_chapters_count: cached_spine_hrefs.len(),
        cached_spine_hrefs,
        active_translation_job: jobs_map.remove(&book.id),
        highlights_count,
        glossary_count,
        toc,
        tags: tags_map.remove(&book.id).unwrap_or_default(),
        shelf_ids: shelves_map.remove(&book.id).unwrap_or_default(),
        state: ubs.map(ReadingStateDto::from).unwrap_or_default(),
        id: book.id,
        sha256: book.sha256,
        original_filename: book.original_filename,
        title: book.title,
        authors: book.authors,
        language: book.language,
        description: book.description,
        publisher: book.publisher,
        isbn: book.isbn,
        format: book.format,
        file_size: book.file_size,
        has_cover,
        cover_url,
        chapter_count: book.chapter_count,
        created_at: book.created_at,
        updated_at: book.updated_at,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/file",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, description = "EPUB file stream")),
    tag = "library"
)]
pub async fn get_book_file(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let etag = format!("\"{}\"", book.sha256);
    const FILE_CACHE_CONTROL: &str = "private, max-age=31536000, immutable";

    // Check conditional ETag before touching disk blob storage (zero disk I/O on 304).
    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if etag_matches(inm, &book.sha256) {
            let resp = Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(ETAG, &etag)
                .header(CACHE_CONTROL, FILE_CACHE_CONTROL)
                .body(Body::empty())
                .map_err(|e| AppError::internal(e.to_string()))?;
            return Ok(resp);
        }
    }

    let bytes = state
        .storage
        .get_bytes(BlobKind::Book, &epub_blob_key(&book.sha256))
        .await
        .map_err(|e| match e {
            StorageError::NotFound(_) => AppError::NotFound("电子书文件缺失".to_string()),
            other => AppError::internal(other.to_string()),
        })?;

    let total = bytes.len();
    let safe_name = book
        .original_filename
        .replace('"', "")
        .replace('\n', "")
        .replace('\r', "");

    if let Some(range_hdr) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
        if let Some((start, end)) = parse_single_range(range_hdr, total) {
            let slice = bytes[start..=end].to_vec();
            let resp = Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(CONTENT_TYPE, "application/epub+zip")
                .header(ACCEPT_RANGES, "bytes")
                .header(ETAG, &etag)
                .header(CACHE_CONTROL, FILE_CACHE_CONTROL)
                .header(CONTENT_LENGTH, slice.len())
                .header(CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
                .body(Body::from(slice))
                .map_err(|e| AppError::internal(e.to_string()))?;
            return Ok(resp);
        }
    }

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/epub+zip")
        .header(ACCEPT_RANGES, "bytes")
        .header(ETAG, &etag)
        .header(CACHE_CONTROL, FILE_CACHE_CONTROL)
        .header(CONTENT_LENGTH, total)
        .header(
            CONTENT_DISPOSITION,
            format!("inline; filename=\"{safe_name}\""),
        )
        .body(Body::from(bytes))
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(resp)
}

fn etag_matches(if_none_match: &str, sha256: &str) -> bool {
    for raw in if_none_match.split(',') {
        let token = raw.trim();
        if token == "*" {
            return true;
        }
        let stripped = token
            .strip_prefix("W/")
            .or_else(|| token.strip_prefix("w/"))
            .unwrap_or(token)
            .trim()
            .trim_matches('"');
        if stripped == sha256 {
            return true;
        }
    }
    false
}

fn parse_single_range(header: &str, total: usize) -> Option<(usize, usize)> {
    if total == 0 {
        return None;
    }
    let spec = header.strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (s, e) = spec.split_once('-')?;
    let start: usize = if s.is_empty() {
        let suffix: usize = e.parse().ok()?;
        total.saturating_sub(suffix)
    } else {
        s.parse().ok()?
    };
    let end: usize = if e.is_empty() {
        total - 1
    } else {
        e.parse::<usize>().ok()?.min(total - 1)
    };
    if start <= end && start < total {
        Some((start, end))
    } else {
        None
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/cover",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, description = "Book cover image")),
    tag = "library"
)]
pub async fn get_book_cover(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Response> {
    let book = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let cover_key = book
        .cover_hash
        .ok_or_else(|| AppError::NotFound("该书籍无封面图".to_string()))?;

    let bytes = state
        .storage
        .get_bytes(BlobKind::Cover, &cover_key)
        .await
        .map_err(|_| AppError::NotFound("封面文件不存在".to_string()))?;

    let mime = mime_guess::from_path(&cover_key)
        .first_or_octet_stream()
        .to_string();

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, "public, max-age=604800, immutable")
        .body(Body::from(bytes))
        .map_err(|e| AppError::internal(e.to_string()))?;
    Ok(resp)
}

#[utoipa::path(
    put,
    path = "/api/v1/books/{id}/state",
    params(("id" = String, Path, description = "Book ID")),
    request_body = UpdateReadingStateRequest,
    responses((status = 200, body = ReadingStateDto)),
    tag = "reader"
)]
pub async fn upsert_reading_state(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateReadingStateRequest>,
) -> AppResult<Json<ReadingStateDto>> {
    let _ = books::Entity::find_by_id(&id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    if let Some(st) = req.status.as_deref() {
        if !matches!(st, "unread" | "reading" | "finished") {
            return Err(AppError::BadRequest("无效的阅读状态".to_string()));
        }
    }
    if let Some(bm) = req.bilingual_mode.as_deref() {
        if !matches!(bm, "original" | "dual" | "translated") {
            return Err(AppError::BadRequest("无效的双语模式".to_string()));
        }
    }

    let now = Utc::now();
    let existing = user_book_states::Entity::find()
        .filter(user_book_states::Column::UserId.eq(&user.id))
        .filter(user_book_states::Column::BookId.eq(&id))
        .one(&state.db)
        .await?;

    let saved = match existing {
        Some(ex) => {
            let mut active: user_book_states::ActiveModel = ex.clone().into();
            if let Some(st) = req.status {
                if st == "reading" && ex.started_at.is_none() {
                    active.started_at = Set(Some(now));
                }
                if st == "finished" {
                    active.finished_at = Set(Some(now));
                    active.total_progression = Set(1.0);
                }
                active.status = Set(st);
            }
            if req.locator_cfi.is_some() {
                active.locator_cfi = Set(req.locator_cfi);
                active.last_read_at = Set(Some(now));
            }
            if req.spine_href.is_some() {
                active.spine_href = Set(req.spine_href);
            }
            if let Some(p) = req.progression {
                active.progression = Set(p.clamp(0.0, 1.0));
                active.last_read_at = Set(Some(now));
            }
            if let Some(tp) = req.total_progression {
                active.total_progression = Set(tp.clamp(0.0, 1.0));
                active.last_read_at = Set(Some(now));
            }
            if let Some(bm) = req.bilingual_mode {
                active.bilingual_mode = Set(bm);
            }
            active.updated_at = Set(now);
            active.update(&state.db).await?
        }
        None => {
            let status = req.status.unwrap_or_else(|| "reading".to_string());
            let total_prog = if status == "finished" {
                1.0
            } else {
                req.total_progression.unwrap_or(0.0).clamp(0.0, 1.0)
            };
            user_book_states::ActiveModel {
                id: Set(Uuid::now_v7().to_string()),
                user_id: Set(user.id),
                book_id: Set(id),
                status: Set(status.clone()),
                locator_cfi: Set(req.locator_cfi),
                spine_href: Set(req.spine_href),
                progression: Set(req.progression.unwrap_or(0.0).clamp(0.0, 1.0)),
                total_progression: Set(total_prog),
                bilingual_mode: Set(req.bilingual_mode.unwrap_or_else(|| "original".to_string())),
                started_at: Set(if status != "unread" { Some(now) } else { None }),
                finished_at: Set(if status == "finished" { Some(now) } else { None }),
                last_read_at: Set(if status != "unread" { Some(now) } else { None }),
                updated_at: Set(now),
            }
            .insert(&state.db)
            .await?
        }
    };

    Ok(Json(ReadingStateDto::from(saved)))
}

#[utoipa::path(
    get,
    path = "/api/v1/tags",
    responses((status = 200, body = Vec<TagDto>)),
    tag = "library"
)]
pub async fn list_tags(
    State(state): State<AppState>,
    AuthUser(_user): AuthUser,
) -> AppResult<Json<Vec<TagDto>>> {
    let all_tags = tags::Entity::find()
        .order_by_asc(tags::Column::Name)
        .all(&state.db)
        .await?;
    let joins = book_tags::Entity::find().all(&state.db).await?;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for j in joins {
        *counts.entry(j.tag_id).or_default() += 1;
    }
    let out = all_tags
        .into_iter()
        .filter_map(|t| {
            let c = counts.get(&t.id).copied().unwrap_or(0);
            if c > 0 {
                Some(TagDto {
                    id: t.id,
                    name: t.name,
                    book_count: c,
                })
            } else {
                None
            }
        })
        .collect();
    Ok(Json(out))
}

// ============================================================================
// Personal Shelves CRUD
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/shelves",
    responses((status = 200, body = Vec<ShelfDto>)),
    tag = "shelves"
)]
pub async fn list_shelves(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> AppResult<Json<Vec<ShelfDto>>> {
    let list = shelves::Entity::find()
        .filter(shelves::Column::UserId.eq(&user.id))
        .order_by_asc(shelves::Column::SortOrder)
        .order_by_asc(shelves::Column::CreatedAt)
        .all(&state.db)
        .await?;

    let ids: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
    let joins = if ids.is_empty() {
        Vec::new()
    } else {
        shelf_books::Entity::find()
            .filter(shelf_books::Column::ShelfId.is_in(ids))
            .all(&state.db)
            .await?
    };
    let mut counts: HashMap<String, usize> = HashMap::new();
    for j in joins {
        *counts.entry(j.shelf_id).or_default() += 1;
    }

    Ok(Json(
        list.into_iter()
            .map(|s| ShelfDto {
                book_count: counts.get(&s.id).copied().unwrap_or(0),
                id: s.id,
                name: s.name,
                sort_order: s.sort_order,
                created_at: s.created_at,
            })
            .collect(),
    ))
}

#[utoipa::path(
    post,
    path = "/api/v1/shelves",
    request_body = CreateShelfRequest,
    responses((status = 200, body = ShelfDto)),
    tag = "shelves"
)]
pub async fn create_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Json(req): Json<CreateShelfRequest>,
) -> AppResult<Json<ShelfDto>> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 64 {
        return Err(AppError::BadRequest("书架名称长度需在 1–64 字符之间".to_string()));
    }
    let dup = shelves::Entity::find()
        .filter(shelves::Column::UserId.eq(&user.id))
        .filter(shelves::Column::Name.eq(name))
        .one(&state.db)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict("已存在同名书架".to_string()));
    }

    let now = Utc::now();
    let created = shelves::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        user_id: Set(user.id),
        name: Set(name.to_string()),
        sort_order: Set(0),
        created_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    Ok(Json(ShelfDto {
        id: created.id,
        name: created.name,
        sort_order: created.sort_order,
        book_count: 0,
        created_at: created.created_at,
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/shelves/{id}",
    params(("id" = String, Path, description = "Shelf ID")),
    request_body = UpdateShelfRequest,
    responses((status = 200, body = ShelfDto)),
    tag = "shelves"
)]
pub async fn update_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateShelfRequest>,
) -> AppResult<Json<ShelfDto>> {
    let shelf = shelves::Entity::find_by_id(&id)
        .filter(shelves::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书架不存在".to_string()))?;

    let mut active: shelves::ActiveModel = shelf.into();
    if let Some(name) = req.name {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest("书架名称不能为空".to_string()));
        }
        active.name = Set(trimmed.to_string());
    }
    if let Some(order) = req.sort_order {
        active.sort_order = Set(order);
    }
    let updated = active.update(&state.db).await?;
    let cnt = shelf_books::Entity::find()
        .filter(shelf_books::Column::ShelfId.eq(&updated.id))
        .count(&state.db)
        .await? as usize;

    Ok(Json(ShelfDto {
        id: updated.id,
        name: updated.name,
        sort_order: updated.sort_order,
        book_count: cnt,
        created_at: updated.created_at,
    }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/shelves/{id}",
    params(("id" = String, Path, description = "Shelf ID")),
    responses((status = 200, body = OkResponse)),
    tag = "shelves"
)]
pub async fn delete_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let shelf = shelves::Entity::find_by_id(&id)
        .filter(shelves::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书架不存在".to_string()))?;

    shelves::Entity::delete_by_id(shelf.id)
        .exec(&state.db)
        .await?;
    Ok(Json(OkResponse { ok: true }))
}

#[utoipa::path(
    put,
    path = "/api/v1/shelves/{id}/books/{book_id}",
    params(
        ("id" = String, Path, description = "Shelf ID"),
        ("book_id" = String, Path, description = "Book ID")
    ),
    responses((status = 200, body = OkResponse)),
    tag = "shelves"
)]
pub async fn add_book_to_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((shelf_id, book_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let _ = shelves::Entity::find_by_id(&shelf_id)
        .filter(shelves::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书架不存在".to_string()))?;

    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let existing = shelf_books::Entity::find()
        .filter(shelf_books::Column::ShelfId.eq(&shelf_id))
        .filter(shelf_books::Column::BookId.eq(&book_id))
        .one(&state.db)
        .await?;
    if existing.is_none() {
        shelf_books::ActiveModel {
            shelf_id: Set(shelf_id),
            book_id: Set(book_id),
            added_at: Set(Utc::now()),
        }
        .insert(&state.db)
        .await?;
    }

    Ok(Json(OkResponse { ok: true }))
}

#[utoipa::path(
    delete,
    path = "/api/v1/shelves/{id}/books/{book_id}",
    params(
        ("id" = String, Path, description = "Shelf ID"),
        ("book_id" = String, Path, description = "Book ID")
    ),
    responses((status = 200, body = OkResponse)),
    tag = "shelves"
)]
pub async fn remove_book_from_shelf(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path((shelf_id, book_id)): Path<(String, String)>,
) -> AppResult<Json<OkResponse>> {
    let _ = shelves::Entity::find_by_id(&shelf_id)
        .filter(shelves::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书架不存在".to_string()))?;

    shelf_books::Entity::delete_many()
        .filter(shelf_books::Column::ShelfId.eq(&shelf_id))
        .filter(shelf_books::Column::BookId.eq(&book_id))
        .exec(&state.db)
        .await?;

    Ok(Json(OkResponse { ok: true }))
}
