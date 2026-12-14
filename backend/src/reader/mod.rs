//! Reader domain: reading state lookup, per-user Highlights & Notes CRUD,
//! and pure-function Obsidian-friendly Markdown export.

use std::collections::HashMap;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use chrono::{DateTime, Utc};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, Set};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{AuthUser, OkResponse};
use crate::entities::{books, highlights, user_book_states};
use crate::epub::TocItem;
use crate::error::{AppError, AppResult};
use crate::library::ReadingStateDto;
use crate::state::AppState;

pub const VALID_HIGHLIGHT_COLORS: [&str; 5] = ["yellow", "green", "blue", "pink", "purple"];

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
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

impl From<highlights::Model> for HighlightDto {
    fn from(m: highlights::Model) -> Self {
        Self {
            id: m.id,
            book_id: m.book_id,
            spine_href: m.spine_href,
            chapter_title: m.chapter_title,
            cfi: m.cfi,
            block_index: m.block_index,
            quoted_text: m.quoted_text,
            prefix_context: m.prefix_context,
            suffix_context: m.suffix_context,
            color: m.color,
            note: m.note,
            created_at: m.created_at,
            updated_at: m.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ListHighlightsQuery {
    pub color: Option<String>,
    pub spine_href: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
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

#[derive(Debug, Deserialize, ToSchema)]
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
    match color.trim().to_ascii_lowercase().as_str() {
        "yellow" => Ok("yellow"),
        "green" => Ok("green"),
        "blue" => Ok("blue"),
        "pink" => Ok("pink"),
        "purple" => Ok("purple"),
        _ => Err(AppError::BadRequest(
            "无效的高亮颜色，仅支持 yellow / green / blue / pink / purple".to_string(),
        )),
    }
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

fn resolve_chapter_title_from_toc(toc: &[TocItem], spine_href: &str) -> Option<String> {
    let target = spine_href.split('#').next().unwrap_or(spine_href).trim();
    let mut flat = Vec::new();
    flatten_toc_order(toc, &mut flat);
    flat.into_iter()
        .find(|(h, _)| h == target)
        .map(|(_, title)| title)
}

fn yaml_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', " ")
        .replace('\r', "")
}

/// Pure function that formats a book's highlights & notes into Obsidian-friendly Markdown
/// with YAML Frontmatter, chapter grouping, blockquotes, and note paragraphs.
pub fn export_highlights_markdown(
    book: &BookExportMeta,
    toc: &[TocItem],
    items: &[HighlightDto],
    exported_at: DateTime<Utc>,
) -> String {
    let mut out = String::new();

    // YAML Frontmatter
    out.push_str("---\n");
    out.push_str(&format!("title: \"{}\"\n", yaml_escape(&book.title)));
    out.push_str(&format!("author: \"{}\"\n", yaml_escape(&book.authors)));
    if !book.language.trim().is_empty() {
        out.push_str(&format!("language: \"{}\"\n", yaml_escape(&book.language)));
    }
    out.push_str(&format!(
        "exported_at: \"{}\"\n",
        exported_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    ));
    out.push_str(&format!("highlights_count: {}\n", items.len()));
    out.push_str("tags:\n  - lecto\n  - reading-notes\n");
    out.push_str("---\n\n");

    // Title & summary
    out.push_str(&format!("# {}\n\n", book.title.trim()));
    let author_display = if book.authors.trim().is_empty() {
        "未知作者"
    } else {
        book.authors.trim()
    };
    out.push_str(&format!(
        "> 作者：{} · 导出于 {} · 共 {} 条划线\n\n",
        author_display,
        exported_at.format("%Y-%m-%d"),
        items.len()
    ));

    if items.is_empty() {
        out.push_str("*暂无划线或笔记。*\n");
        return out;
    }

    // Build chapter ordering map from TOC
    let mut toc_flat = Vec::new();
    flatten_toc_order(toc, &mut toc_flat);
    let toc_order: HashMap<String, usize> = toc_flat
        .iter()
        .enumerate()
        .map(|(i, (h, _))| (h.clone(), i))
        .collect();
    let toc_title: HashMap<String, String> = toc_flat.into_iter().collect();

    // Group highlights by normalized spine_href
    struct ChapterGroup<'a> {
        title: String,
        sort_key: (usize, usize),
        entries: Vec<&'a HighlightDto>,
    }

    let mut group_idx_by_href: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<ChapterGroup<'_>> = Vec::new();

    for (first_seen, h) in items.iter().enumerate() {
        let norm_href = h.spine_href.split('#').next().unwrap_or(&h.spine_href).trim().to_string();
        if let Some(&idx) = group_idx_by_href.get(&norm_href) {
            groups[idx].entries.push(h);
        } else {
            let title = if !h.chapter_title.trim().is_empty() {
                h.chapter_title.trim().to_string()
            } else if let Some(t) = toc_title.get(&norm_href) {
                t.clone()
            } else if !norm_href.is_empty() {
                norm_href.clone()
            } else {
                "未分章节".to_string()
            };
            let toc_pos = toc_order.get(&norm_href).copied().unwrap_or(usize::MAX);
            let idx = groups.len();
            group_idx_by_href.insert(norm_href, idx);
            groups.push(ChapterGroup {
                title,
                sort_key: (toc_pos, first_seen),
                entries: vec![h],
            });
        }
    }

    groups.sort_by_key(|g| g.sort_key);

    for (g_idx, group) in groups.into_iter().enumerate() {
        if g_idx > 0 {
            out.push_str("\n---\n\n");
        }
        out.push_str(&format!("## {}\n\n", group.title));

        for (e_idx, h) in group.entries.into_iter().enumerate() {
            if e_idx > 0 {
                out.push('\n');
            }
            for line in h.quoted_text.trim().lines() {
                let l = line.trim();
                if l.is_empty() {
                    out.push_str(">\n");
                } else {
                    out.push_str(&format!("> {l}\n"));
                }
            }
            out.push('\n');

            let note = h.note.trim();
            if !note.is_empty() {
                out.push_str(note);
                out.push_str("\n\n");
            }

            out.push_str(&format!(
                "*({} · {})*\n",
                h.color,
                h.created_at.format("%Y-%m-%d %H:%M UTC")
            ));
        }
    }

    out
}

fn sanitize_ascii_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else if c.is_whitespace() {
                '-'
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c| c == '-' || c == '_');
    if trimmed.is_empty() {
        "lecto-highlights".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

// ============================================================================
// Handlers
// ============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/state",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, body = ReadingStateDto)),
    tag = "reader"
)]
pub async fn get_reading_state(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Json<ReadingStateDto>> {
    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let found = user_book_states::Entity::find()
        .filter(user_book_states::Column::UserId.eq(&user.id))
        .filter(user_book_states::Column::BookId.eq(&book_id))
        .one(&state.db)
        .await?;

    Ok(Json(found.map(ReadingStateDto::from).unwrap_or_default()))
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/highlights",
    params(
        ("id" = String, Path, description = "Book ID"),
        ListHighlightsQuery
    ),
    responses((status = 200, body = Vec<HighlightDto>)),
    tag = "reader"
)]
pub async fn list_highlights(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Query(query): Query<ListHighlightsQuery>,
) -> AppResult<Json<Vec<HighlightDto>>> {
    let _ = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let mut q = highlights::Entity::find()
        .filter(highlights::Column::UserId.eq(&user.id))
        .filter(highlights::Column::BookId.eq(&book_id));

    if let Some(color) = query.color.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let valid = validate_color(color)?;
        q = q.filter(highlights::Column::Color.eq(valid));
    }
    if let Some(href) = query.spine_href.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        q = q.filter(highlights::Column::SpineHref.eq(href));
    }

    let rows = q
        .order_by_asc(highlights::Column::CreatedAt)
        .all(&state.db)
        .await?;

    Ok(Json(rows.into_iter().map(HighlightDto::from).collect()))
}

#[utoipa::path(
    post,
    path = "/api/v1/books/{id}/highlights",
    params(("id" = String, Path, description = "Book ID")),
    request_body = CreateHighlightRequest,
    responses((status = 200, body = HighlightDto)),
    tag = "reader"
)]
pub async fn create_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
    Json(req): Json<CreateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let spine_href = req.spine_href.trim();
    if spine_href.is_empty() {
        return Err(AppError::BadRequest("spine_href 不能为空".to_string()));
    }
    let cfi = req.cfi.trim();
    if cfi.is_empty() {
        return Err(AppError::BadRequest("cfi 不能为空".to_string()));
    }
    let quoted_text = req.quoted_text.trim();
    if quoted_text.is_empty() {
        return Err(AppError::BadRequest("高亮原文不能为空".to_string()));
    }

    let color = match req.color.as_deref() {
        Some(c) if !c.trim().is_empty() => validate_color(c)?,
        _ => "yellow",
    };

    let chapter_title = match req.chapter_title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => t.to_string(),
        None => {
            let toc: Vec<TocItem> = serde_json::from_value(book.toc_json).unwrap_or_default();
            resolve_chapter_title_from_toc(&toc, spine_href).unwrap_or_default()
        }
    };

    let now = Utc::now();
    let created = highlights::ActiveModel {
        id: Set(Uuid::now_v7().to_string()),
        user_id: Set(user.id),
        book_id: Set(book_id),
        spine_href: Set(spine_href.to_string()),
        chapter_title: Set(chapter_title),
        cfi: Set(cfi.to_string()),
        block_index: Set(req.block_index),
        quoted_text: Set(quoted_text.to_string()),
        prefix_context: Set(req.prefix_context.unwrap_or_default()),
        suffix_context: Set(req.suffix_context.unwrap_or_default()),
        color: Set(color.to_string()),
        note: Set(req.note.unwrap_or_default().trim().to_string()),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(&state.db)
    .await?;

    Ok(Json(HighlightDto::from(created)))
}

#[utoipa::path(
    patch,
    path = "/api/v1/highlights/{id}",
    params(("id" = String, Path, description = "Highlight ID")),
    request_body = UpdateHighlightRequest,
    responses((status = 200, body = HighlightDto)),
    tag = "reader"
)]
pub async fn update_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateHighlightRequest>,
) -> AppResult<Json<HighlightDto>> {
    let existing = highlights::Entity::find_by_id(&id)
        .filter(highlights::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("划线记录不存在".to_string()))?;

    let mut active: highlights::ActiveModel = existing.into();
    if let Some(color) = req.color {
        let valid = validate_color(&color)?;
        active.color = Set(valid.to_string());
    }
    if let Some(note) = req.note {
        active.note = Set(note.trim().to_string());
    }
    if let Some(title) = req.chapter_title {
        active.chapter_title = Set(title.trim().to_string());
    }
    active.updated_at = Set(Utc::now());
    let updated = active.update(&state.db).await?;

    Ok(Json(HighlightDto::from(updated)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/highlights/{id}",
    params(("id" = String, Path, description = "Highlight ID")),
    responses((status = 200, body = OkResponse)),
    tag = "reader"
)]
pub async fn delete_highlight(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(id): Path<String>,
) -> AppResult<Json<OkResponse>> {
    let existing = highlights::Entity::find_by_id(&id)
        .filter(highlights::Column::UserId.eq(&user.id))
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("划线记录不存在".to_string()))?;

    highlights::Entity::delete_by_id(existing.id)
        .exec(&state.db)
        .await?;

    Ok(Json(OkResponse { ok: true }))
}

#[utoipa::path(
    get,
    path = "/api/v1/books/{id}/highlights/export.md",
    params(("id" = String, Path, description = "Book ID")),
    responses((status = 200, description = "Obsidian-compatible Markdown file", body = String, content_type = "text/markdown")),
    tag = "reader"
)]
pub async fn export_highlights_md(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Path(book_id): Path<String>,
) -> AppResult<Response> {
    let book = books::Entity::find_by_id(&book_id)
        .one(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("书籍不存在".to_string()))?;

    let rows = highlights::Entity::find()
        .filter(highlights::Column::UserId.eq(&user.id))
        .filter(highlights::Column::BookId.eq(&book_id))
        .order_by_asc(highlights::Column::CreatedAt)
        .all(&state.db)
        .await?;

    let dtos: Vec<HighlightDto> = rows.into_iter().map(HighlightDto::from).collect();
    let toc: Vec<TocItem> = serde_json::from_value(book.toc_json).unwrap_or_default();
    let meta = BookExportMeta {
        title: book.title.clone(),
        authors: book.authors.clone(),
        language: book.language.clone(),
    };

    let markdown = export_highlights_markdown(&meta, &toc, &dtos, Utc::now());

    let ascii_name = format!("{}-highlights.md", sanitize_ascii_filename(&book.title));
    let utf8_name = utf8_percent_encode(
        &format!("{}-highlights.md", book.title.trim().replace('/', "_")),
        NON_ALPHANUMERIC,
    )
    .to_string();

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/markdown; charset=utf-8")
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{ascii_name}\"; filename*=UTF-8''{utf8_name}"),
        )
        .body(Body::from(markdown))
        .map_err(|e| AppError::internal(e.to_string()))?;

    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn obsidian_markdown_export_groups_by_toc_order_and_formats_frontmatter() {
        let meta = BookExportMeta {
            title: "The \"Glass\" Meridian".to_string(),
            authors: "Clara Vance".to_string(),
            language: "en".to_string(),
        };
        let toc = vec![
            TocItem {
                title: "Chapter 1: Opening".to_string(),
                href: "text/ch01.xhtml".to_string(),
                children: vec![],
            },
            TocItem {
                title: "Chapter 2: The Ridge".to_string(),
                href: "text/ch02.xhtml".to_string(),
                children: vec![],
            },
        ];
        let ts = Utc.with_ymd_and_hms(2026, 12, 14, 2, 30, 0).unwrap();

        // Intentionally insert Chapter 2 before Chapter 1 to verify TOC ordering
        let items = vec![
            HighlightDto {
                id: "h2".to_string(),
                book_id: "b1".to_string(),
                spine_href: "text/ch02.xhtml".to_string(),
                chapter_title: String::new(), // falls back to TOC title
                cfi: "epubcfi(/6/6!/4/2)".to_string(),
                block_index: Some(0),
                quoted_text: "The ridge stood silent under pale stars.".to_string(),
                prefix_context: String::new(),
                suffix_context: String::new(),
                color: "blue".to_string(),
                note: String::new(),
                created_at: ts,
                updated_at: ts,
            },
            HighlightDto {
                id: "h1".to_string(),
                book_id: "b1".to_string(),
                spine_href: "text/ch01.xhtml".to_string(),
                chapter_title: "Chapter 1: Opening".to_string(),
                cfi: "epubcfi(/6/4!/4/2)".to_string(),
                block_index: Some(1),
                quoted_text: "Before dawn broke over Solis Basin,\nthe wind carried salt.".to_string(),
                prefix_context: String::new(),
                suffix_context: String::new(),
                color: "yellow".to_string(),
                note: "开篇意象极佳".to_string(),
                created_at: ts,
                updated_at: ts,
            },
        ];

        let md = export_highlights_markdown(&meta, &toc, &items, ts);

        assert!(md.starts_with("---\ntitle: \"The \\\"Glass\\\" Meridian\"\nauthor: \"Clara Vance\"\nlanguage: \"en\"\nexported_at: \"2026-12-14T02:30:00Z\"\nhighlights_count: 2\ntags:\n  - lecto\n  - reading-notes\n---\n"));
        let ch1_pos = md.find("## Chapter 1: Opening").expect("ch1 header");
        let ch2_pos = md.find("## Chapter 2: The Ridge").expect("ch2 header");
        assert!(ch1_pos < ch2_pos, "chapters should follow TOC order");
        assert!(md.contains("> Before dawn broke over Solis Basin,\n> the wind carried salt."));
        assert!(md.contains("开篇意象极佳"));
        assert!(md.contains("*(yellow · 2026-12-14 02:30 UTC)*"));
        assert!(md.contains("*(blue · 2026-12-14 02:30 UTC)*"));
    }
}
