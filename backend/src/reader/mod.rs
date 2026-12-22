//! Reader domain: streaming sanitized bilingual EPUB manifest/chapters/assets,
//! contextual AI word/sentence lookup SSE, per-user Highlights & Notes CRUD,
//! and Obsidian-friendly Markdown export.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::sync::Arc;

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
use serde_json::json;
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::db::{load_book, BookRow};
use crate::epub::{flatten_toc, BookManifest, ChapterContent, TocItem};
use crate::error::{bytes_response, require_non_empty, AppError, AppResult, ChapterHrefQuery, OkResponse};
use crate::llm::{require_global_ai_config, resolve_target_lang, LlmError};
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
    VALID_HIGHLIGHT_COLORS.into_iter().find(|&c| c == lower)
        .ok_or_else(|| AppError::BadRequest("无效的高亮颜色，仅支持 yellow / green / blue / pink / purple".into()))
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ").replace('\r', "")
}

fn export_highlights_markdown(book: &BookRow, toc: &[TocItem], items: &[HighlightDto], exported_at: DateTime<Utc>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "---\ntitle: \"{}\"\nauthor: \"{}\"", yaml_escape(&book.title), yaml_escape(&book.authors));
    if !book.language.trim().is_empty() { let _ = writeln!(out, "language: \"{}\"", yaml_escape(&book.language)); }
    let _ = writeln!(
        out,
        "exported_at: \"{}\"\nhighlights_count: {}\ntags:\n  - lecto\n  - reading-notes\n---\n",
        exported_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true), items.len()
    );
    let author = if book.authors.trim().is_empty() { "未知作者" } else { book.authors.trim() };
    let _ = writeln!(out, "# {}\n\n> 作者：{} · 导出于 {} · 共 {} 条划线\n", book.title.trim(), author, exported_at.format("%Y-%m-%d"), items.len());
    if items.is_empty() { out.push_str("*暂无划线或笔记。*\n"); return out; }

    let mut toc_flat = Vec::new();
    flatten_toc(toc, &mut toc_flat);
    let toc_map: HashMap<String, (usize, String)> = toc_flat.into_iter().enumerate().map(|(i, (h, t))| (h, (i, t))).collect();

    let mut idx_by_href: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<(String, (usize, usize), Vec<&HighlightDto>)> = Vec::new();
    for (pos, h) in items.iter().enumerate() {
        let href = h.spine_href.split('#').next().unwrap_or(&h.spine_href).trim().to_string();
        if let Some(&idx) = idx_by_href.get(&href) {
            groups[idx].2.push(h);
        } else {
            let te = toc_map.get(&href);
            let title = if !h.chapter_title.trim().is_empty() { h.chapter_title.trim().into() }
                else if let Some((_, t)) = te { t.clone() }
                else if !href.is_empty() { href.clone() }
                else { "未分章节".into() };
            idx_by_href.insert(href, groups.len());
            groups.push((title, (te.map_or(usize::MAX, |(i, _)| *i), pos), vec![h]));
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
            if !h.note.trim().is_empty() { let _ = writeln!(out, "{}\n", h.note.trim()); }
            let _ = writeln!(out, "*({} · {})*", h.color, h.created_at.format("%Y-%m-%d %H:%M UTC"));
        }
    }
    out
}

pub async fn get_book_manifest(State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>) -> AppResult<Json<Arc<BookManifest>>> {
    Ok(Json(state.storage.get_manifest(&load_book(&state.db, &book_id).await?).await?))
}

pub async fn get_chapter_content(
    State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>, Query(query): Query<ChapterHrefQuery>,
) -> AppResult<Json<ChapterContent>> {
    let href = require_non_empty(&query.href, "href 不能为空")?;
    let book = load_book(&state.db, &book_id).await?;
    let tr_doc = state.storage.load_translation_doc(&book, &resolve_target_lang(&state.db).await?).await?;
    Ok(Json(state.storage.read_chapter_content(&book, href, Some(tr_doc)).await?))
}

pub async fn get_book_asset(
    State(state): State<AppState>, AuthUser(_): AuthUser, Path((book_id, asset_path)): Path<(String, String)>,
) -> AppResult<Response> {
    let book = load_book(&state.db, &book_id).await?;
    let (bytes, mime) = state.storage.read_book_asset(&book, &asset_path).await?;
    let mut b = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime.as_str())
        .header(CACHE_CONTROL, "private, max-age=31536000, immutable")
        .header(ETAG, format!("\"{}:{asset_path}\"", book.id))
        .header("X-Content-Type-Options", "nosniff");
    if mime.eq_ignore_ascii_case("image/svg+xml") { b = b.header(CONTENT_SECURITY_POLICY, "sandbox"); }
    b.body(Body::from(bytes)).map_err(|e| AppError::internal(e.to_string()))
}

pub async fn list_highlights(State(state): State<AppState>, AuthUser(user): AuthUser, Path(book_id): Path<String>) -> AppResult<Json<Vec<HighlightDto>>> {
    load_book(&state.db, &book_id).await?;
    Ok(Json(sqlx::query_as("SELECT * FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC")
        .bind(&user.id).bind(&book_id).fetch_all(&state.db).await?))
}

pub async fn create_highlight(
    State(state): State<AppState>, AuthUser(user): AuthUser, Path(book_id): Path<String>, Json(req): Json<CreateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    load_book(&state.db, &book_id).await?;
    let color = match req.color.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_color(c)?, None => "yellow",
    };
    let dto = HighlightDto {
        id: Uuid::now_v7().to_string(), book_id,
        spine_href: require_non_empty(&req.spine_href, "spine_href 不能为空")?.into(),
        chapter_title: req.chapter_title.unwrap_or_default().trim().into(),
        anchor: require_non_empty(&req.anchor, "anchor 不能为空")?.into(),
        block_index: req.block_index,
        quoted_text: require_non_empty(&req.quoted_text, "高亮原文不能为空")?.into(),
        prefix_context: req.prefix_context.unwrap_or_default(),
        suffix_context: req.suffix_context.unwrap_or_default(),
        color: color.into(), note: req.note.unwrap_or_default().trim().into(), created_at: Utc::now(),
    };
    sqlx::query(
        "INSERT INTO highlights (id, user_id, book_id, spine_href, chapter_title, anchor, block_index, quoted_text, prefix_context, suffix_context, color, note, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&dto.id).bind(&user.id).bind(&dto.book_id).bind(&dto.spine_href).bind(&dto.chapter_title)
    .bind(&dto.anchor).bind(dto.block_index).bind(&dto.quoted_text).bind(&dto.prefix_context)
    .bind(&dto.suffix_context).bind(&dto.color).bind(&dto.note).bind(dto.created_at)
    .execute(&state.db).await?;
    Ok(Json(dto))
}

pub async fn update_highlight(
    State(state): State<AppState>, AuthUser(user): AuthUser, Path(id): Path<String>, Json(req): Json<UpdateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    let mut item: HighlightDto = sqlx::query_as("SELECT * FROM highlights WHERE id = ? AND user_id = ?")
        .bind(&id).bind(&user.id).fetch_optional(&state.db).await?.ok_or_else(|| AppError::NotFound("划线记录不存在".into()))?;
    if let Some(color) = req.color { item.color = validate_color(&color)?.into(); }
    if let Some(note) = req.note { item.note = note.trim().into(); }
    sqlx::query("UPDATE highlights SET color = ?, note = ? WHERE id = ?").bind(&item.color).bind(&item.note).bind(&item.id).execute(&state.db).await?;
    Ok(Json(item))
}

pub async fn delete_highlight(State(state): State<AppState>, AuthUser(user): AuthUser, Path(id): Path<String>) -> AppResult<Json<OkResponse>> {
    let res = sqlx::query("DELETE FROM highlights WHERE id = ? AND user_id = ?").bind(&id).bind(&user.id).execute(&state.db).await?;
    if res.rows_affected() == 0 { return Err(AppError::NotFound("划线记录不存在".into())); }
    Ok(Json(OkResponse { ok: true }))
}

pub async fn export_highlights_md(State(state): State<AppState>, AuthUser(user): AuthUser, Path(book_id): Path<String>) -> AppResult<Response> {
    let book = load_book(&state.db, &book_id).await?;
    let dtos: Vec<HighlightDto> = sqlx::query_as("SELECT * FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC")
        .bind(&user.id).bind(&book_id).fetch_all(&state.db).await?;
    let manifest = state.storage.get_manifest(&book).await.ok();
    let toc = manifest.as_deref().map_or(&[][..], |m| m.toc.as_slice());
    bytes_response(export_highlights_markdown(&book, toc, &dtos, Utc::now()), "text/markdown; charset=utf-8", None)
}

fn sse_error_event(e: &LlmError) -> Option<Event> {
    Event::default().event("error").json_data(json!({ "code": "LLM_ERROR", "message": e.to_string() })).ok()
}

pub async fn lookup_selection_sse(
    State(state): State<AppState>, AuthUser(_): AuthUser, Path(book_id): Path<String>, Json(req): Json<LookupRequest>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let book = load_book(&state.db, &book_id).await?;
    let selected = require_non_empty(&req.selected_text, "选中文本不能为空")?.to_string();
    let cfg = require_global_ai_config(&state.db, &state.config.secret_key).await?;
    let (sentence_context, chapter_title, llm) = (req.sentence_context.trim().to_string(), req.chapter_title.unwrap_or_default(), state.llm);

    let stream = async_stream::stream! {
        match llm.stream_lookup(&cfg, &selected, &sentence_context, &book.title, &chapter_title).await {
            Ok(deltas) => {
                tokio::pin!(deltas);
                let mut full_text = String::new();
                while let Some(item) = deltas.next().await {
                    match item {
                        Ok(chunk) if !chunk.is_empty() => {
                            full_text.push_str(&chunk);
                            if let Ok(ev) = Event::default().event("delta").json_data(json!({ "text": chunk })) { yield Ok(ev); }
                        }
                        Ok(_) => {}
                        Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } return; }
                    }
                }
                if let Ok(ev) = Event::default().event("done").json_data(json!({ "full_text": full_text })) { yield Ok(ev); }
            }
            Err(e) => { if let Some(ev) = sse_error_event(&e) { yield Ok(ev); } }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}
