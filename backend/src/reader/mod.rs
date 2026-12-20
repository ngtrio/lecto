//! Reader domain: streaming sanitized EPUB manifest/chapters/assets,
//! contextual AI word/sentence lookup SSE, per-user Highlights & Notes CRUD,
//! and Obsidian-friendly Markdown export.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write as _;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AuthUser, OkResponse};
use crate::db::ensure_book_exists;
use crate::epub::{flatten_toc, BookManifest, ChapterContent, TocItem};
use crate::error::{AppError, AppResult};
use crate::library::{load_book, BookRow};
use crate::llm::{require_global_ai_config, LlmError, LookupLlmRequest};
use crate::state::AppState;

const VALID_HIGHLIGHT_COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];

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

#[derive(Debug, Deserialize)]
pub struct LookupRequest {
    pub selected_text: String,
    pub sentence_context: String,
    pub chapter_title: Option<String>,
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
    let _ = writeln!(
        out,
        "> 作者：{} · 导出于 {} · 共 {} 条划线\n",
        author_display,
        exported_at.format("%Y-%m-%d"),
        items.len()
    );

    if items.is_empty() {
        out.push_str("*暂无划线或笔记。*\n");
        return out;
    }

    let mut toc_flat = Vec::new();
    flatten_toc(toc, &mut toc_flat);
    let toc_map: HashMap<String, (usize, String)> =
        toc_flat.into_iter().enumerate().map(|(i, (h, t))| (h, (i, t))).collect();

    let mut idx_by_href: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<(String, (usize, usize), Vec<&HighlightDto>)> = Vec::new();
    for (pos, h) in items.iter().enumerate() {
        let href = h.spine_href.split('#').next().unwrap_or(&h.spine_href).trim().to_string();
        if let Some(&idx) = idx_by_href.get(&href) {
            groups[idx].2.push(h);
        } else {
            let toc_entry = toc_map.get(&href);
            let title = if !h.chapter_title.trim().is_empty() {
                h.chapter_title.trim().to_string()
            } else if let Some((_, t)) = toc_entry {
                t.clone()
            } else if !href.is_empty() {
                href.clone()
            } else {
                "未分章节".into()
            };
            let toc_pos = toc_entry.map_or(usize::MAX, |(i, _)| *i);
            idx_by_href.insert(href, groups.len());
            groups.push((title, (toc_pos, pos), vec![h]));
        }
    }
    groups.sort_by_key(|g| g.1);

    for (g_idx, (title, _, entries)) in groups.into_iter().enumerate() {
        if g_idx > 0 {
            out.push_str("\n---\n\n");
        }
        let _ = writeln!(out, "## {title}\n");
        for (e_idx, h) in entries.into_iter().enumerate() {
            if e_idx > 0 {
                out.push('\n');
            }
            for line in h.quoted_text.trim().lines() {
                let l = line.trim();
                if l.is_empty() {
                    out.push_str(">\n");
                } else {
                    let _ = writeln!(out, "> {l}");
                }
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

pub async fn get_book_manifest(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<BookManifest>> {
    let book = load_book(&state.db, &book_id).await?;
    Ok(Json((*state.storage.get_manifest(book.as_ref()).await?).clone()))
}

pub async fn get_chapter_content(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ChapterContentQuery>,
) -> AppResult<Json<ChapterContent>> {
    let href = require_non_empty(&query.href, "href 不能为空")?;
    let book = load_book(&state.db, &book_id).await?;
    Ok(Json(state.storage.read_chapter_content(book.as_ref(), href).await?))
}

pub async fn get_book_asset(
    State(state): State<AppState>,
    AuthUser(_): AuthUser,
    Path((book_id, asset_path)): Path<(String, String)>,
) -> AppResult<Response> {
    let book = load_book(&state.db, &book_id).await?;
    let (bytes, mime) = state.storage.read_book_asset(book.as_ref(), &asset_path).await?;

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime.as_str())
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(ETAG, format!("\"{}:{asset_path}\"", book.id))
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
    let rows: Vec<HighlightDto> = sqlx::query_as(
        "SELECT * FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC",
    )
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
    let mut item: HighlightDto = sqlx::query_as("SELECT * FROM highlights WHERE id = ? AND user_id = ?")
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
    let dtos: Vec<HighlightDto> = sqlx::query_as(
        "SELECT * FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC",
    )
    .bind(&user.id)
    .bind(&book_id)
    .fetch_all(&state.db)
    .await?;

    let manifest = state.storage.get_manifest(book.as_ref()).await.ok();
    let toc = manifest.as_deref().map_or(&[][..], |m| m.toc.as_slice());
    let markdown = export_highlights_markdown(&book, toc, &dtos, Utc::now());

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/markdown; charset=utf-8")
        .body(Body::from(markdown))
        .map_err(|e| AppError::internal(e.to_string()))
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
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;

    let is_sentence = selected.split_whitespace().count() > 4 || selected.chars().count() > 60;
    let llm_req = LookupLlmRequest {
        selected_text: selected.into(),
        sentence_context: req.sentence_context.trim().into(),
        book_title: book.title,
        chapter_title: req.chapter_title.unwrap_or_default(),
        target_lang: cfg.target_lang.clone(),
        is_sentence,
    };

    let llm = state.llm;
    let stream = async_stream::stream! {
        match llm.stream_lookup(&cfg, llm_req).await {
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
