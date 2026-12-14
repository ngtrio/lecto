//! Pure read-only EPUB inspection, deterministic HTML5 TranslatableBlock extraction,
//! and zero-cost translation preflight (whatlang language detection + epub:type skip analysis).
//! Zero database, zero network, zero ZIP writing.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use md5::Md5;
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use zip::ZipArchive;

#[derive(Debug, thiserror::Error)]
pub enum EpubError {
    #[error("无效的 EPUB 压缩包: {0}")]
    InvalidZip(#[from] zip::result::ZipError),
    #[error("缺少必要 EPUB 文件: {0}")]
    MissingEntry(String),
    #[error("EPUB XML 解析失败: {0}")]
    InvalidXml(String),
    #[error("读取 EPUB 内容失败: {0}")]
    Io(#[from] std::io::Error),
}

pub type EpubResult<T> = Result<T, EpubError>;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TocItem {
    pub title: String,
    pub href: String,
    #[serde(default)]
    #[schema(no_recursion)]
    pub children: Vec<TocItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SpineItem {
    pub href: String,
    pub title: String,
    pub media_type: String,
    pub properties: String,
}

#[derive(Debug, Clone)]
pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub media_type: String,
    pub ext: String,
}

#[derive(Debug, Clone)]
pub struct InspectedEpub {
    pub sha256: String,
    pub partial_md5: String,
    pub title: String,
    pub authors: String,
    pub language: String,
    pub description: String,
    pub publisher: String,
    pub isbn: String,
    pub toc: Vec<TocItem>,
    pub spine: Vec<SpineItem>,
    pub cover: Option<CoverImage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct TranslatableBlock {
    pub block_index: i32,
    pub source_hash: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PreflightChapter {
    pub spine_href: String,
    pub title: String,
    pub block_count: usize,
    pub char_count: usize,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    /// Deterministic `source_hash` per `block_index` (in-memory only; omitted from JSON/OpenAPI).
    #[serde(skip)]
    #[schema(ignore)]
    pub block_hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TranslationPreflight {
    pub detected_language: String,
    pub detected_language_label: String,
    pub target_lang: String,
    pub same_language: bool,
    pub total_chapters: usize,
    pub translatable_chapters: usize,
    pub skipped_chapters: usize,
    pub total_blocks: usize,
    pub estimated_tokens_min: usize,
    pub estimated_tokens_max: usize,
    pub chapters: Vec<PreflightChapter>,
}

/// Computes full SHA-256 hex digest.
pub fn compute_sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Computes KOReader-compatible partial MD5 for Phase 2 `kosync` forward compatibility.
pub fn compute_partial_md5(bytes: &[u8]) -> String {
    let mut hasher = Md5::new();
    let step: usize = 1024;
    let len = bytes.len();
    for i in -1i32..=10 {
        let offset = if i < 0 {
            0usize
        } else {
            step.checked_shl((2 * i) as u32).unwrap_or(usize::MAX)
        };
        if offset >= len {
            break;
        }
        let end = (offset + step).min(len);
        hasher.update(&bytes[offset..end]);
    }
    hex::encode(hasher.finalize())
}

pub fn inspect_epub(bytes: &[u8], fallback_filename: &str) -> EpubResult<InspectedEpub> {
    let sha256 = compute_sha256(bytes);
    let partial_md5 = compute_partial_md5(bytes);

    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let container_xml = read_zip_string(&mut archive, "META-INF/container.xml")?;
    let opf_path = parse_container_opf_path(&container_xml)?;
    let opf_dir = dir_prefix(&opf_path);
    let opf_xml = read_zip_string(&mut archive, &opf_path)?;

    let doc = roxmltree::Document::parse(&opf_xml)
        .map_err(|e| EpubError::InvalidXml(format!("OPF: {e}")))?;

    let mut title = String::new();
    let mut authors = Vec::new();
    let mut language = String::new();
    let mut description = String::new();
    let mut publisher = String::new();
    let mut isbn = String::new();
    let mut meta_cover_id: Option<String> = None;

    if let Some(meta_node) = doc.descendants().find(|n| n.has_tag_name("metadata")) {
        for child in meta_node.children().filter(|n| n.is_element()) {
            let local = child.tag_name().name();
            let text = child.text().unwrap_or("").trim();
            match local {
                "title" if title.is_empty() && !text.is_empty() => {
                    title = text.to_string();
                }
                "creator" if !text.is_empty() => {
                    authors.push(text.to_string());
                }
                "language" if language.is_empty() && !text.is_empty() => {
                    language = text.to_string();
                }
                "description" if description.is_empty() && !text.is_empty() => {
                    description = strip_html_tags(text);
                }
                "publisher" if publisher.is_empty() && !text.is_empty() => {
                    publisher = text.to_string();
                }
                "identifier" if isbn.is_empty() && !text.is_empty() => {
                    let is_isbn_attr = child
                        .attributes()
                        .any(|a| a.name().eq_ignore_ascii_case("scheme") && a.value().eq_ignore_ascii_case("isbn"));
                    let lower = text.to_ascii_lowercase();
                    if is_isbn_attr || lower.starts_with("urn:isbn:") || looks_like_isbn(text) {
                        isbn = text
                            .trim_start_matches("urn:isbn:")
                            .trim_start_matches("URN:ISBN:")
                            .trim()
                            .to_string();
                    }
                }
                "meta" => {
                    if child.attribute("name") == Some("cover") {
                        if let Some(c) = child.attribute("content") {
                            meta_cover_id = Some(c.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if title.is_empty() {
        title = fallback_filename
            .trim_end_matches(".epub")
            .trim_end_matches(".EPUB")
            .to_string();
        if title.is_empty() {
            title = "Untitled Book".to_string();
        }
    }

    // Parse manifest
    #[derive(Clone)]
    struct ManifestItem {
        id: String,
        href: String,       // normalized relative to OPF
        full_path: String,  // path inside ZIP
        media_type: String,
        properties: String,
    }

    let mut manifest_by_id: HashMap<String, ManifestItem> = HashMap::new();
    let mut nav_item: Option<ManifestItem> = None;
    let mut ncx_item: Option<ManifestItem> = None;
    let mut cover_item: Option<ManifestItem> = None;

    if let Some(manifest_node) = doc.descendants().find(|n| n.has_tag_name("manifest")) {
        for item in manifest_node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("item"))
        {
            let Some(id) = item.attribute("id") else { continue };
            let Some(raw_href) = item.attribute("href") else { continue };
            let media_type = item.attribute("media-type").unwrap_or("").to_string();
            let properties = item.attribute("properties").unwrap_or("").to_string();
            let norm_href = normalize_rel_href(raw_href);
            let full_path = join_zip_path(&opf_dir, &norm_href);

            let mi = ManifestItem {
                id: id.to_string(),
                href: norm_href,
                full_path,
                media_type: media_type.clone(),
                properties: properties.clone(),
            };

            if properties.split_whitespace().any(|p| p == "nav") {
                nav_item = Some(mi.clone());
            }
            if media_type == "application/x-dtbncx+xml" {
                ncx_item = Some(mi.clone());
            }
            if properties.split_whitespace().any(|p| p == "cover-image") {
                cover_item = Some(mi.clone());
            }
            manifest_by_id.insert(id.to_string(), mi);
        }
    }

    if cover_item.is_none() {
        if let Some(cid) = &meta_cover_id {
            if let Some(found) = manifest_by_id.get(cid) {
                if found.media_type.starts_with("image/") {
                    cover_item = Some(found.clone());
                }
            }
        }
    }
    if cover_item.is_none() {
        cover_item = manifest_by_id
            .values()
            .find(|m| {
                m.media_type.starts_with("image/")
                    && (m.id.to_ascii_lowercase().contains("cover")
                        || m.href.to_ascii_lowercase().contains("cover"))
            })
            .cloned();
    }

    // Parse TOC (EPUB 3 NAV -> EPUB 2 NCX -> fallback to spine)
    let mut toc: Vec<TocItem> = Vec::new();
    if let Some(nav) = &nav_item {
        if let Ok(nav_html) = read_zip_string(&mut archive, &nav.full_path) {
            let nav_dir = dir_prefix(&nav.href);
            toc = parse_nav_toc(&nav_html, &nav_dir);
        }
    }
    if toc.is_empty() {
        if let Some(ncx) = &ncx_item {
            if let Ok(ncx_xml) = read_zip_string(&mut archive, &ncx.full_path) {
                let ncx_dir = dir_prefix(&ncx.href);
                toc = parse_ncx_toc(&ncx_xml, &ncx_dir);
            }
        }
    }

    // Build title lookup from TOC
    let mut title_by_href: HashMap<String, String> = HashMap::new();
    collect_toc_titles(&toc, &mut title_by_href);

    // Parse spine
    let mut spine = Vec::new();
    if let Some(spine_node) = doc.descendants().find(|n| n.has_tag_name("spine")) {
        for (idx, itemref) in spine_node
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("itemref"))
            .enumerate()
        {
            let Some(idref) = itemref.attribute("idref") else {
                continue;
            };
            if let Some(mi) = manifest_by_id.get(idref) {
                let ch_title = title_by_href
                    .get(&mi.href)
                    .cloned()
                    .unwrap_or_else(|| format!("Section {}", idx + 1));
                spine.push(SpineItem {
                    href: mi.href.clone(),
                    title: ch_title,
                    media_type: mi.media_type.clone(),
                    properties: mi.properties.clone(),
                });
            }
        }
    }

    if toc.is_empty() {
        toc = spine
            .iter()
            .map(|s| TocItem {
                title: s.title.clone(),
                href: s.href.clone(),
                children: Vec::new(),
            })
            .collect();
    }

    // Read cover bytes if present
    let cover = if let Some(ci) = cover_item {
        read_zip_bytes(&mut archive, &ci.full_path).ok().map(|b| {
            let ext = match ci.media_type.as_str() {
                "image/png" => "png",
                "image/webp" => "webp",
                "image/gif" => "gif",
                "image/svg+xml" => "svg",
                _ => "jpg",
            };
            CoverImage {
                bytes: b,
                media_type: ci.media_type,
                ext: ext.to_string(),
            }
        })
    } else {
        None
    };

    Ok(InspectedEpub {
        sha256,
        partial_md5,
        title,
        authors: authors.join(", "),
        language,
        description,
        publisher,
        isbn,
        toc,
        spine,
        cover,
    })
}

/// Deterministic leaf-block extraction using html5ever (`scraper`) so backend block indices
/// align 100% with the browser `foliate-js` iframe DOM and tolerate EPUB 2 named entities (&nbsp;).
pub fn extract_blocks_from_html(html_str: &str) -> Vec<TranslatableBlock> {
    let document = Html::parse_document(html_str);
    let mut blocks = Vec::new();
    let mut next_index: i32 = 0;

    fn is_excluded_element(el: &ElementRef<'_>) -> bool {
        let tag = el.value().name();
        if matches!(tag, "script" | "style" | "svg" | "math" | "pre" | "noscript") {
            return true;
        }
        for (k, v) in el.value().attrs() {
            let k_lower = k.to_ascii_lowercase();
            if k_lower == "hidden" {
                let v_lower = v.trim().to_ascii_lowercase();
                if v_lower != "false" && v_lower != "until-found" {
                    return true;
                }
            }
            if k_lower == "role" {
                if v.split_whitespace().any(|t| t == "doc-pagebreak") {
                    return true;
                }
                if tag == "nav" && v.split_whitespace().any(|t| t == "doc-toc") {
                    return true;
                }
            }
            if k_lower == "epub:type" || k_lower.ends_with(":type") {
                if v.split_whitespace().any(|t| t == "pagebreak") {
                    return true;
                }
                if tag == "nav" && v.split_whitespace().any(|t| t == "toc") {
                    return true;
                }
            }
            if tag == "nav" && k_lower == "type" && v.split_whitespace().any(|t| t == "toc") {
                return true;
            }
        }
        false
    }

    fn is_candidate_tag(tag: &str) -> bool {
        matches!(
            tag,
            "p" | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "li"
                | "blockquote"
                | "figcaption"
                | "dt"
                | "dd"
                | "td"
                | "th"
        )
    }

    fn has_candidate_descendant(el: ElementRef<'_>) -> bool {
        for child in el.children() {
            if let Some(child_el) = ElementRef::wrap(child) {
                if is_excluded_element(&child_el) {
                    continue;
                }
                if is_candidate_tag(child_el.value().name()) || has_candidate_descendant(child_el) {
                    return true;
                }
            }
        }
        false
    }

    fn collect_text(el: ElementRef<'_>, out: &mut String) {
        for child in el.children() {
            match child.value() {
                Node::Text(t) => out.push_str(t),
                Node::Element(_) => {
                    if let Some(child_el) = ElementRef::wrap(child) {
                        if !is_excluded_element(&child_el) {
                            collect_text(child_el, out);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn walk(el: ElementRef<'_>, blocks: &mut Vec<TranslatableBlock>, next_index: &mut i32) {
        if is_excluded_element(&el) {
            return;
        }
        let tag = el.value().name();
        if is_candidate_tag(tag) && !has_candidate_descendant(el) {
            let mut raw = String::new();
            collect_text(el, &mut raw);
            let normalized = normalize_whitespace(&raw);
            if !normalized.is_empty() && normalized.chars().any(|c| c.is_alphabetic()) {
                let hash = compute_sha256(normalized.as_bytes());
                blocks.push(TranslatableBlock {
                    block_index: *next_index,
                    source_hash: hash[..16].to_string(),
                    text: normalized,
                });
                *next_index += 1;
            }
            return;
        }
        for child in el.children() {
            if let Some(child_el) = ElementRef::wrap(child) {
                walk(child_el, blocks, next_index);
            }
        }
    }

    let root = document.root_element();
    walk(root, &mut blocks, &mut next_index);
    blocks
}

pub fn extract_chapter_blocks(
    epub_bytes: &[u8],
    spine_href: &str,
) -> EpubResult<Vec<TranslatableBlock>> {
    let mut archive = ZipArchive::new(Cursor::new(epub_bytes))?;
    let container_xml = read_zip_string(&mut archive, "META-INF/container.xml")?;
    let opf_path = parse_container_opf_path(&container_xml)?;
    let opf_dir = dir_prefix(&opf_path);
    let target_path = join_zip_path(&opf_dir, &normalize_rel_href(spine_href));
    let html_str = read_zip_string(&mut archive, &target_path)?;
    Ok(extract_blocks_from_html(&html_str))
}

/// Zero-cost local preflight inspection before launching whole-book translation.
pub fn preflight_translation(
    epub_bytes: &[u8],
    fallback_filename: &str,
    target_lang: &str,
) -> EpubResult<TranslationPreflight> {
    let inspected = inspect_epub(epub_bytes, fallback_filename)?;
    let mut archive = ZipArchive::new(Cursor::new(epub_bytes))?;
    let container_xml = read_zip_string(&mut archive, "META-INF/container.xml")?;
    let opf_path = parse_container_opf_path(&container_xml)?;
    let opf_dir = dir_prefix(&opf_path);
    let opf_xml = read_zip_string(&mut archive, &opf_path)?;

    // Collect EPUB 2 <guide> non-body hrefs
    let guide_skips = parse_opf_guide_skips(&opf_xml);

    let mut chapters = Vec::with_capacity(inspected.spine.len());
    let mut lang_sample = String::new();
    let mut translatable_chapters = 0usize;
    let mut skipped_chapters = 0usize;
    let mut total_blocks = 0usize;
    let mut translatable_chars = 0usize;

    for sp in &inspected.spine {
        let full_path = join_zip_path(&opf_dir, &sp.href);
        let html_str = read_zip_string(&mut archive, &full_path).unwrap_or_default();
        let blocks = extract_blocks_from_html(&html_str);
        let char_count: usize = blocks.iter().map(|b| b.text.chars().count()).sum();

        let skip_reason = detect_skip_reason(sp, &html_str, &guide_skips, blocks.len());
        let auto_skip = skip_reason.is_some();

        if auto_skip {
            skipped_chapters += 1;
        } else {
            translatable_chapters += 1;
            total_blocks += blocks.len();
            translatable_chars += char_count;

            if lang_sample.len() < 8000 {
                for b in &blocks {
                    if lang_sample.len() >= 8000 {
                        break;
                    }
                    lang_sample.push_str(&b.text);
                    lang_sample.push('\n');
                }
            }
        }

        let block_hashes: Vec<String> = blocks.iter().map(|b| b.source_hash.clone()).collect();
        chapters.push(PreflightChapter {
            spine_href: sp.href.clone(),
            title: sp.title.clone(),
            block_count: blocks.len(),
            char_count,
            auto_skip,
            skip_reason,
            block_hashes,
        });
    }

    let (detected_language, detected_language_label) = detect_body_language(&lang_sample, &inspected.language);
    let target_base = target_lang
        .split('-')
        .next()
        .unwrap_or("zh")
        .to_ascii_lowercase();
    let same_language = detected_language == target_base;

    // Conservative token estimation (input + system/glossary overhead + output)
    let base_tokens = (translatable_chars / 4).max(if total_blocks > 0 { 200 } else { 0 });
    let estimated_tokens_min = if same_language || total_blocks == 0 {
        0
    } else {
        (base_tokens as f64 * 2.3) as usize
    };
    let estimated_tokens_max = if same_language || total_blocks == 0 {
        0
    } else {
        (base_tokens as f64 * 3.4) as usize
    };

    Ok(TranslationPreflight {
        detected_language,
        detected_language_label,
        target_lang: target_lang.to_string(),
        same_language,
        total_chapters: chapters.len(),
        translatable_chapters,
        skipped_chapters,
        total_blocks,
        estimated_tokens_min,
        estimated_tokens_max,
        chapters,
    })
}

fn detect_body_language(sample: &str, opf_lang: &str) -> (String, String) {
    if let Some(info) = whatlang::detect(sample) {
        if info.is_reliable() || sample.chars().count() >= 60 {
            let code = match info.lang() {
                whatlang::Lang::Eng => ("en", "English (en)"),
                whatlang::Lang::Cmn => ("zh", "中文 (zh)"),
                whatlang::Lang::Jpn => ("ja", "日本語 (ja)"),
                whatlang::Lang::Kor => ("ko", "한국어 (ko)"),
                whatlang::Lang::Fra => ("fr", "Français (fr)"),
                whatlang::Lang::Deu => ("de", "Deutsch (de)"),
                whatlang::Lang::Spa => ("es", "Español (es)"),
                whatlang::Lang::Rus => ("ru", "Русский (ru)"),
                other => return (other.code().to_string(), format!("{} ({})", other.name(), other.code())),
            };
            return (code.0.to_string(), code.1.to_string());
        }
    }
    let fallback = opf_lang
        .split('-')
        .next()
        .unwrap_or("en")
        .trim()
        .to_ascii_lowercase();
    let code = if fallback.is_empty() { "en".to_string() } else { fallback };
    let label = match code.as_str() {
        "zh" => "中文 (zh)".to_string(),
        "en" => "English (en)".to_string(),
        other => other.to_string(),
    };
    (code, label)
}

fn detect_skip_reason(
    sp: &SpineItem,
    html_str: &str,
    guide_skips: &HashMap<String, String>,
    block_count: usize,
) -> Option<String> {
    if sp.properties.split_whitespace().any(|p| p == "nav") {
        return Some("导航目录页 (nav)".to_string());
    }
    if let Some(reason) = guide_skips.get(&sp.href) {
        return Some(reason.clone());
    }
    let lower_href = sp.href.to_ascii_lowercase();
    let lower_title = sp.title.to_ascii_lowercase();
    for (kw, label) in [
        ("cover", "封面页"),
        ("titlepage", "扉页"),
        ("copyright", "版权页"),
        ("colophon", "版权/版本页"),
        ("toc", "目录页"),
        ("index", "索引页"),
    ] {
        if lower_href.contains(kw) || lower_title == kw {
            return Some(label.to_string());
        }
    }
    // Check epub:type attribute in body/section
    let lower_html_head: String = html_str.chars().take(1200).collect::<String>().to_ascii_lowercase();
    for (etype, label) in [
        ("cover", "封面页 (epub:type)"),
        ("titlepage", "扉页 (epub:type)"),
        ("copyright-page", "版权页 (epub:type)"),
        ("toc", "目录页 (epub:type)"),
        ("colophon", "版本页 (epub:type)"),
        ("index", "索引页 (epub:type)"),
    ] {
        if lower_html_head.contains(&format!("epub:type=\"{etype}\""))
            || lower_html_head.contains(&format!("epub:type='{etype}'"))
        {
            return Some(label.to_string());
        }
    }
    if block_count == 0 {
        return Some("无正文文本（纯图片/空白页）".to_string());
    }
    None
}

fn parse_opf_guide_skips(opf_xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(opf_xml) else {
        return map;
    };
    let skip_types: HashSet<&str> = [
        "cover",
        "title-page",
        "copyright-page",
        "toc",
        "loi",
        "lot",
        "colophon",
        "index",
    ]
    .into_iter()
    .collect();
    if let Some(guide) = doc.descendants().find(|n| n.has_tag_name("guide")) {
        for r in guide
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("reference"))
        {
            if let (Some(t), Some(href)) = (r.attribute("type"), r.attribute("href")) {
                let tl = t.to_ascii_lowercase();
                if skip_types.contains(tl.as_str()) {
                    map.insert(normalize_rel_href(href), format!("非正文页 ({tl})"));
                }
            }
        }
    }
    map
}

fn parse_container_opf_path(container_xml: &str) -> EpubResult<String> {
    let doc = roxmltree::Document::parse(container_xml)
        .map_err(|e| EpubError::InvalidXml(format!("container.xml: {e}")))?;
    doc.descendants()
        .find(|n| n.has_tag_name("rootfile"))
        .and_then(|n| n.attribute("full-path"))
        .map(|s| s.trim().trim_start_matches('/').to_string())
        .ok_or_else(|| EpubError::MissingEntry("OPF rootfile in container.xml".to_string()))
}

fn parse_nav_toc(nav_html: &str, nav_dir: &str) -> Vec<TocItem> {
    let doc = Html::parse_document(nav_html);
    let nav_sel = Selector::parse("nav").unwrap();
    let ol_sel = Selector::parse("ol").unwrap();

    let toc_nav = doc
        .select(&nav_sel)
        .find(|n| {
            n.value().attrs().any(|(k, v)| {
                (k.ends_with("type") && v.split_whitespace().any(|t| t == "toc"))
                    || (k == "role" && v == "doc-toc")
            })
        })
        .or_else(|| doc.select(&nav_sel).next());

    let Some(nav_el) = toc_nav else {
        return Vec::new();
    };
    let Some(root_ol) = nav_el.select(&ol_sel).next() else {
        return Vec::new();
    };

    fn parse_ol(ol: ElementRef<'_>, nav_dir: &str) -> Vec<TocItem> {
        let mut items = Vec::new();
        for child in ol.children() {
            let Some(li) = ElementRef::wrap(child) else { continue };
            if li.value().name() != "li" {
                continue;
            }
            let mut label = String::new();
            let mut href = String::new();
            let mut children = Vec::new();

            for li_child in li.children() {
                let Some(el) = ElementRef::wrap(li_child) else { continue };
                match el.value().name() {
                    "a" => {
                        label = normalize_whitespace(&el.text().collect::<String>());
                        if let Some(h) = el.value().attr("href") {
                            href = join_rel_href(nav_dir, h);
                        }
                    }
                    "span" if label.is_empty() => {
                        label = normalize_whitespace(&el.text().collect::<String>());
                    }
                    "ol" => {
                        children = parse_ol(el, nav_dir);
                    }
                    _ => {}
                }
            }
            if !label.is_empty() {
                items.push(TocItem {
                    title: label,
                    href,
                    children,
                });
            }
        }
        items
    }

    parse_ol(root_ol, nav_dir)
}

fn parse_ncx_toc(ncx_xml: &str, ncx_dir: &str) -> Vec<TocItem> {
    let Ok(doc) = roxmltree::Document::parse(ncx_xml) else {
        return Vec::new();
    };
    let Some(nav_map) = doc.descendants().find(|n| n.has_tag_name("navMap")) else {
        return Vec::new();
    };

    fn parse_points(parent: roxmltree::Node<'_, '_>, ncx_dir: &str) -> Vec<TocItem> {
        let mut items = Vec::new();
        for pt in parent
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("navPoint"))
        {
            let title = pt
                .children()
                .find(|n| n.has_tag_name("navLabel"))
                .and_then(|nl| nl.children().find(|n| n.has_tag_name("text")))
                .and_then(|t| t.text())
                .map(normalize_whitespace)
                .unwrap_or_default();
            let href = pt
                .children()
                .find(|n| n.has_tag_name("content"))
                .and_then(|c| c.attribute("src"))
                .map(|s| join_rel_href(ncx_dir, s))
                .unwrap_or_default();
            let children = parse_points(pt, ncx_dir);
            if !title.is_empty() {
                items.push(TocItem {
                    title,
                    href,
                    children,
                });
            }
        }
        items
    }

    parse_points(nav_map, ncx_dir)
}

fn collect_toc_titles(items: &[TocItem], map: &mut HashMap<String, String>) {
    for item in items {
        let base = strip_fragment(&item.href);
        if !base.is_empty() && !map.contains_key(&base) {
            map.insert(base, item.title.clone());
        }
        collect_toc_titles(&item.children, map);
    }
}

fn read_zip_bytes(archive: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> EpubResult<Vec<u8>> {
    let mut entry = archive
        .by_name(path)
        .map_err(|_| EpubError::MissingEntry(path.to_string()))?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    Ok(buf)
}

fn read_zip_string(archive: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> EpubResult<String> {
    let bytes = read_zip_bytes(archive, path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn dir_prefix(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[..=idx].to_string(),
        None => String::new(),
    }
}

fn strip_fragment(href: &str) -> String {
    href.split('#').next().unwrap_or(href).to_string()
}

fn normalize_rel_href(raw: &str) -> String {
    let stripped = strip_fragment(raw);
    let decoded = percent_decode_str(stripped.trim()).decode_utf8_lossy();
    normalize_path_segments(&decoded)
}

fn join_rel_href(base_dir: &str, raw: &str) -> String {
    let (path_part, frag) = match raw.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (raw, None),
    };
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

fn join_zip_path(opf_dir: &str, rel_href: &str) -> String {
    let combined = if opf_dir.is_empty() {
        rel_href.to_string()
    } else {
        format!("{opf_dir}{rel_href}")
    };
    normalize_path_segments(&combined)
}

fn normalize_path_segments(path: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            s => stack.push(s),
        }
    }
    stack.join("/")
}

fn normalize_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_html_tags(s: &str) -> String {
    let frag = Html::parse_fragment(s);
    normalize_whitespace(&frag.root_element().text().collect::<String>())
}

fn looks_like_isbn(s: &str) -> bool {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x').collect();
    digits.len() == 10 || digits.len() == 13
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
            <ul>
              <li>First item</li>
              <li>Second item</li>
            </ul>
          </body>
        </html>"#;

        let blocks = extract_blocks_from_html(html);
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[0].block_index, 0);
        assert!(blocks[0].text.contains("Chapter 1"));
        assert_eq!(
            blocks[1].text,
            "Before dawn broke over Solis Basin, the wind carried a faint scent."
        );
        assert_eq!(
            blocks[2].text,
            "Nested paragraph inside blockquote only emits once."
        );
        assert_eq!(blocks[3].text, "First item");
        assert_eq!(blocks[4].text, "Second item");
        assert_eq!(blocks[0].source_hash.len(), 16);
    }

    #[test]
    fn excludes_epub3_pagebreak_markers_and_hidden_elements_from_blocks() {
        let html = r#"<?xml version="1.0" encoding="utf-8"?>
        <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
          <body>
            <section>
              <div><span epub:type="pagebreak" role="doc-pagebreak" id="page_1"><span id="p1" hidden="hidden">1</span><span aria-hidden="true" class="page-number">Page 1</span></span></div>
              <h1>Introduction</h1>
              <p>This truly makes a <span epub:type="pagebreak" role="doc-pagebreak" id="page_2"><span id="p2" hidden="hidden">2</span><span aria-hidden="true" class="page-number">Page 2</span></span>difference to daily life.</p>
              <p><span epub:type="pagebreak" id="page_51">Page 51</span>The unemployed welfare state</p>
              <p>Visible <span hidden>secret metadata</span>text remains clean.</p>
              <p><span role="doc-pagebreak">Page 52</span></p>
            </section>
          </body>
        </html>"#;

        let blocks = extract_blocks_from_html(html);
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].text, "Introduction");
        assert_eq!(
            blocks[1].text,
            "This truly makes a difference to daily life."
        );
        assert_eq!(blocks[2].text, "The unemployed welfare state");
        assert_eq!(blocks[3].text, "Visible text remains clean.");
    }
}
