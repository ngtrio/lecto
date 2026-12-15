//! Pure read-only EPUB inspection, deterministic HTML5 TranslatableBlock extraction,
//! and zero-cost translation preflight (whatlang language detection + epub:type skip analysis).

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TocItem {
    pub title: String,
    pub href: String,
    #[serde(default)]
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
    pub sha256: String,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreflightChapter {
    pub spine_href: String,
    pub title: String,
    pub block_count: usize,
    pub char_count: usize,
    pub auto_skip: bool,
    pub skip_reason: Option<String>,
    #[serde(skip)]
    pub block_hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

pub fn compute_sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn normalize_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn normalize_rel_href(raw: &str) -> String {
    let base = raw.split('#').next().unwrap_or(raw).trim();
    normalize_path_segments(&percent_decode_str(base).decode_utf8_lossy())
}

/// Reusable read-only EPUB archive handle (parses container.xml + OPF once).
pub struct EpubArchive<'a> {
    bytes: &'a [u8],
    zip: ZipArchive<Cursor<&'a [u8]>>,
    opf_dir: String,
    opf_xml: String,
}

impl<'a> EpubArchive<'a> {
    pub fn open(bytes: &'a [u8]) -> EpubResult<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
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
        Ok(Self { bytes, zip, opf_dir, opf_xml })
    }

    pub fn read_chapter_blocks(&mut self, spine_href: &str) -> EpubResult<Vec<TranslatableBlock>> {
        let path = join_zip_path(&self.opf_dir, &normalize_rel_href(spine_href));
        let html = read_zip_string(&mut self.zip, &path)?;
        Ok(extract_blocks_from_html(&html))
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
                let media_type = item.attribute("media-type").unwrap_or("").to_string();
                let properties = item.attribute("properties").unwrap_or("").to_string();
                let href = normalize_rel_href(raw_href);
                let mi = MItem {
                    id: id.into(),
                    full_path: join_zip_path(&self.opf_dir, &href),
                    href,
                    media_type,
                    properties,
                };
                if mi.properties.split_whitespace().any(|p| p == "nav") { nav_item = Some(mi.clone()); }
                if mi.media_type == "application/x-dtbncx+xml" { ncx_item = Some(mi.clone()); }
                if mi.properties.split_whitespace().any(|p| p == "cover-image") { cover_item = Some(mi.clone()); }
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
        if toc.is_empty() {
            if let Some(ncx) = &ncx_item {
                if let Ok(xml) = read_zip_string(&mut self.zip, &ncx.full_path) {
                    toc = parse_ncx_toc(&xml, &dir_prefix(&ncx.href));
                }
            }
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
            sha256: compute_sha256(self.bytes),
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
        let (mut translatable_chapters, mut skipped_chapters, mut total_blocks, mut translatable_chars) = (0, 0, 0, 0);

        for sp in &inspected.spine {
            let full_path = join_zip_path(&self.opf_dir, &sp.href);
            let html_str = read_zip_string(&mut self.zip, &full_path).unwrap_or_default();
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
                for b in &blocks {
                    if lang_sample.len() >= 8000 { break; }
                    lang_sample.push_str(&b.text);
                    lang_sample.push('\n');
                }
            }

            chapters.push(PreflightChapter {
                spine_href: sp.href.clone(),
                title: sp.title.clone(),
                block_count: blocks.len(),
                char_count,
                auto_skip,
                skip_reason,
                block_hashes: blocks.into_iter().map(|b| b.source_hash).collect(),
            });
        }

        let (detected_language, detected_language_label) = detect_body_language(&lang_sample, &inspected.language);
        let target_base = target_lang.split('-').next().unwrap_or("zh").to_ascii_lowercase();
        let same_language = detected_language == target_base;
        let base_tokens = (translatable_chars / 4).max(if total_blocks > 0 { 200 } else { 0 });
        let (min_tok, max_tok) = if same_language || total_blocks == 0 {
            (0, 0)
        } else {
            ((base_tokens as f64 * 2.3) as usize, (base_tokens as f64 * 3.4) as usize)
        };

        TranslationPreflight {
            detected_language,
            detected_language_label,
            target_lang: target_lang.into(),
            same_language,
            total_chapters: chapters.len(),
            translatable_chapters,
            skipped_chapters,
            total_blocks,
            estimated_tokens_min: min_tok,
            estimated_tokens_max: max_tok,
            chapters,
        }
    }
}

pub fn inspect_and_preflight(
    epub_bytes: &[u8],
    fallback_filename: &str,
    target_lang: &str,
) -> EpubResult<(InspectedEpub, TranslationPreflight)> {
    let mut ar = EpubArchive::open(epub_bytes)?;
    let inspected = ar.inspect(fallback_filename, true)?;
    let preflight = ar.preflight(&inspected, target_lang);
    Ok((inspected, preflight))
}

pub fn preflight_translation(
    epub_bytes: &[u8],
    fallback_filename: &str,
    target_lang: &str,
) -> EpubResult<TranslationPreflight> {
    let mut ar = EpubArchive::open(epub_bytes)?;
    let inspected = ar.inspect(fallback_filename, false)?;
    Ok(ar.preflight(&inspected, target_lang))
}

pub fn extract_chapter_blocks(epub_bytes: &[u8], spine_href: &str) -> EpubResult<Vec<TranslatableBlock>> {
    EpubArchive::open(epub_bytes)?.read_chapter_blocks(spine_href)
}

/// Deterministic leaf-block extraction using html5ever (`scraper`) — golden-test parity with browser.
pub fn extract_blocks_from_html(html_str: &str) -> Vec<TranslatableBlock> {
    let document = Html::parse_document(html_str);
    let mut blocks = Vec::new();
    let mut next_index = 0i32;

    fn is_excluded(el: &ElementRef<'_>) -> bool {
        let tag = el.value().name();
        if matches!(tag, "script" | "style" | "svg" | "math" | "pre" | "noscript") {
            return true;
        }
        el.value().attrs().any(|(k, v)| {
            let kl = k.to_ascii_lowercase();
            let has = |tok: &str| v.split_whitespace().any(|t| t == tok);
            (kl == "hidden" && !matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "until-found"))
                || (kl == "role" && (has("doc-pagebreak") || (tag == "nav" && has("doc-toc"))))
                || ((kl == "epub:type" || kl.ends_with(":type")) && (has("pagebreak") || (tag == "nav" && has("toc"))))
                || (tag == "nav" && kl == "type" && has("toc"))
        })
    }

    fn is_candidate(tag: &str) -> bool {
        matches!(tag, "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote" | "figcaption" | "dt" | "dd" | "td" | "th")
    }

    fn has_candidate_descendant(el: ElementRef<'_>) -> bool {
        el.children().filter_map(ElementRef::wrap).any(|c| {
            !is_excluded(&c) && (is_candidate(c.value().name()) || has_candidate_descendant(c))
        })
    }

    fn collect_text(el: ElementRef<'_>, out: &mut String) {
        for child in el.children() {
            match child.value() {
                Node::Text(t) => out.push_str(t),
                Node::Element(_) => {
                    if let Some(ce) = ElementRef::wrap(child).filter(|c| !is_excluded(c)) {
                        collect_text(ce, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn walk(el: ElementRef<'_>, blocks: &mut Vec<TranslatableBlock>, next_index: &mut i32) {
        if is_excluded(&el) { return; }
        if is_candidate(el.value().name()) && !has_candidate_descendant(el) {
            let mut raw = String::new();
            collect_text(el, &mut raw);
            let text = normalize_whitespace(&raw);
            if !text.is_empty() && text.chars().any(char::is_alphabetic) {
                let source_hash = compute_sha256(text.as_bytes())[..16].to_string();
                blocks.push(TranslatableBlock { block_index: *next_index, source_hash, text });
                *next_index += 1;
            }
            return;
        }
        for child in el.children().filter_map(ElementRef::wrap) {
            walk(child, blocks, next_index);
        }
    }

    walk(document.root_element(), &mut blocks, &mut next_index);
    blocks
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
    if sp.properties.split_whitespace().any(|p| p == "nav") {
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
        .find(|n| {
            n.value().attrs().any(|(k, v)| {
                (k.ends_with("type") && v.split_whitespace().any(|t| t == "toc"))
                    || (k == "role" && v == "doc-toc")
            })
        })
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

fn read_zip_bytes(archive: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> EpubResult<Vec<u8>> {
    let mut entry = archive.by_name(path).map_err(|_| EpubError::MissingEntry(path.into()))?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    Ok(buf)
}

fn read_zip_string(archive: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> EpubResult<String> {
    Ok(String::from_utf8_lossy(&read_zip_bytes(archive, path)?).into_owned())
}

fn dir_prefix(path: &str) -> String {
    path.rfind('/').map_or_else(String::new, |i| path[..=i].into())
}

fn join_rel_href(base_dir: &str, raw: &str) -> String {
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
    normalize_path_segments(&if opf_dir.is_empty() { rel_href.into() } else { format!("{opf_dir}{rel_href}") })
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
        assert_eq!(blocks[1].text, "This truly makes a difference to daily life.");
        assert_eq!(blocks[2].text, "The unemployed welfare state");
        assert_eq!(blocks[3].text, "Visible text remains clean.");
    }
}
