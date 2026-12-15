//! Reader domain: reading state lookup, per-user Highlights & Notes CRUD,
//! and pure-function Obsidian-friendly Markdown export.

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

use crate::auth::{AuthUser, OkResponse};
use crate::db::ensure_book_exists;
use crate::epub::TocItem;
use crate::error::{AppError, AppResult};
use crate::library::{load_book, ReadingStateDto};
use crate::state::AppState;

pub const VALID_HIGHLIGHT_COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct HighlightDto {
    pub id: String,
    pub book_id: String,
    pub spine_href: String,
    pub chapter_title: String,
    pub cfi: String,
    pub block_index: Option<i32>,
    pub quoted_text: String,
    pub prefix_context: String,
    pub suffix_context: String,
    pub color: String,
    pub note: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const HIGHLIGHT_COLS: &str = "id, book_id, spine_href, chapter_title, cfi, block_index, quoted_text, prefix_context, suffix_context, color, note, created_at, updated_at";

#[derive(Debug, Deserialize)]
pub struct ListHighlightsQuery {
    pub color: Option<String>,
    pub spine_href: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateHighlightRequest {
    pub spine_href: String,
    pub chapter_title: Option<String>,
    pub cfi: String,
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
    pub chapter_title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BookExportMeta {
    pub title: String,
    pub authors: String,
    pub language: String,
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

pub fn export_highlights_markdown(
    book: &BookExportMeta,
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

fn sanitize_ascii_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else if c.is_whitespace() { '-' } else { '_' })
        .collect();
    let trimmed = cleaned.trim_matches(|c| matches!(c, '-' | '_'));
    if trimmed.is_empty() { "lecto-highlights".into() } else { trimmed.chars().take(64).collect() }
}

pub async fn get_reading_state(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<ReadingStateDto>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let found: Option<ReadingStateDto> = sqlx::query_as(
        "SELECT status, locator_cfi, spine_href, progression, total_progression, bilingual_mode, last_read_at
         FROM user_book_states WHERE user_id = ? AND book_id = ?",
    )
    .bind(&user.id)
    .bind(&book_id)
    .fetch_optional(&state.db)
    .await?;
    Ok(Json(found.map(ReadingStateDto::normalized).unwrap_or_default()))
}

pub async fn list_highlights(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ListHighlightsQuery>,
) -> AppResult<Json<Vec<HighlightDto>>> {
    ensure_book_exists(&state.db, &book_id).await?;
    let color = query.color.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(validate_color).transpose()?;
    let href = query.spine_href.as_deref().map(str::trim).filter(|s| !s.is_empty());

    let rows: Vec<HighlightDto> = sqlx::query_as(&format!(
        "SELECT {HIGHLIGHT_COLS} FROM highlights
         WHERE user_id = ? AND book_id = ?
           AND (? IS NULL OR color = ?)
           AND (? IS NULL OR spine_href = ?)
         ORDER BY created_at ASC"
    ))
    .bind(&user.id)
    .bind(&book_id)
    .bind(color)
    .bind(color)
    .bind(href)
    .bind(href)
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
    let book = load_book(&state.db, &book_id).await?;
    let spine_href = require_non_empty(&req.spine_href, "spine_href 不能为空")?;
    let cfi = require_non_empty(&req.cfi, "cfi 不能为空")?;
    let quoted_text = require_non_empty(&req.quoted_text, "高亮原文不能为空")?;
    let color = match req.color.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => validate_color(c)?,
        None => "yellow",
    };

    let chapter_title = match req.chapter_title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => t.to_string(),
        None => {
            let toc: Vec<TocItem> = serde_json::from_str(&book.toc_json).unwrap_or_default();
            let target = spine_href.split('#').next().unwrap_or(spine_href).trim();
            let mut flat = Vec::new();
            flatten_toc_order(&toc, &mut flat);
            flat.into_iter().find(|(h, _)| h == target).map(|(_, t)| t).unwrap_or_default()
        }
    };

    let id = Uuid::now_v7().to_string();
    let now = Utc::now();
    let prefix = req.prefix_context.unwrap_or_default();
    let suffix = req.suffix_context.unwrap_or_default();
    let note = req.note.unwrap_or_default().trim().to_string();

    sqlx::query(
        "INSERT INTO highlights (id, user_id, book_id, spine_href, chapter_title, cfi, block_index, quoted_text, prefix_context, suffix_context, color, note, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(&book_id)
    .bind(spine_href)
    .bind(&chapter_title)
    .bind(cfi)
    .bind(req.block_index)
    .bind(quoted_text)
    .bind(&prefix)
    .bind(&suffix)
    .bind(color)
    .bind(&note)
    .bind(now)
    .bind(now)
    .execute(&state.db)
    .await?;

    Ok(Json(HighlightDto {
        id,
        book_id,
        spine_href: spine_href.into(),
        chapter_title,
        cfi: cfi.into(),
        block_index: req.block_index,
        quoted_text: quoted_text.into(),
        prefix_context: prefix,
        suffix_context: suffix,
        color: color.into(),
        note,
        created_at: now,
        updated_at: now,
    }))
}

pub async fn update_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    let mut item: HighlightDto = sqlx::query_as(&format!(
        "SELECT {HIGHLIGHT_COLS} FROM highlights WHERE id = ? AND user_id = ?"
    ))
    .bind(&id)
    .bind(&user.id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("划线记录不存在".into()))?;

    if let Some(color) = req.color { item.color = validate_color(&color)?.to_string(); }
    if let Some(note) = req.note { item.note = note.trim().to_string(); }
    if let Some(title) = req.chapter_title { item.chapter_title = title.trim().to_string(); }
    item.updated_at = Utc::now();

    sqlx::query("UPDATE highlights SET color = ?, note = ?, chapter_title = ?, updated_at = ? WHERE id = ?")
        .bind(&item.color)
        .bind(&item.note)
        .bind(&item.chapter_title)
        .bind(item.updated_at)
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
    let dtos: Vec<HighlightDto> = sqlx::query_as(&format!(
        "SELECT {HIGHLIGHT_COLS} FROM highlights WHERE user_id = ? AND book_id = ? ORDER BY created_at ASC"
    ))
    .bind(&user.id)
    .bind(&book_id)
    .fetch_all(&state.db)
    .await?;

    let toc: Vec<TocItem> = serde_json::from_str(&book.toc_json).unwrap_or_default();
    let meta = BookExportMeta { title: book.title.clone(), authors: book.authors, language: book.language };
    let markdown = export_highlights_markdown(&meta, &toc, &dtos, Utc::now());

    let ascii_name = format!("{}-highlights.md", sanitize_ascii_filename(&book.title));
    let utf8_name = utf8_percent_encode(&format!("{}-highlights.md", book.title.trim().replace('/', "_")), NON_ALPHANUMERIC).to_string();

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(CONTENT_DISPOSITION, format!("attachment; filename=\"{ascii_name}\"; filename*=UTF-8''{utf8_name}"))
        .body(Body::from(markdown))
        .map_err(|e| AppError::internal(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn obsidian_markdown_export_groups_by_toc_order_and_formats_frontmatter() {
        let meta = BookExportMeta {
            title: "The \"Glass\" Meridian".into(),
            authors: "Clara Vance".into(),
            language: "en".into(),
        };
        let toc = vec![
            TocItem { title: "Chapter 1: Opening".into(), href: "text/ch01.xhtml".into(), children: vec![] },
            TocItem { title: "Chapter 2: The Ridge".into(), href: "text/ch02.xhtml".into(), children: vec![] },
        ];
        let ts = Utc.with_ymd_and_hms(2026, 12, 14, 2, 30, 0).unwrap();
        let items = vec![
            HighlightDto {
                id: "h2".into(), book_id: "b1".into(), spine_href: "text/ch02.xhtml".into(),
                chapter_title: String::new(), cfi: "epubcfi(/6/6!/4/2)".into(), block_index: Some(0),
                quoted_text: "The ridge stood silent under pale stars.".into(),
                prefix_context: String::new(), suffix_context: String::new(), color: "blue".into(),
                note: String::new(), created_at: ts, updated_at: ts,
            },
            HighlightDto {
                id: "h1".into(), book_id: "b1".into(), spine_href: "text/ch01.xhtml".into(),
                chapter_title: "Chapter 1: Opening".into(), cfi: "epubcfi(/6/4!/4/2)".into(), block_index: Some(1),
                quoted_text: "Before dawn broke over Solis Basin,\nthe wind carried salt.".into(),
                prefix_context: String::new(), suffix_context: String::new(), color: "yellow".into(),
                note: "开篇意象极佳".into(), created_at: ts, updated_at: ts,
            },
        ];

        let md = export_highlights_markdown(&meta, &toc, &items, ts);
        assert!(md.starts_with("---\ntitle: \"The \\\"Glass\\\" Meridian\"\nauthor: \"Clara Vance\"\nlanguage: \"en\"\nexported_at: \"2026-12-14T02:30:00Z\"\nhighlights_count: 2\ntags:\n  - lecto\n  - reading-notes\n---\n"));
        assert!(md.find("## Chapter 1: Opening").unwrap() < md.find("## Chapter 2: The Ridge").unwrap());
        assert!(md.contains("> Before dawn broke over Solis Basin,\n> the wind carried salt."));
        assert!(md.contains("开篇意象极佳"));
        assert!(md.contains("*(yellow · 2026-12-14 02:30 UTC)*"));
        assert!(md.contains("*(blue · 2026-12-14 02:30 UTC)*"));
    }
}
