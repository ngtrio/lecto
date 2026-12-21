//! Read-only EPUB parsing backed by `rbook`, deterministic HTML5 `TranslatableBlock`
//! extraction, sanitized chapter streaming, and translation preflight.

pub mod render;

use std::collections::HashMap;
use std::io::{self, Cursor};
use std::path::Path;

use percent_encoding::percent_decode_str;
use rbook::ebook::element::Href;
use rbook::ebook::errors::{ArchiveError, EbookError};
use rbook::ebook::toc::TocEntryKind;
use rbook::epub::metadata::EpubVersion;
use rbook::epub::toc::EpubTocEntry;
use rbook::Epub;
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use render::{BookManifest, ChapterContent, ManifestSpineItem};

#[derive(Debug, thiserror::Error)]
pub enum EpubError {
    #[error("无效的 EPUB 文件: {0}")]
    Archive(String),
    #[error("缺少必要 EPUB 文件: {0}")]
    MissingEntry(String),
    #[error("禁止访问的 EPUB 资源: {0}")]
    ForbiddenAsset(String),
    #[error("读取 EPUB 内容失败: {0}")]
    Io(#[from] io::Error),
}

impl From<ArchiveError> for EpubError {
    fn from(e: ArchiveError) -> Self {
        match e {
            ArchiveError::UnreadableArchive { source, .. } if source.kind() == io::ErrorKind::NotFound => Self::Io(source),
            ArchiveError::InvalidResource { resource, .. } => Self::MissingEntry(resource.to_string()),
            other => Self::Archive(other.to_string()),
        }
    }
}

impl From<EbookError> for EpubError {
    fn from(e: EbookError) -> Self {
        match e {
            EbookError::Archive(a) => Self::from(a),
            other => Self::Archive(other.to_string()),
        }
    }
}

pub type EpubResult<T> = Result<T, EpubError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TocItem {
    pub title: String,
    pub href: String,
    pub children: Vec<TocItem>,
}

#[derive(Debug)]
pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub ext: String,
}

#[derive(Debug)]
pub struct EpubMetadata {
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub chapter_count: i32,
    pub cover: Option<CoverImage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslatableBlock {
    pub block_index: i32,
    pub source_hash: String,
    pub text: String,
}

#[derive(Debug)]
pub struct PreflightChapter {
    pub spine_href: String,
    pub title: String,
    pub skip_reason: Option<String>,
    pub block_hashes: Vec<String>,
}

#[derive(Debug)]
pub struct BookPreflight {
    detected_language: String,
    pub detected_language_label: String,
    base_tokens: usize,
    pub chapters: Vec<PreflightChapter>,
}

impl BookPreflight {
    /// Evaluates `(same_language, estimated_tokens)` for `target_lang` without cloning chapters.
    pub fn eval_target(&self, target_lang: &str) -> (bool, usize) {
        let target_base = target_lang.split('-').next().unwrap_or("zh").to_ascii_lowercase();
        let same_language = self.detected_language == target_base;
        let estimated_tokens = if same_language || self.base_tokens == 0 {
            0
        } else {
            (self.base_tokens.max(50) as f64 * 2.85) as usize
        };
        (same_language, estimated_tokens)
    }
}

pub fn compute_sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn normalize_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Shared XML/HTML escaping for text nodes and quoted attribute values.
pub(super) fn escape_xml_into(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape_xml_into(s, &mut out);
    out
}

/// CJK ideographs, kana and hangul (punctuation excluded).
pub(super) fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
}

/// Unified lightweight token estimator (~0.25 token/ASCII char, ~1 token/CJK char).
pub fn estimate_tokens(text: &str) -> usize {
    let q: usize = text
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() { 1 } else if is_cjk(c) { 4 } else { 2 })
        .sum();
    q.div_ceil(4)
}

pub fn normalize_rel_href(raw: &str) -> String {
    let base = raw.split('#').next().unwrap_or(raw).trim();
    normalize_path_segments(&percent_decode_str(base).decode_utf8_lossy())
}

/// Deduplicated TOC flattener yielding `(base_href_without_fragment, first_seen_title)` in reading order.
pub fn flatten_toc(items: &[TocItem], out: &mut Vec<(String, String)>) {
    for item in items {
        let base = item.href.split('#').next().unwrap_or(&item.href).trim().to_string();
        if !base.is_empty() && !out.iter().any(|(h, _)| h == &base) {
            out.push((base, item.title.clone()));
        }
        flatten_toc(&item.children, out);
    }
}

// ============================================================================
// `rbook`-Backed EPUB Operations
// ============================================================================

/// Extracts standard EPUB 2/3 metadata, spine chapter count, and cover image on upload.
pub fn read_metadata(
    bytes: impl AsRef<[u8]> + Send + Sync + 'static,
    fallback_filename: &str,
) -> EpubResult<EpubMetadata> {
    let epub = Epub::options().skip_toc(true).read(Cursor::new(bytes))?;
    let md = epub.metadata();

    let mut title = md.title().map(|t| t.value().trim().to_string()).unwrap_or_default();
    if title.is_empty() {
        title = fallback_filename.trim_end_matches(".epub").trim_end_matches(".EPUB").trim().into();
        if title.is_empty() { title = "Untitled Book".into(); }
    }
    let authors = md.creators().map(|c| c.value().trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let language = md.language().map(|l| l.value().trim().to_string()).unwrap_or_default();
    let publisher = md.publishers().next().map(|p| p.value().trim().to_string()).unwrap_or_default();
    let description = md.description().map(|d| strip_html_tags(d.value())).unwrap_or_default();
    let isbn = md
        .identifiers()
        .find_map(|id| {
            let val = id.value().trim();
            if val.to_ascii_lowercase().starts_with("urn:isbn:") {
                return Some(val[9..].trim().to_string()).filter(|s| !s.is_empty());
            }
            (id.scheme().is_some_and(|s| s.code().eq_ignore_ascii_case("isbn")) && !val.is_empty()).then(|| val.to_string())
        })
        .unwrap_or_default();

    let cover = epub.manifest().cover_image().and_then(|ci| {
        ci.read_bytes().ok().map(|bytes| {
            let ext = match ci.media_type() {
                "image/png" => "png",
                "image/webp" => "webp",
                "image/gif" => "gif",
                "image/svg+xml" => "svg",
                _ => "jpg",
            };
            CoverImage { bytes, ext: ext.into() }
        })
    });

    Ok(EpubMetadata {
        title,
        authors,
        language,
        description,
        publisher,
        isbn,
        chapter_count: epub.spine().len() as i32,
        cover,
    })
}

/// Builds reader TOC, spine weights, and print page count via `rbook`.
pub fn read_manifest(path: &Path) -> EpubResult<BookManifest> {
    let epub = Epub::options().skip_metadata(true).open(path)?;
    let pkg_dir = epub.package().directory().decode().into_owned();
    let (mut toc, title_by_href) = extract_toc_and_titles(&epub, &pkg_dir);

    let mut spine = Vec::with_capacity(epub.spine().len());
    let mut total_weight = 0u64;
    for (idx, sp) in epub.spine().iter().enumerate() {
        let Some(me) = sp.manifest_entry() else { continue };
        let href = pkg_rel_href(&pkg_dir, me.href());
        let title = title_by_href.get(&href).cloned().unwrap_or_else(|| format!("Section {}", idx + 1));
        let weight = me.copy_bytes(&mut io::sink()).unwrap_or(1).max(1);
        total_weight += weight;
        spine.push(ManifestSpineItem { href, title, weight });
    }
    if toc.is_empty() {
        toc = spine.iter().map(|s| TocItem { title: s.title.clone(), href: s.href.clone(), children: vec![] }).collect();
    }

    let print_page_total = epub
        .toc()
        .page_list()
        .and_then(|root| root.flatten().filter_map(|e| render::normalize_print_page_label(&normalize_whitespace(e.label()))).last());

    Ok(BookManifest { toc, spine, total_weight, print_page_total })
}

/// Scans all chapters for translation block hashes, non-body page skips, body language, and token count.
pub fn preflight(path: &Path) -> EpubResult<BookPreflight> {
    let epub = Epub::options().retain_variants(true).open(path)?;
    let pkg_dir = epub.package().directory().decode().into_owned();
    let opf_lang = epub.metadata().language().map(|l| l.value().trim().to_string()).unwrap_or_default();
    let (_, title_by_href) = extract_toc_and_titles(&epub, &pkg_dir);
    let guide_skips = collect_guide_skips(&epub, &pkg_dir);

    let mut chapters = Vec::with_capacity(epub.spine().len());
    let mut lang_sample = String::new();
    let mut base_tokens = 0usize;

    for (idx, sp) in epub.spine().iter().enumerate() {
        let Some(me) = sp.manifest_entry() else { continue };
        let href = pkg_rel_href(&pkg_dir, me.href());
        let title = title_by_href.get(&href).cloned().unwrap_or_else(|| format!("Section {}", idx + 1));
        let is_nav = me.properties().has_property("nav");
        let html_str = me.read_str().unwrap_or_default();
        let doc = Html::parse_document(&html_str);
        let root = chapter_root(&doc);
        let blocks: Vec<TranslatableBlock> = collect_blocks(root).into_iter().map(|(_, b)| b).collect();
        let skip_reason = detect_skip_reason(&href, &title, is_nav, root, &guide_skips, blocks.len());

        if skip_reason.is_none() {
            for b in &blocks {
                base_tokens += estimate_tokens(&b.text);
                if lang_sample.len() < 8000 {
                    lang_sample.push_str(&b.text);
                    lang_sample.push('\n');
                }
            }
        }
        chapters.push(PreflightChapter {
            spine_href: href,
            title,
            skip_reason,
            block_hashes: blocks.into_iter().map(|b| b.source_hash).collect(),
        });
    }

    let (detected_language, detected_language_label) = detect_body_language(&lang_sample, &opf_lang);
    Ok(BookPreflight { detected_language, detected_language_label, base_tokens, chapters })
}

/// Reads and sanitizes a single chapter using pre-resolved manifest spine metadata (skips OPF metadata/manifest/spine/toc).
pub fn read_chapter(path: &Path, spine: &[ManifestSpineItem], book_id: &str, raw_href: &str) -> EpubResult<ChapterContent> {
    let target_href = normalize_rel_href(raw_href);
    let section_index = spine
        .iter()
        .position(|sp| sp.href == target_href)
        .ok_or_else(|| EpubError::MissingEntry(format!("章节不存在: {target_href}")))?;
    let epub = Epub::options().skip_metadata(true).skip_manifest(true).skip_spine(true).skip_toc(true).open(path)?;
    let raw_html = epub.read_resource_str(&target_href)?;
    Ok(ChapterContent {
        section_index,
        section_count: spine.len(),
        title: spine[section_index].title.clone(),
        prev_href: section_index.checked_sub(1).map(|i| spine[i].href.clone()),
        next_href: spine.get(section_index + 1).map(|s| s.href.clone()),
        body: render::sanitize_and_annotate_chapter(&raw_html, book_id, &target_href),
        spine_href: target_href,
    })
}

/// Extracts deterministic `TranslatableBlock`s for a single chapter (skips OPF metadata/manifest/spine/toc).
pub fn read_chapter_blocks(path: &Path, spine_href: &str) -> EpubResult<Vec<TranslatableBlock>> {
    let target_href = normalize_rel_href(spine_href);
    let epub = Epub::options().skip_metadata(true).skip_manifest(true).skip_spine(true).skip_toc(true).open(path)?;
    Ok(extract_blocks_from_html(&epub.read_resource_str(&target_href)?))
}

/// Reads a static media/font asset inside the EPUB package directory with strict path and MIME allowlisting.
pub fn read_asset(path: &Path, raw_asset_path: &str) -> EpubResult<(Vec<u8>, String)> {
    let trimmed = raw_asset_path.trim().trim_start_matches('/');
    let decoded = percent_decode_str(trimmed).decode_utf8_lossy();
    let norm = normalize_rel_href(trimmed);
    if norm.is_empty() || decoded.contains(['\0', '\\']) || decoded.split('/').any(|seg| seg == "..") {
        return Err(EpubError::ForbiddenAsset(raw_asset_path.into()));
    }

    let epub = Epub::options().skip_metadata(true).skip_spine(true).skip_toc(true).open(path)?;
    let pkg_dir = epub.package().directory().decode();
    let abs_href = if pkg_dir == "/" { format!("/{norm}") } else { format!("{pkg_dir}/{norm}") };
    let mime = epub
        .manifest()
        .iter()
        .find(|m| m.href().path().decode() == abs_href)
        .map(|m| m.media_type().to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| mime_guess::from_path(&norm).first_or_octet_stream().essence_str().to_string());
    if !render::is_safe_asset_mime(&mime) {
        return Err(EpubError::ForbiddenAsset(format!("{norm} ({mime})")));
    }
    let bytes = epub.read_resource_bytes(&abs_href)?;
    Ok((bytes, mime))
}

fn pkg_rel_href(pkg_dir: &str, href: Href<'_>) -> String {
    let decoded = href.path().decode();
    let rel = if pkg_dir == "/" {
        decoded.trim_start_matches('/')
    } else {
        decoded
            .strip_prefix(pkg_dir)
            .and_then(|r| r.strip_prefix('/'))
            .unwrap_or_else(|| decoded.trim_start_matches('/'))
    };
    match href.fragment().filter(|f| !f.is_empty()) {
        Some(f) => format!("{rel}#{f}"),
        None => rel.to_string(),
    }
}

fn convert_toc_entries(parent: EpubTocEntry<'_>, pkg_dir: &str) -> Vec<TocItem> {
    parent
        .iter()
        .filter_map(|entry| {
            let title = normalize_whitespace(entry.label());
            if title.is_empty() { return None; }
            let href = entry.href().map(|h| pkg_rel_href(pkg_dir, h)).unwrap_or_default();
            let children = convert_toc_entries(entry, pkg_dir);
            Some(TocItem { title, href, children })
        })
        .collect()
}

fn extract_toc_and_titles(epub: &Epub, pkg_dir: &str) -> (Vec<TocItem>, HashMap<String, String>) {
    let toc = epub.toc().contents().map(|root| convert_toc_entries(root, pkg_dir)).unwrap_or_default();
    let mut flat = Vec::new();
    flatten_toc(&toc, &mut flat);
    (toc, flat.into_iter().collect())
}

fn collect_guide_skips(epub: &Epub, pkg_dir: &str) -> HashMap<String, String> {
    const SKIP_TYPES: [&str; 9] = ["cover", "title-page", "titlepage", "copyright-page", "toc", "loi", "lot", "colophon", "index"];
    let mut map = HashMap::new();
    for ver in [EpubVersion::EPUB2, EpubVersion::EPUB3] {
        if let Some(root) = epub.toc().by_kind_version(TocEntryKind::Landmarks, ver) {
            for entry in root.flatten() {
                if let (Some(kind), Some(href)) = (entry.kind_raw(), entry.href()) {
                    let kl = kind.to_ascii_lowercase();
                    if SKIP_TYPES.contains(&kl.as_str()) {
                        map.entry(pkg_rel_href(pkg_dir, href.path())).or_insert_with(|| format!("非正文页 ({kl})"));
                    }
                }
            }
        }
    }
    map
}

// ============================================================================
// HTML5 Leaf-Block Extraction & Preflight Classifiers
// ============================================================================

pub(super) fn has_semantic(el: &ElementRef<'_>, types: &[&str], roles: &[&str]) -> bool {
    el.value().attrs().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        let wanted = if k == "role" { roles } else if k == "type" || k.ends_with(":type") { types } else { return false };
        v.split_whitespace().any(|t| wanted.contains(&t))
    })
}

pub(super) fn is_pagebreak_element(el: &ElementRef<'_>) -> bool {
    has_semantic(el, &["pagebreak"], &["doc-pagebreak"])
}

pub(super) fn is_hidden_element(el: &ElementRef<'_>) -> bool {
    el.value().attrs().any(|(k, v)| k.eq_ignore_ascii_case("hidden") && !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "until-found"))
}

#[rustfmt::skip]
pub(super) fn is_dropped_subtree_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "head" | "link" | "meta" | "base"
            | "iframe" | "object" | "embed" | "applet" | "foreignobject"
            | "form" | "input" | "button" | "textarea" | "select" | "option"
    )
}

pub(super) fn is_excluded_element(el: &ElementRef<'_>) -> bool {
    let tag = el.value().name();
    is_dropped_subtree_tag(tag)
        || matches!(tag, "svg" | "math" | "pre")
        || is_hidden_element(el)
        || is_pagebreak_element(el)
        || (tag == "nav" && has_semantic(el, &["toc"], &["doc-toc"]))
}

fn is_candidate_block_tag(tag: &str) -> bool {
    matches!(tag, "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote" | "figcaption" | "dt" | "dd" | "td" | "th")
}

fn has_candidate_descendant(el: ElementRef<'_>) -> bool {
    el.children().filter_map(ElementRef::wrap).any(|c| !is_excluded_element(&c) && (is_candidate_block_tag(c.value().name()) || has_candidate_descendant(c)))
}

fn collect_element_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(t),
            Node::Element(_) => {
                if let Some(ce) = ElementRef::wrap(child).filter(|c| !is_excluded_element(c)) {
                    collect_element_text(ce, out);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn chapter_root(doc: &Html) -> ElementRef<'_> {
    doc.select(&Selector::parse("body").unwrap()).next().unwrap_or_else(|| doc.root_element())
}

pub(super) fn collect_blocks(root: ElementRef<'_>) -> Vec<(ElementRef<'_>, TranslatableBlock)> {
    fn walk<'a>(el: ElementRef<'a>, out: &mut Vec<(ElementRef<'a>, TranslatableBlock)>) {
        if is_excluded_element(&el) { return; }
        if is_candidate_block_tag(el.value().name()) && !has_candidate_descendant(el) {
            let mut raw = String::new();
            collect_element_text(el, &mut raw);
            let text = normalize_whitespace(&raw);
            if text.chars().any(char::is_alphabetic) {
                let source_hash = compute_sha256(text.as_bytes())[..16].to_string();
                let block_index = out.len() as i32;
                out.push((el, TranslatableBlock { block_index, source_hash, text }));
            }
            return;
        }
        for child in el.children().filter_map(ElementRef::wrap) { walk(child, out); }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

pub fn extract_blocks_from_html(html_str: &str) -> Vec<TranslatableBlock> {
    let doc = Html::parse_document(html_str);
    collect_blocks(chapter_root(&doc)).into_iter().map(|(_, b)| b).collect()
}

fn lang_label(code: &str) -> String {
    match code {
        "en" => "English (en)".into(),
        "zh" => "中文 (zh)".into(),
        "ja" => "日本語 (ja)".into(),
        "ko" => "한국어 (ko)".into(),
        "fr" => "Français (fr)".into(),
        "de" => "Deutsch (de)".into(),
        "es" => "Español (es)".into(),
        "ru" => "Русский (ru)".into(),
        other => other.into(),
    }
}

fn detect_body_language(sample: &str, opf_lang: &str) -> (String, String) {
    if let Some(info) = whatlang::detect(sample).filter(|i| i.is_reliable() || sample.chars().count() >= 60) {
        let code = match info.lang() {
            whatlang::Lang::Eng => "en",
            whatlang::Lang::Cmn => "zh",
            whatlang::Lang::Jpn => "ja",
            whatlang::Lang::Kor => "ko",
            whatlang::Lang::Fra => "fr",
            whatlang::Lang::Deu => "de",
            whatlang::Lang::Spa => "es",
            whatlang::Lang::Rus => "ru",
            other => return (other.code().into(), format!("{} ({})", other.name(), other.code())),
        };
        return (code.into(), lang_label(code));
    }
    let fb = opf_lang.split('-').next().unwrap_or("en").trim().to_ascii_lowercase();
    let code = if fb.is_empty() { "en".into() } else { fb };
    let label = lang_label(&code);
    (code, label)
}

fn detect_skip_reason(
    href: &str,
    title: &str,
    is_nav: bool,
    root: ElementRef<'_>,
    guide_skips: &HashMap<String, String>,
    block_count: usize,
) -> Option<String> {
    const SKIP_KINDS: [(&str, &str, &str, &str); 6] = [
        ("cover", "cover", "doc-cover", "封面页"),
        ("titlepage", "titlepage", "doc-titlepage", "扉页"),
        ("copyright", "copyright-page", "doc-credit", "版权页"),
        ("colophon", "colophon", "doc-colophon", "版权/版本页"),
        ("toc", "toc", "doc-toc", "目录页"),
        ("index", "index", "doc-index", "索引页"),
    ];
    if is_nav {
        return Some("导航目录页 (nav)".into());
    }
    if let Some(reason) = guide_skips.get(href) {
        return Some(reason.clone());
    }
    let (lh, lt) = (href.to_ascii_lowercase(), title.to_ascii_lowercase());
    for (kw, _, _, label) in SKIP_KINDS {
        if lh.contains(kw) || lt == kw {
            return Some(label.into());
        }
    }
    for el in std::iter::once(root).chain(root.children().filter_map(ElementRef::wrap).filter(|e| e.value().name() != "nav")) {
        for (_, et, role, label) in SKIP_KINDS {
            if has_semantic(&el, &[et], &[role]) {
                return Some(format!("{label} (epub:type)"));
            }
        }
    }
    (block_count == 0).then(|| "无正文文本（纯图片/空白页）".into())
}

pub(super) fn dir_prefix(path: &str) -> String {
    path.rfind('/').map_or_else(String::new, |i| path[..=i].into())
}

pub(super) fn join_rel_href(base_dir: &str, raw: &str) -> String {
    let (path_part, frag) = raw.split_once('#').map_or((raw, None), |(p, f)| (p, Some(f)));
    let decoded = percent_decode_str(path_part.trim()).decode_utf8_lossy();
    let combined = if base_dir.is_empty() || decoded.starts_with('/') {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{base_dir}{decoded}")
    };
    let norm = normalize_path_segments(&combined);
    match frag {
        Some(f) if !f.is_empty() => format!("{norm}#{f}"),
        _ => norm,
    }
}

fn normalize_path_segments(path: &str) -> String {
    let mut stack = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => { stack.pop(); }
            s => stack.push(s),
        }
    }
    stack.join("/")
}

fn strip_html_tags(s: &str) -> String {
    normalize_whitespace(&Html::parse_fragment(s).root_element().text().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_deterministic_leaf_blocks_and_tolerates_epub2_entities() {
        let html = r#"<?xml version="1.0" encoding="utf-8"?>
        <html xmlns="http://www.w3.org/1999/xhtml">
          <head><title>Ch 1</title><style>body { color: black; }</style></head>
          <body>
            <h1>Chapter 1 &mdash; The Salt Horizon</h1>
            <p>Before dawn broke over <em>Solis Basin</em>,&nbsp;the wind carried a faint scent.</p>
            <blockquote><p>Nested paragraph inside blockquote only emits once.</p></blockquote>
            <pre><code>let x = 42;</code></pre>
            <p>123 — ...</p>
            <ul><li>First item</li><li>Second item</li></ul>
          </body>
        </html>"#;
        let blocks = extract_blocks_from_html(html);
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[0].block_index, 0);
        assert!(blocks[0].text.contains("Chapter 1"));
        assert_eq!(blocks[1].text, "Before dawn broke over Solis Basin, the wind carried a faint scent.");
        assert_eq!(blocks[2].text, "Nested paragraph inside blockquote only emits once.");
        assert_eq!(blocks[3].text, "First item");
        assert_eq!(blocks[4].text, "Second item");
        assert_eq!(blocks[0].source_hash.len(), 16);
    }

    #[test]
    fn estimate_tokens_weights_ascii_and_cjk_differently() {
        let en_tokens = estimate_tokens("The wind from Solis Basin reminded Mira of Master Vaelen's warning.");
        assert!((15..=20).contains(&en_tokens));
        let zh = "来自索利斯盆地的风让米拉想起了瓦伦大师的警告。";
        assert_eq!(estimate_tokens(zh), zh.chars().count());
    }
}
