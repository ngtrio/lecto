//! Reader domain: streaming EPUB manifest/chapters/assets,
//! per-user Highlights & Notes CRUD, and Obsidian-friendly Markdown export.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AuthUser, OkResponse};
use crate::db::ensure_book_exists;
use crate::epub::{BookManifest, ChapterContent, EpubArchive, EpubError, TocItem};
use crate::error::{AppError, AppResult};
use crate::library::{epub_blob_key, load_book, BookRow};
use crate::state::AppState;
use crate::storage::BlobKind;

pub const VALID_HIGHLIGHT_COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct HighlightDto {
    pub id: String,
    pub book_id: String,
    pub spine_href: String,
    pub chapter_title: String,
    pub anchor: String,
    pub block_index: Option<i32>,
    pub quoted_text: String,
    pub prefix_context: String,
    pub suffix_context: String,
    pub color: String,
    pub note: String,
    pub created_at: DateTime<Utc>,
}

macro_rules! highlight_cols {
    () => {
        "id, book_id, spine_href, chapter_title, anchor, block_index, quoted_text, prefix_context, suffix_context, color, note, created_at"
    };
}

#[derive(Debug, Deserialize)]
pub struct ChapterContentQuery {
    pub href: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateHighlightRequest {
    pub spine_href: String,
    pub chapter_title: Option<String>,
    pub anchor: String,
    pub block_index: Option<i32>,
    pub quoted_text: String,
    pub prefix_context: Option<String>,
    pub suffix_context: Option<String>,
    pub color: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateHighlightRequest {
    pub color: Option<String>,
    pub note: Option<String>,
}

fn validate_color(color: &str) -> AppResult<&'static str> {
    let lower = color.trim().to_ascii_lowercase();
    VALID_HIGHLIGHT_COLORS
        .into_iter()
        .find(|&c| c == lower)
        .ok_or_else(|| AppError::BadRequest("无效的高亮颜色，仅支持 yellow / green / blue / pink / purple".into()))
}

fn require_non_empty<'a>(val: &'a str, msg: &str) -> AppResult<&'a str> {
    let s = val.trim();
    if s.is_empty() { Err(AppError::BadRequest(msg.into())) } else { Ok(s) }
}

fn flatten_toc_order(items: &[TocItem], out: &mut Vec<(String, String)>) {
    for item in items {
        let base_href = item.href.split('#').next().unwrap_or(&item.href).trim().to_string();
        if !base_href.is_empty() && !out.iter().any(|(h, _)| h == &base_href) {
            out.push((base_href, item.title.clone()));
        }
        flatten_toc_order(&item.children, out);
    }
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ").replace('\r', "")
}

fn export_highlights_markdown(
    book: &BookRow,
    toc: &[TocItem],
    items: &[HighlightDto],
    exported_at: DateTime<Utc>,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "---");
    let _ = writeln!(out, "title: \"{}\"", yaml_escape(&book.title));
    let _ = writeln!(out, "author: \"{}\"", yaml_escape(&book.authors));
    if !book.language.trim().is_empty() {
        let _ = writeln!(out, "language: \"{}\"", yaml_escape(&book.language));
    }
    let _ = writeln!(out, "exported_at: \"{}\"", exported_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let _ = writeln!(out, "highlights_count: {}", items.len());
    out.push_str("tags:\n  - lecto\n  - reading-notes\n---\n\n");

    let author_display = if book.authors.trim().is_empty() { "未知作者" } else { book.authors.trim() };
    let _ = writeln!(out, "# {}\n", book.title.trim());
    let _ = writeln!(out, "> 作者：{} · 导出于 {} · 共 {} 条划线\n", author_display, exported_at.format("%Y-%m-%d"), items.len());

    if items.is_empty() {
        out.push_str("*暂无划线或笔记。*\n");
        return out;
    }

    let mut toc_flat = Vec::new();
    flatten_toc_order(toc, &mut toc_flat);
    let toc_order: HashMap<String, usize> = toc_flat.iter().enumerate().map(|(i, (h, _))| (h.clone(), i)).collect();
    let toc_title: HashMap<String, String> = toc_flat.into_iter().collect();

    let mut idx_by_href: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<(String, (usize, usize), Vec<&HighlightDto>)> = Vec::new();
    for (pos, h) in items.iter().enumerate() {
        let href = h.spine_href.split('#').next().unwrap_or(&h.spine_href).trim().to_string();
        if let Some(&idx) = idx_by_href.get(&href) {
            groups[idx].2.push(h);
        } else {
            let title = if !h.chapter_title.trim().is_empty() {
                h.chapter_title.trim().to_string()
            } else if let Some(t) = toc_title.get(&href) {
                t.clone()
            } else if !href.is_empty() {
                href.clone()
            } else {
                "未分章节".into()
            };
            let toc_pos = toc_order.get(&href).copied().unwrap_or(usize::MAX);
            idx_by_href.insert(href, groups.len());
            groups.push((title, (toc_pos, pos), vec![h]));
        }
    }
    groups.sort_by_key(|g| g.1);

    for (g_idx, (title, _, entries)) in groups.into_iter().enumerate() {
        if g_idx > 0 { out.push_str("\n---\n\n"); }
        let _ = writeln!(out, "## {title}\n");
        for (e_idx, h) in entries.into_iter().enumerate() {
            if e_idx > 0 { out.push('\n'); }
            for line in h.quoted_text.trim().lines() {
                let l = line.trim();
                if l.is_empty() { out.push_str(">\n"); } else { let _ = writeln!(out, "> {l}"); }
            }
            out.push('\n');
            let note = h.note.trim();
            if !note.is_empty() {
                let _ = writeln!(out, "{note}\n");
            }
            let _ = writeln!(out, "*({} · {})*", h.color, h.created_at.format("%Y-%m-%d %H:%M UTC"));
        }
    }
    out
}

fn map_epub_err(e: EpubError) -> AppError {
    match e {
        EpubError::MissingEntry(m) => AppError::NotFound(m),
        EpubError::ForbiddenAsset(m) => AppError::Forbidden(format!("禁止访问的资源: {m}")),
        EpubError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => AppError::NotFound("电子书文件缺失".into()),
        other => AppError::internal(format!("解析电子书失败: {other}")),
    }
}

async fn with_archive<T, F>(state: &AppState, book_id: &str, op: F) -> AppResult<(BookRow, T)>
where
    T: Send + 'static,
    F: FnOnce(&mut EpubArchive<File>) -> Result<T, EpubError> + Send + 'static,
{
    let book = load_book(&state.db, book_id).await?;
    let path = state.storage.path(BlobKind::Book, &epub_blob_key(&book.sha256));
    let out = tokio::task::spawn_blocking(move || {
        let mut ar = EpubArchive::open_file(&path)?;
        op(&mut ar)
    })
    .await
    .map_err(|e| AppError::internal(format!("读取电子书失败: {e}")))?
    .map_err(map_epub_err)?;
    Ok((book, out))
}

pub async fn get_book_manifest(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<BookManifest>> {
    let (_, manifest) = with_archive(&state, &book_id, |ar| ar.read_manifest()).await?;
    Ok(Json(manifest))
}

pub async fn get_chapter_content(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterContentQuery>,
) -> AppResult<Json<ChapterContent>> {
    let href = require_non_empty(&query.href, "href 不能为空")?.to_string();
    let bid = book_id.clone();
    let (_, content) = with_archive(&state, &book_id, move |ar| ar.read_chapter_content(&bid, &href)).await?;
    Ok(Json(content))
}

pub async fn get_book_asset(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path((book_id, asset_path)): Path<(String, String)>,
) -> AppResult<Response> {
    let req_path = asset_path.clone();
    let (book, (bytes, mime)) = with_archive(&state, &book_id, move |ar| ar.read_asset(&req_path)).await?;

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime.as_str())
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(ETAG, format!("\"{}:{}\"", &book.sha256[..book.sha256.len().min(16)], asset_path))
        .header("X-Content-Type-Options", "nosniff");

    if mime.eq_ignore_ascii_case("image/svg+xml") {
        builder = builder.header(CONTENT_SECURITY_POLICY, "sandbox");
    }

    builder.body(Body::from(bytes)).map_err(|e| AppError::internal(e.to_string()))
}

pub async fn list_highlights(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<Vec<HighlightDto>>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let rows: Vec<HighlightDto> = sqlx::query_as(concat!(
        "SELECT ",
        highlight_cols!(),
        " FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC"
    ))
    .bind(&user.id)
    .bind(&book_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let spine_href = require_non_empty(&req.spine_href, "spine_href 不能为空")?;
    let anchor = require_non_empty(&req.anchor, "anchor 不能为空")?;
    let quoted_text = require_non_empty(&req.quoted_text, "高亮原文不能为空")?;
    let color = match req.color.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_color(c)?,
        None => "yellow",
    };

    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    let chapter_title = req.chapter_title.unwrap_or_default().trim().to_string();
    let prefix_context = req.prefix_context.unwrap_or_default();
    let suffix_context = req.suffix_context.unwrap_or_default();
    let note = req.note.unwrap_or_default().trim().to_string();

    sqlx::query(
        "INSERT INTO highlights (id, user_id, book_id, spine_href, chapter_title, anchor, block_index, quoted_text, prefix_context, suffix_context, color, note, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&book_id)
    .bind(spine_href)
    .bind(&chapter_title)
    .bind(anchor)
    .bind(req.block_index)
    .bind(quoted_text)
    .bind(&prefix_context)
    .bind(&suffix_context)
    .bind(color)
    .bind(&note)
    .bind(now)
    .execute(&state.db)
    .await?;

    Ok(Json(HighlightDto {
        id,
        book_id,
        spine_href: spine_href.into(),
        chapter_title,
        anchor: anchor.into(),
        block_index: req.block_index,
        quoted_text: quoted_text.into(),
        prefix_context,
        suffix_context,
        color: color.into(),
        note,
        created_at: now,
    }))
}

pub async fn update_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    let mut item: HighlightDto = sqlx::query_as(concat!(
        "SELECT ",
        highlight_cols!(),
        " FROM highlights WHERE id = ? AND user_id = ?"
    ))
    .bind(&id)
    .bind(&user.id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("划线记录不存在".into()))?;

    if let Some(color) = req.color { item.color = validate_color(&color)?.to_string(); }
    if let Some(note) = req.note { item.note = note.trim().to_string(); }

    sqlx::query("UPDATE highlights SET color = ?, note = ? WHERE id = ?")
        .bind(&item.color)
        .bind(&item.note)
        .bind(&item.id)
        .execute(&state.db)
        .await?;

    Ok(Json(item))
}

pub async fn delete_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let res = sqlx::query("DELETE FROM highlights WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(&user.id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("划线记录不存在".into()));
    }
    Ok(Json(OkResponse { ok: true }))
}

pub async fn export_highlights_md(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Response> {
    let book = load_book(&state.db, &book_id).await?;
    let dtos: Vec<HighlightDto> = sqlx::query_as(concat!(
        "SELECT ",
        highlight_cols!(),
        " FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC"
    ))
    .bind(&user.id)
    .bind(&book_id)
    .fetch_all(&state.db)
    .await?;

    let toc: Vec<TocItem> = serde_json::from_str(&book.toc_json).unwrap_or_default();
    let markdown = export_highlights_markdown(&book, &toc, &dtos, Utc::now());

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/markdown; charset=utf-8")
        .body(Body::from(markdown))
        .map_err(|e| AppError::internal(e.to_string()))
}
