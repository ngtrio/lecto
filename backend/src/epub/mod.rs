//! Pure read-only EPUB inspection, deterministic HTML5 TranslatableBlock extraction,
//! sanitized chapter streaming, and zero-cost translation preflight.

pub mod css;
pub mod render;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

pub use render::{is_safe_asset_mime, BookManifest, ChapterContent, ManifestSpineItem};

#[derive(Debug, thiserror::Error)]
pub enum EpubError {
    #[error("无效的 EPUB 压缩包: {0}")]
    InvalidZip(#[from] zip::result::ZipError),
    #[error("缺少必要 EPUB 文件: {0}")]
    MissingEntry(String),
    #[error("禁止访问的 EPUB 资源: {0}")]
    ForbiddenAsset(String),
    #[error("EPUB XML 解析失败: {0}")]
    InvalidXml(String),
    #[error("读取 EPUB 内容失败: {0}")]
    Io(#[from] std::io::Error),
}

pub type EpubResult<T> = Result<T, EpubError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TocItem {
    pub title: String,
    pub href: String,
    pub children: Vec<TocItem>,
}

#[derive(Debug, Clone)]
pub struct SpineItem {
    pub href: String,
    pub title: String,
    pub properties: String,
}

#[derive(Debug, Clone)]
pub struct CoverImage {
    pub bytes: Vec<u8>,
    pub ext: String,
}

#[derive(Debug, Clone)]
pub struct InspectedEpub {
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslatableBlock {
    pub block_index: i32,
    pub source_hash: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct PreflightChapter {
    pub spine_href: String,
    pub title: String,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    pub block_hashes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TranslationPreflight {
    pub detected_language: String,
    pub detected_language_label: String,
    pub same_language: bool,
    pub estimated_tokens: usize,
    pub chapters: Vec<PreflightChapter>,
}

pub fn compute_sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn normalize_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// CJK ideographs, kana and hangul (punctuation excluded).
pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF
    )
}

pub fn normalize_rel_href(raw: &str) -> String {
    let base = raw.split('#').next().unwrap_or(raw).trim();
    normalize_path_segments(&percent_decode_str(base).decode_utf8_lossy())
}

/// Reusable read-only EPUB archive handle (parses container.xml + OPF once).
pub struct EpubArchive<R: Read + Seek> {
    zip: ZipArchive<R>,
    opf_dir: String,
    opf_xml: String,
}

impl<'a> EpubArchive<Cursor<&'a [u8]>> {
    pub fn open(bytes: &'a [u8]) -> EpubResult<Self> {
        Self::from_reader(Cursor::new(bytes))
    }
}

impl EpubArchive<File> {
    pub fn open_file(path: &Path) -> EpubResult<Self> {
        Self::from_reader(File::open(path)?)
    }
}

impl<R: Read + Seek> EpubArchive<R> {
    fn from_reader(reader: R) -> EpubResult<Self> {
        let mut zip = ZipArchive::new(reader)?;
        let container_xml = read_zip_string(&mut zip, "META-INF/container.xml")?;
        let doc = roxmltree::Document::parse(&container_xml)
            .map_err(|e| EpubError::InvalidXml(format!("container.xml: {e}")))?;
        let opf_path = doc
            .descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .map(|s| s.trim().trim_start_matches('/').to_string())
            .ok_or_else(|| EpubError::MissingEntry("OPF rootfile in container.xml".into()))?;
        let opf_dir = dir_prefix(&opf_path);
        let opf_xml = read_zip_string(&mut zip, &opf_path)?;
        Ok(Self { zip, opf_dir, opf_xml })
    }

    fn read_entry(&mut self, opf_rel_href: &str) -> EpubResult<String> {
        read_zip_string(&mut self.zip, &join_zip_path(&self.opf_dir, opf_rel_href))
    }

    pub fn read_chapter_blocks(&mut self, spine_href: &str) -> EpubResult<Vec<TranslatableBlock>> {
        Ok(extract_blocks_from_html(&self.read_entry(&normalize_rel_href(spine_href))?))
    }

    pub fn read_manifest(&mut self) -> EpubResult<BookManifest> {
        let inspected = self.inspect("", false)?;
        let mut spine = Vec::with_capacity(inspected.spine.len());
        let mut total_weight = 0u64;
        for sp in inspected.spine {
            let full_path = join_zip_path(&self.opf_dir, &sp.href);
            let weight = self.zip.by_name(&full_path).map(|e| e.size().max(1)).unwrap_or(1);
            total_weight += weight;
            spine.push(ManifestSpineItem { href: sp.href, title: sp.title, weight });
        }
        let print_page_total = self
            .find_manifest_item(|item| has_token(item.attribute("properties").unwrap_or(""), "nav"))
            .and_then(|(nav_href, _)| self.read_entry(&nav_href).ok())
            .and_then(|nav_html| render::parse_nav_print_page_total(&nav_html));
        Ok(BookManifest { toc: inspected.toc, spine, total_weight, print_page_total })
    }

    pub fn read_chapter_content(&mut self, book_id: &str, raw_href: &str) -> EpubResult<ChapterContent> {
        let target_href = normalize_rel_href(raw_href);
        let spine = self.inspect("", false)?.spine;
        let section_index = spine
            .iter()
            .position(|sp| sp.href == target_href)
            .ok_or_else(|| EpubError::MissingEntry(format!("章节不存在: {target_href}")))?;
        let raw_html = self.read_entry(&target_href)?;
        let doc = Html::parse_document(&raw_html);
        let linked_css: Vec<String> = render::extract_linked_stylesheet_hrefs_from_doc(&doc, &target_href)
            .into_iter()
            .filter_map(|href| self.read_entry(&href).ok())
            .collect();
        Ok(ChapterContent {
            section_index,
            section_count: spine.len(),
            title: spine[section_index].title.clone(),
            prev_href: section_index.checked_sub(1).map(|i| spine[i].href.clone()),
            next_href: spine.get(section_index + 1).map(|s| s.href.clone()),
            body: render::sanitize_and_annotate_doc_with_css(&doc, raw_html.len(), &linked_css, book_id, &target_href),
            spine_href: target_href,
        })
    }

    pub fn read_asset(&mut self, raw_asset_path: &str) -> EpubResult<(Vec<u8>, String)> {
        let trimmed = raw_asset_path.trim().trim_start_matches('/');
        let norm = normalize_rel_href(trimmed);
        if norm.is_empty() || trimmed.contains(['\0', '\\']) || trimmed.split('/').any(|seg| seg == "..") {
            return Err(EpubError::ForbiddenAsset(raw_asset_path.into()));
        }

        let mime = self
            .find_manifest_item(|item| item.attribute("href").is_some_and(|h| normalize_rel_href(h) == norm))
            .map(|(_, media_type)| media_type)
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| mime_guess::from_path(&norm).first_or_octet_stream().essence_str().to_string());
        if !is_safe_asset_mime(&mime) {
            return Err(EpubError::ForbiddenAsset(format!("{norm} ({mime})")));
        }
        let bytes = read_zip_bytes(&mut self.zip, &join_zip_path(&self.opf_dir, &norm))?;
        Ok((bytes, mime))
    }

    /// First OPF manifest `<item>` matching `pred`, as (normalized href, media-type).
    fn find_manifest_item(&self, pred: impl Fn(roxmltree::Node<'_, '_>) -> bool) -> Option<(String, String)> {
        let doc = roxmltree::Document::parse(&self.opf_xml).ok()?;
        let item = doc
            .descendants()
            .find(|n| n.has_tag_name("manifest"))?
            .children()
            .find(|n| n.is_element() && n.has_tag_name("item") && pred(*n))?;
        Some((normalize_rel_href(item.attribute("href")?), item.attribute("media-type").unwrap_or("").into()))
    }

    pub fn inspect(&mut self, fallback_filename: &str, read_cover: bool) -> EpubResult<InspectedEpub> {
        let doc = roxmltree::Document::parse(&self.opf_xml)
            .map_err(|e| EpubError::InvalidXml(format!("OPF: {e}")))?;

        let (mut title, mut authors, mut language, mut description, mut publisher, mut isbn) =
            (String::new(), Vec::new(), String::new(), String::new(), String::new(), String::new());
        let mut meta_cover_id: Option<String> = None;

        if let Some(meta) = doc.descendants().find(|n| n.has_tag_name("metadata")) {
            for child in meta.children().filter(|n| n.is_element()) {
                let text = child.text().unwrap_or("").trim();
                match child.tag_name().name() {
                    "title" if title.is_empty() && !text.is_empty() => title = text.into(),
                    "creator" if !text.is_empty() => authors.push(text.to_string()),
                    "language" if language.is_empty() && !text.is_empty() => language = text.into(),
                    "description" if description.is_empty() && !text.is_empty() => description = strip_html_tags(text),
                    "publisher" if publisher.is_empty() && !text.is_empty() => publisher = text.into(),
                    "identifier" if isbn.is_empty() && !text.is_empty() => {
                        let is_isbn = child.attributes().any(|a| {
                            a.name().eq_ignore_ascii_case("scheme") && a.value().eq_ignore_ascii_case("isbn")
                        }) || text.to_ascii_lowercase().starts_with("urn:isbn:")
                            || looks_like_isbn(text);
                        if is_isbn {
                            isbn = text.trim_start_matches("urn:isbn:").trim_start_matches("URN:ISBN:").trim().into();
                        }
                    }
                    "meta" if child.attribute("name") == Some("cover") => {
                        meta_cover_id = child.attribute("content").map(str::to_string);
                    }
                    _ => {}
                }
            }
        }

        if title.is_empty() {
            title = fallback_filename.trim_end_matches(".epub").trim_end_matches(".EPUB").into();
            if title.is_empty() { title = "Untitled Book".into(); }
        }

        #[derive(Clone)]
        struct MItem { id: String, href: String, full_path: String, media_type: String, properties: String }
        let mut manifest = HashMap::new();
        let (mut nav_item, mut ncx_item, mut cover_item) = (None, None, None);

        if let Some(mnode) = doc.descendants().find(|n| n.has_tag_name("manifest")) {
            for item in mnode.children().filter(|n| n.is_element() && n.has_tag_name("item")) {
                let (Some(id), Some(raw_href)) = (item.attribute("id"), item.attribute("href")) else { continue };
                let href = normalize_rel_href(raw_href);
                let mi = MItem {
                    id: id.into(),
                    full_path: join_zip_path(&self.opf_dir, &href),
                    href,
                    media_type: item.attribute("media-type").unwrap_or("").to_string(),
                    properties: item.attribute("properties").unwrap_or("").to_string(),
                };
                if has_token(&mi.properties, "nav") { nav_item = Some(mi.clone()); }
                if mi.media_type == "application/x-dtbncx+xml" { ncx_item = Some(mi.clone()); }
                if has_token(&mi.properties, "cover-image") { cover_item = Some(mi.clone()); }
                manifest.insert(id.to_string(), mi);
            }
        }

        if cover_item.is_none() {
            cover_item = meta_cover_id
                .as_deref()
                .and_then(|cid| manifest.get(cid))
                .filter(|m| m.media_type.starts_with("image/"))
                .cloned()
                .or_else(|| {
                    manifest.values().find(|m| {
                        m.media_type.starts_with("image/")
                            && (m.id.to_ascii_lowercase().contains("cover") || m.href.to_ascii_lowercase().contains("cover"))
                    }).cloned()
                });
        }

        let mut toc = nav_item
            .as_ref()
            .and_then(|n| read_zip_string(&mut self.zip, &n.full_path).ok().map(|h| parse_nav_toc(&h, &dir_prefix(&n.href))))
            .unwrap_or_default();
        if toc.is_empty()
            && let Some(ncx) = &ncx_item
            && let Ok(xml) = read_zip_string(&mut self.zip, &ncx.full_path)
        {
            toc = parse_ncx_toc(&xml, &dir_prefix(&ncx.href));
        }

        let mut title_by_href = HashMap::new();
        collect_toc_titles(&toc, &mut title_by_href);

        let mut spine = Vec::new();
        if let Some(snode) = doc.descendants().find(|n| n.has_tag_name("spine")) {
            for (idx, itemref) in snode.children().filter(|n| n.is_element() && n.has_tag_name("itemref")).enumerate() {
                if let Some(mi) = itemref.attribute("idref").and_then(|id| manifest.get(id)) {
                    let ch_title = title_by_href.get(&mi.href).cloned().unwrap_or_else(|| format!("Section {}", idx + 1));
                    spine.push(SpineItem { href: mi.href.clone(), title: ch_title, properties: mi.properties.clone() });
                }
            }
        }
        if toc.is_empty() {
            toc = spine.iter().map(|s| TocItem { title: s.title.clone(), href: s.href.clone(), children: vec![] }).collect();
        }

        let cover = if read_cover {
            cover_item.and_then(|ci| {
                read_zip_bytes(&mut self.zip, &ci.full_path).ok().map(|bytes| {
                    let ext = match ci.media_type.as_str() {
                        "image/png" => "png",
                        "image/webp" => "webp",
                        "image/gif" => "gif",
                        "image/svg+xml" => "svg",
                        _ => "jpg",
                    };
                    CoverImage { bytes, ext: ext.into() }
                })
            })
        } else {
            None
        };

        Ok(InspectedEpub {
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

    pub fn preflight(&mut self, inspected: &InspectedEpub, target_lang: &str) -> TranslationPreflight {
        let guide_skips = parse_opf_guide_skips(&self.opf_xml);
        let mut chapters = Vec::with_capacity(inspected.spine.len());
        let mut lang_sample = String::new();
        let (mut total_blocks, mut translatable_chars) = (0, 0);

        for sp in &inspected.spine {
            let html_str = self.read_entry(&sp.href).unwrap_or_default();
            let blocks = extract_blocks_from_html(&html_str);
            let skip_reason = detect_skip_reason(sp, &html_str, &guide_skips, blocks.len());

            if skip_reason.is_none() {
                total_blocks += blocks.len();
                translatable_chars += blocks.iter().map(|b| b.text.chars().count()).sum::<usize>();
                for b in &blocks {
                    if lang_sample.len() >= 8000 { break; }
                    lang_sample.push_str(&b.text);
                    lang_sample.push('\n');
                }
            }

            chapters.push(PreflightChapter {
                spine_href: sp.href.clone(),
                title: sp.title.clone(),
                auto_skip: skip_reason.is_some(),
                skip_reason,
                block_hashes: blocks.into_iter().map(|b| b.source_hash).collect(),
            });
        }

        let (detected_language, detected_language_label) = detect_body_language(&lang_sample, &inspected.language);
        let target_base = target_lang.split('-').next().unwrap_or("zh").to_ascii_lowercase();
        let same_language = detected_language == target_base;
        // Midpoint of the 2.3x–3.4x prompt+completion overhead over ~4 chars per token.
        let estimated_tokens = if same_language || total_blocks == 0 {
            0
        } else {
            ((translatable_chars / 4).max(200) as f64 * 2.85) as usize
        };

        TranslationPreflight { detected_language, detected_language_label, same_language, estimated_tokens, chapters }
    }
}

fn has_token(value: &str, token: &str) -> bool {
    value.split_whitespace().any(|t| t == token)
}

/// True if a `type`/`*:type` (e.g. `epub:type`) attribute carries one of `types`,
/// or a `role` attribute carries one of `roles`.
pub(super) fn has_semantic(el: &ElementRef<'_>, types: &[&str], roles: &[&str]) -> bool {
    el.value().attrs().any(|(k, v)| {
        let k = k.to_ascii_lowercase();
        let wanted = if k == "role" {
            roles
        } else if k == "type" || k.ends_with(":type") {
            types
        } else {
            return false;
        };
        v.split_whitespace().any(|t| wanted.contains(&t))
    })
}

pub(super) fn is_pagebreak_element(el: &ElementRef<'_>) -> bool {
    has_semantic(el, &["pagebreak"], &["doc-pagebreak"])
}

pub(super) fn is_hidden_element(el: &ElementRef<'_>) -> bool {
    el.value().attrs().any(|(k, v)| {
        k.eq_ignore_ascii_case("hidden")
            && !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "until-found")
    })
}

/// Subtrees the renderer drops entirely (never shown to readers).
#[rustfmt::skip]
pub(super) fn is_dropped_subtree_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "style" | "noscript" | "template" | "head" | "link" | "meta" | "base"
            | "iframe" | "object" | "embed" | "applet" | "foreignobject"
            | "form" | "input" | "button" | "textarea" | "select" | "option"
    )
}

/// Subtrees that never contribute translatable blocks or block text.
pub(super) fn is_excluded_element(el: &ElementRef<'_>) -> bool {
    let tag = el.value().name();
    is_dropped_subtree_tag(tag)
        || matches!(tag, "svg" | "math" | "pre")
        || is_hidden_element(el)
        || is_pagebreak_element(el)
        || (tag == "nav" && has_semantic(el, &["toc"], &["doc-toc"]))
}

fn is_candidate_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote" | "figcaption" | "dt" | "dd" | "td" | "th"
    )
}

fn has_candidate_descendant(el: ElementRef<'_>) -> bool {
    el.children().filter_map(ElementRef::wrap).any(|c| {
        !is_excluded_element(&c) && (is_candidate_block_tag(c.value().name()) || has_candidate_descendant(c))
    })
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

/// The chapter subtree both extraction and rendering start from.
pub(super) fn chapter_root(doc: &Html) -> ElementRef<'_> {
    doc.select(&Selector::parse("body").unwrap()).next().unwrap_or_else(|| doc.root_element())
}

/// Single source of truth for leaf-block detection: translation (via `extract_blocks_from_html`)
/// and the reader's `data-lecto-block` annotation both consume this list, so indices always agree.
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
        for child in el.children().filter_map(ElementRef::wrap) {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

/// Deterministic leaf-block extraction using html5ever (`scraper`).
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
    sp: &SpineItem,
    html_str: &str,
    guide_skips: &HashMap<String, String>,
    block_count: usize,
) -> Option<String> {
    if has_token(&sp.properties, "nav") {
        return Some("导航目录页 (nav)".into());
    }
    if let Some(reason) = guide_skips.get(&sp.href) {
        return Some(reason.clone());
    }
    let (lh, lt) = (sp.href.to_ascii_lowercase(), sp.title.to_ascii_lowercase());
    for (kw, label) in [
        ("cover", "封面页"), ("titlepage", "扉页"), ("copyright", "版权页"),
        ("colophon", "版权/版本页"), ("toc", "目录页"), ("index", "索引页"),
    ] {
        if lh.contains(kw) || lt == kw { return Some(label.into()); }
    }
    let head: String = html_str.chars().take(1200).collect::<String>().to_ascii_lowercase();
    for (et, label) in [
        ("cover", "封面页 (epub:type)"), ("titlepage", "扉页 (epub:type)"),
        ("copyright-page", "版权页 (epub:type)"), ("toc", "目录页 (epub:type)"),
        ("colophon", "版本页 (epub:type)"), ("index", "索引页 (epub:type)"),
    ] {
        if head.contains(&format!("epub:type=\"{et}\"")) || head.contains(&format!("epub:type='{et}'")) {
            return Some(label.into());
        }
    }
    (block_count == 0).then(|| "无正文文本（纯图片/空白页）".into())
}

fn parse_opf_guide_skips(opf_xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(opf_xml) else { return map };
    let skip_types: HashSet<&str> = ["cover", "title-page", "copyright-page", "toc", "loi", "lot", "colophon", "index"].into();
    if let Some(guide) = doc.descendants().find(|n| n.has_tag_name("guide")) {
        for r in guide.children().filter(|n| n.is_element() && n.has_tag_name("reference")) {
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

fn parse_nav_toc(nav_html: &str, nav_dir: &str) -> Vec<TocItem> {
    let doc = Html::parse_document(nav_html);
    let nav_sel = Selector::parse("nav").unwrap();
    let ol_sel = Selector::parse("ol").unwrap();
    let Some(root_ol) = doc
        .select(&nav_sel)
        .find(|n| has_semantic(n, &["toc"], &["doc-toc"]))
        .or_else(|| doc.select(&nav_sel).next())
        .and_then(|nav| nav.select(&ol_sel).next())
    else {
        return Vec::new();
    };

    fn parse_ol(ol: ElementRef<'_>, nav_dir: &str) -> Vec<TocItem> {
        let mut items = Vec::new();
        for li in ol.children().filter_map(ElementRef::wrap).filter(|e| e.value().name() == "li") {
            let (mut label, mut href, mut children) = (String::new(), String::new(), Vec::new());
            for el in li.children().filter_map(ElementRef::wrap) {
                match el.value().name() {
                    "a" => {
                        label = normalize_whitespace(&el.text().collect::<String>());
                        if let Some(h) = el.value().attr("href") { href = join_rel_href(nav_dir, h); }
                    }
                    "span" if label.is_empty() => label = normalize_whitespace(&el.text().collect::<String>()),
                    "ol" => children = parse_ol(el, nav_dir),
                    _ => {}
                }
            }
            if !label.is_empty() { items.push(TocItem { title: label, href, children }); }
        }
        items
    }
    parse_ol(root_ol, nav_dir)
}

fn parse_ncx_toc(ncx_xml: &str, ncx_dir: &str) -> Vec<TocItem> {
    let Ok(doc) = roxmltree::Document::parse(ncx_xml) else { return Vec::new() };
    let Some(nav_map) = doc.descendants().find(|n| n.has_tag_name("navMap")) else { return Vec::new() };

    fn parse_points(parent: roxmltree::Node<'_, '_>, ncx_dir: &str) -> Vec<TocItem> {
        parent
            .children()
            .filter(|n| n.is_element() && n.has_tag_name("navPoint"))
            .filter_map(|pt| {
                let title = pt
                    .children().find(|n| n.has_tag_name("navLabel"))
                    .and_then(|nl| nl.children().find(|n| n.has_tag_name("text")))
                    .and_then(|t| t.text())
                    .map(normalize_whitespace)
                    .unwrap_or_default();
                let href = pt
                    .children().find(|n| n.has_tag_name("content"))
                    .and_then(|c| c.attribute("src"))
                    .map(|s| join_rel_href(ncx_dir, s))
                    .unwrap_or_default();
                let children = parse_points(pt, ncx_dir);
                (!title.is_empty()).then_some(TocItem { title, href, children })
            })
            .collect()
    }
    parse_points(nav_map, ncx_dir)
}

fn collect_toc_titles(items: &[TocItem], map: &mut HashMap<String, String>) {
    for item in items {
        let base = item.href.split('#').next().unwrap_or(&item.href).to_string();
        if !base.is_empty() { map.entry(base).or_insert_with(|| item.title.clone()); }
        collect_toc_titles(&item.children, map);
    }
}

fn read_zip_bytes<R: Read + Seek>(archive: &mut ZipArchive<R>, path: &str) -> EpubResult<Vec<u8>> {
    let mut entry = archive.by_name(path).map_err(|_| EpubError::MissingEntry(path.into()))?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    Ok(buf)
}

fn read_zip_string<R: Read + Seek>(archive: &mut ZipArchive<R>, path: &str) -> EpubResult<String> {
    Ok(String::from_utf8_lossy(&read_zip_bytes(archive, path)?).into_owned())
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

fn join_zip_path(opf_dir: &str, rel_href: &str) -> String {
    normalize_path_segments(&format!("{opf_dir}{rel_href}"))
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

fn looks_like_isbn(s: &str) -> bool {
    let n = s.chars().filter(|c| c.is_ascii_digit() || matches!(c, 'X' | 'x')).count();
    n == 10 || n == 13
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
}
