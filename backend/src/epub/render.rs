//! Single-pass chapter HTML sanitization, asset URL rewriting, bilingual block
//! wrapping, footnote extraction, and manifest/asset types.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use scraper::{ElementRef, Html, Node};
use serde::Serialize;

use super::{
    chapter_root, collect_blocks, dir_prefix, escape_xml_into, has_semantic, is_cjk,
    is_dropped_subtree_tag, is_hidden_element, is_pagebreak_element, join_rel_href,
    normalize_rel_href, normalize_whitespace, TranslatableBlock,
};
use crate::storage::StoredBlock;

const ASSET_ENC: &AsciiSet = &CONTROLS
    .add(b' ').add(b'"').add(b'#').add(b'%').add(b'<').add(b'>').add(b'?').add(b'`').add(b'{').add(b'}');

const SAFE_APP_FONT_MIMES: &[&str] = &[
    "application/font-woff", "application/font-woff2", "application/font-sfnt",
    "application/vnd.ms-fontobject", "application/x-font-ttf", "application/x-font-opentype", "application/x-font-woff",
];
const HTML_TAGS: &[&str] = &[
    "div", "section", "article", "aside", "header", "footer", "main", "nav", "figure", "figcaption",
    "h1", "h2", "h3", "h4", "h5", "h6", "p", "blockquote", "pre", "hr", "ul", "ol", "li", "dl", "dt", "dd",
    "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption", "colgroup", "col", "details", "summary",
    "a", "span", "em", "strong", "b", "i", "u", "s", "del", "ins", "mark", "small", "sub", "sup",
    "code", "kbd", "samp", "var", "abbr", "cite", "q", "dfn", "time", "br", "wbr", "ruby", "rt", "rp",
    "bdi", "bdo", "img", "picture", "source",
];
const SVG_TAGS: &[&str] = &[
    "svg", "g", "path", "rect", "circle", "ellipse", "line", "polyline", "polygon",
    "text", "tspan", "defs", "clippath", "lineargradient", "radialgradient", "stop", "image", "use", "title", "desc",
];
const MATHML_TAGS: &[&str] = &[
    "math", "mrow", "mi", "mn", "mo", "mtext", "mspace", "ms", "mfrac", "msqrt", "mroot", "msup", "msub",
    "msubsup", "munder", "mover", "munderover", "mmultiscripts", "mprescripts", "none", "mtable", "mtr",
    "mtd", "mstyle", "mpadded", "mphantom", "menclose", "mfenced", "semantics",
];
const HTML_ATTRS: &[&str] = &["id", "lang", "dir", "title", "alt", "colspan", "rowspan", "start", "reversed", "scope"];
const SVG_ATTRS: &[&str] = &[
    "id", "width", "height", "d", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r", "rx", "ry", "points",
    "fill", "stroke", "stroke-width", "stroke-linecap", "stroke-linejoin", "transform", "opacity",
    "fill-opacity", "stroke-opacity", "offset", "stop-color", "stop-opacity", "clip-path", "fill-rule", "text-anchor",
];
const MATHML_ATTRS: &[&str] = &[
    "display", "mathvariant", "mathsize", "stretchy", "symmetric", "maxsize", "minsize", "largeop",
    "movablelimits", "accent", "accentunder", "lspace", "rspace", "linethickness", "numalign", "denomalign",
    "bevelled", "open", "close", "separators", "columnalign", "rowalign", "columnlines", "rowlines",
    "frame", "rowspan", "columnspan", "width", "height", "depth", "notation", "dir", "id",
];

#[derive(Debug, Clone, Serialize)]
pub struct ManifestSpineItem {
    pub href: String,
    pub title: String,
    pub weight: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookManifest {
    pub toc: Vec<super::TocItem>,
    pub spine: Vec<ManifestSpineItem>,
    pub total_weight: u64,
    pub print_page_total: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChapterBlockMeta {
    pub block_index: i32,
    pub unit_count: usize,
}

/// Sanitized bilingual chapter body with block annotations and reading-length statistics.
#[derive(Debug, Clone, Serialize)]
pub struct RenderedChapter {
    pub html: String,
    pub blocks: Vec<ChapterBlockMeta>,
    pub translated_count: usize,
    pub footnotes: HashMap<String, String>,
    pub total_units: usize,
    pub unit: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChapterContent {
    pub spine_href: String,
    pub section_index: usize,
    pub section_count: usize,
    pub title: String,
    pub prev_href: Option<String>,
    pub next_href: Option<String>,
    #[serde(flatten)]
    pub body: RenderedChapter,
}

/// Allowed static asset MIME types served via `/api/v1/books/{id}/assets/*path` (blocks HTML/XHTML/JS/CSS).
pub(super) fn is_safe_asset_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    ["image/", "font/", "audio/", "video/"].iter().any(|p| base.starts_with(p))
        || SAFE_APP_FONT_MIMES.contains(&base.as_str())
}

pub(super) fn normalize_print_page_label(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = ["page", "Page", "PAGE", "p.", "P.", "p ", "P "]
        .iter().find_map(|p| s.strip_prefix(p)).unwrap_or(s).trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn count_readable_units(texts: &[&str]) -> (usize, &'static str, Vec<usize>) {
    let counts: Vec<(usize, usize)> = texts.iter().map(|t| {
        let (mut cjk, mut words, mut in_word) = (0usize, 0usize, false);
        for c in t.chars() {
            if is_cjk(c) { cjk += 1; in_word = false; }
            else {
                let w = c.is_alphanumeric() || matches!(c, '\'' | '\u{2019}' | '-');
                if w && !in_word { words += 1; }
                in_word = w;
            }
        }
        (cjk, words)
    }).collect();
    let (cjk_tot, word_tot): (usize, usize) = counts.iter().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let prefer_cjk = cjk_tot >= word_tot && cjk_tot > 0;
    let per_block: Vec<usize> = counts.iter().map(|&(c, w)| if prefer_cjk { c + w } else { w + c / 2 }).collect();
    (per_block.iter().sum(), if prefer_cjk { "字" } else { "词" }, per_block)
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ForeignNs { Html, Svg, MathMl }

#[derive(Default)]
struct SanitizeCtx<'a, 'doc> {
    book_id: &'a str,
    chapter_href: &'a str,
    chapter_dir: String,
    footnote_ids: HashSet<String>,
    pending_blocks: &'a [(ElementRef<'doc>, TranslatableBlock)],
    translations: HashMap<i32, (&'a str, &'a str)>,
    translated_count: usize,
}

impl<'a, 'doc> SanitizeCtx<'a, 'doc> {
    fn take_block(&mut self, el: ElementRef<'doc>) -> Option<&'a TranslatableBlock> {
        let ((block_el, block), rest) = self.pending_blocks.split_first()?;
        (*block_el == el).then(|| { self.pending_blocks = rest; block })
    }
}

/// Sanitize chapter XHTML with strict allowlist, rewrite asset/internal links, extract footnotes,
/// and emit bilingual wrappers (`data-lecto-block` on `.lecto-orig`) with optional pre-filled translations.
pub fn render_chapter(html_str: &str, book_id: &str, chapter_href: &str, stored_blocks: Option<&[StoredBlock]>) -> RenderedChapter {
    let doc = Html::parse_document(html_str);
    let chapter_norm = normalize_rel_href(chapter_href);
    let chapter_dir = dir_prefix(&chapter_norm);
    let root = chapter_root(&doc);
    let blocks = collect_blocks(root);

    // Pass 1: discover footnote/endnote elements with IDs so `<a href="#fn1">` gets `data-lecto-noteref`.
    let (mut footnote_ids, mut footnote_els) = (HashSet::new(), Vec::new());
    collect_footnotes(root, &mut footnote_ids, &mut footnote_els);
    let mut footnotes = HashMap::new();
    for (fid, el) in footnote_els {
        let mut buf = String::new();
        let mut fn_ctx = SanitizeCtx { book_id, chapter_href: &chapter_norm, chapter_dir: chapter_dir.clone(), ..Default::default() };
        serialize_children(el, &mut fn_ctx, &mut buf, ForeignNs::Html);
        if !buf.trim().is_empty() { footnotes.insert(fid, buf.trim().into()); }
    }

    // Pass 2: serialize chapter body with strict allowlist + single-pass bilingual wrappers.
    let translations = stored_blocks.unwrap_or_default().iter()
        .filter_map(|b| (!b.t.trim().is_empty()).then_some((b.i, (b.h.as_str(), b.t.trim()))))
        .collect();
    let mut ctx = SanitizeCtx {
        book_id, chapter_href: &chapter_norm, chapter_dir, footnote_ids,
        pending_blocks: &blocks, translations, translated_count: 0,
    };
    let mut html = String::with_capacity(html_str.len());
    serialize_children(root, &mut ctx, &mut html, ForeignNs::Html);
    debug_assert!(ctx.pending_blocks.is_empty(), "serializer skipped a translatable block");

    let texts: Vec<&str> = blocks.iter().map(|(_, b)| b.text.as_str()).collect();
    let (total_units, unit, per_block) = count_readable_units(&texts);
    let blocks = blocks.iter().zip(per_block)
        .map(|((_, b), unit_count)| ChapterBlockMeta { block_index: b.block_index, unit_count })
        .collect();
    RenderedChapter { html, blocks, translated_count: ctx.translated_count, footnotes, total_units, unit }
}

/// Sanitize and wrap a chapter with empty translation slots (used by golden fixture tests).
pub fn sanitize_and_annotate_chapter(html_str: &str, book_id: &str, chapter_href: &str) -> RenderedChapter {
    render_chapter(html_str, book_id, chapter_href, None)
}

fn is_footnote_el(el: &ElementRef<'_>) -> bool {
    has_semantic(el, &["footnote", "endnote", "rearnote", "note"], &["doc-footnote", "doc-endnote"])
}

fn collect_footnotes<'a>(el: ElementRef<'a>, ids: &mut HashSet<String>, out: &mut Vec<(String, ElementRef<'a>)>) {
    if is_footnote_el(&el) && let Some(id) = el.value().attr("id").map(str::trim).filter(|s| !s.is_empty()) {
        if ids.insert(id.into()) { out.push((id.into(), el)); }
        return;
    }
    for child in el.children().filter_map(ElementRef::wrap) { collect_footnotes(child, ids, out); }
}

fn extract_safe_align(el: &ElementRef<'_>) -> Option<&'static str> {
    let parse = |v: &str| match v.split('!').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "center" => Some("center"),
        "right" | "end" => Some("right"),
        _ => None,
    };
    el.value().attr("align").and_then(parse).or_else(|| {
        el.value().attr("style")?.split(';').find_map(|d| {
            let (k, v) = d.split_once(':')?;
            k.trim().eq_ignore_ascii_case("text-align").then(|| parse(v)).flatten()
        })
    })
}

fn rewrite_image_src(raw: &str, ctx: &SanitizeCtx<'_, '_>) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() { return None; }
    let l = t.to_ascii_lowercase();
    if l.starts_with("data:image/") { return (!l.starts_with("data:image/svg")).then(|| t.into()); }
    if l.starts_with("http://") || l.starts_with("https://") { return Some(t.into()); }
    if l.starts_with("javascript:") || l.starts_with("vbscript:") || l.starts_with("data:") { return None; }
    let resolved = join_rel_href(&ctx.chapter_dir, t);
    let clean = resolved.split('#').next().unwrap_or(&resolved);
    if clean.is_empty() { return None; }
    let enc = clean.split('/').filter(|s| !s.is_empty())
        .map(|seg| utf8_percent_encode(seg, ASSET_ENC).to_string())
        .collect::<Vec<_>>().join("/");
    Some(format!("/api/v1/books/{}/assets/{enc}", ctx.book_id))
}

fn serialize_children<'doc>(parent: ElementRef<'doc>, ctx: &mut SanitizeCtx<'_, 'doc>, out: &mut String, ns: ForeignNs) {
    for child in parent.children() {
        match child.value() {
            Node::Text(t) => escape_xml_into(t, out),
            Node::Element(_) => if let Some(el) = ElementRef::wrap(child) { serialize_element(el, ctx, out, ns); },
            _ => {}
        }
    }
}

fn write_open_tag(el: &ElementRef<'_>, emit: &str, tag: &str, ns: ForeignNs, ctx: &SanitizeCtx<'_, '_>, out: &mut String) {
    let _ = write!(out, "<{emit}");
    if is_footnote_el(el) { write_attr("data-lecto-footnote", "1", out); }
    if ns == ForeignNs::Html && let Some(a) = extract_safe_align(el) { write_attr("data-lecto-align", a, out); }
    serialize_attributes(el, tag, ns, ctx, out);
}

fn write_tr_div(idx: i32, tag: &str, has_tr: &str, tr_text: Option<&str>, out: &mut String) {
    let _ = write!(out, r#"<div class="lecto-tr" data-lecto-tr="1" data-block-index="{idx}" data-lecto-tag="{tag}" data-has-text="{has_tr}">"#);
    if let Some(t) = tr_text { escape_xml_into(t, out); }
    out.push_str("</div>");
}

fn serialize_element<'doc>(el: ElementRef<'doc>, ctx: &mut SanitizeCtx<'_, 'doc>, out: &mut String, ns: ForeignNs) {
    let tag = el.value().name().to_ascii_lowercase();
    if is_dropped_subtree_tag(&tag) || is_hidden_element(&el) { return; }
    if is_pagebreak_element(&el) {
        let raw = el.value().attr("title").or_else(|| el.value().attr("aria-label"))
            .map(str::to_string).unwrap_or_else(|| normalize_whitespace(&el.text().collect::<String>()));
        let label = normalize_print_page_label(&raw).unwrap_or_default();
        let id = el.value().attr("id").map(str::trim).filter(|s| !s.is_empty());
        if !label.is_empty() || id.is_some() {
            out.push_str("<span");
            write_attr("data-lecto-pagebreak", &label, out);
            if let Some(v) = id { write_attr("id", v, out); }
            out.push_str("></span>");
        }
        return;
    }
    if ns == ForeignNs::MathMl && matches!(tag.as_str(), "annotation" | "annotation-xml") { return; }

    let next_ns = match ns {
        ForeignNs::Html if tag == "svg" => ForeignNs::Svg,
        ForeignNs::Html if tag == "math" => ForeignNs::MathMl,
        other => other,
    };
    let allowed = match next_ns {
        ForeignNs::Html => HTML_TAGS.contains(&tag.as_str()),
        ForeignNs::Svg => SVG_TAGS.contains(&tag.as_str()),
        ForeignNs::MathMl => MATHML_TAGS.contains(&tag.as_str()),
    };
    let block = ctx.take_block(el);
    if !allowed { serialize_children(el, ctx, out, ns); return; }

    if let Some(b) = block {
        let tr = ctx.translations.get(&b.block_index).filter(|(h, _)| *h == b.source_hash).map(|(_, t)| *t);
        let has_tr = if tr.is_some() { ctx.translated_count += 1; "1" } else { "0" };
        let (i, h) = (b.block_index, b.source_hash.as_str());
        let (is_cell, is_child) = (matches!(tag.as_str(), "td" | "th"), matches!(tag.as_str(), "li" | "dt" | "dd" | "figcaption"));
        if is_cell || is_child {
            write_open_tag(&el, &tag, &tag, next_ns, ctx, out);
            if is_cell {
                let _ = write!(out, r#" data-lecto-mount="cell" data-lecto-has-tr="{has_tr}">"#);
            } else {
                let _ = write!(out, r#"><div class="lecto-child-pair" data-lecto-pair="{i}" data-lecto-has-tr="{has_tr}">"#);
            }
            let _ = write!(out, r#"<div class="lecto-orig" data-lecto-block="{i}" data-lecto-hash="{h}" data-lecto-tag="{tag}">"#);
            serialize_children(el, ctx, out, next_ns);
            out.push_str("</div>");
            write_tr_div(i, &tag, has_tr, tr, out);
            if is_child { out.push_str("</div>"); }
            let _ = write!(out, "</{tag}>");
        } else {
            let _ = write!(out, r#"<div class="lecto-pair" data-lecto-pair="{i}" data-lecto-tag="{tag}" data-lecto-has-tr="{has_tr}">"#);
            let _ = write!(out, r#"<div class="lecto-orig" data-lecto-block="{i}" data-lecto-hash="{h}" data-lecto-tag="{tag}">"#);
            write_open_tag(&el, &tag, &tag, next_ns, ctx, out);
            out.push('>');
            serialize_children(el, ctx, out, next_ns);
            let _ = write!(out, "</{tag}></div>");
            write_tr_div(i, &tag, has_tr, tr, out);
            out.push_str("</div>");
        }
        return;
    }

    let emit = match (next_ns, tag.as_str()) {
        (ForeignNs::Svg, "clippath") => "clipPath",
        (ForeignNs::Svg, "lineargradient") => "linearGradient",
        (ForeignNs::Svg, "radialgradient") => "radialGradient",
        _ => tag.as_str(),
    };
    write_open_tag(&el, emit, &tag, next_ns, ctx, out);
    out.push('>');
    if next_ns == ForeignNs::Html && matches!(tag.as_str(), "br" | "hr" | "img" | "source" | "col" | "wbr") { return; }
    serialize_children(el, ctx, out, next_ns);
    let _ = write!(out, "</{emit}>");
}

fn serialize_attributes(el: &ElementRef<'_>, tag: &str, ns: ForeignNs, ctx: &SanitizeCtx<'_, '_>, out: &mut String) {
    for (k, v) in el.value().attrs() {
        let kl = k.to_ascii_lowercase();
        match ns {
            ForeignNs::Svg => match (tag, kl.as_str()) {
                ("image", "href" | "xlink:href") => if let Some(u) = rewrite_image_src(v, ctx) { write_attr("href", &u, out); },
                ("use", "href" | "xlink:href") if v.trim().starts_with('#') => write_attr("href", v.trim(), out),
                (_, "viewbox") => write_attr("viewBox", v, out),
                (_, "preserveaspectratio") => write_attr("preserveAspectRatio", v, out),
                (_, a) if SVG_ATTRS.contains(&a) => write_attr(a, v, out),
                _ => {}
            },
            ForeignNs::MathMl if MATHML_ATTRS.contains(&kl.as_str()) => write_attr(&kl, v, out),
            ForeignNs::Html => match (tag, kl.as_str()) {
                ("img" | "source", "src") => if let Some(u) = rewrite_image_src(v, ctx) { write_attr("src", &u, out); },
                ("a", "href") => serialize_link_href(el, v, ctx, out),
                (_, a) if HTML_ATTRS.contains(&a) => write_attr(a, v, out),
                _ => {}
            },
            _ => {}
        }
    }
    if ns == ForeignNs::Html && tag == "img" {
        out.push_str(r#" loading="lazy" decoding="async""#);
    }
}

fn serialize_link_href(el: &ElementRef<'_>, raw: &str, ctx: &SanitizeCtx<'_, '_>, out: &mut String) {
    let t = raw.trim();
    let l = t.to_ascii_lowercase();
    if l.starts_with("http://") || l.starts_with("https://") || l.starts_with("mailto:") {
        write_attr("href", t, out);
        out.push_str(r#" target="_blank" rel="noopener noreferrer""#);
    } else if !t.is_empty() && !l.starts_with("javascript:") && !l.starts_with("vbscript:") && !l.starts_with("data:") {
        let (target, frag) = match t.strip_prefix('#') {
            Some(f) => (format!("{}#{f}", ctx.chapter_href), Some(f.to_string())),
            None => {
                let res = join_rel_href(&ctx.chapter_dir, t);
                let f = res.split_once('#').map(|(_, f)| f.to_string());
                (res, f)
            }
        };
        let same_ch = target.split('#').next().unwrap_or("") == ctx.chapter_href;
        let noteref = frag.as_deref().filter(|f| {
            same_ch && (ctx.footnote_ids.contains(*f) || has_semantic(el, &["noteref"], &["doc-noteref"]))
        });
        write_attr("href", &format!("#{}", frag.as_deref().unwrap_or("")), out);
        write_attr("data-lecto-href", &target, out);
        if let Some(f) = noteref { write_attr("data-lecto-noteref", f, out); }
    }
}

fn write_attr(name: &str, val: &str, out: &mut String) {
    let _ = write!(out, " {name}=\"");
    escape_xml_into(val, out);
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::epub::extract_blocks_from_html;

    #[test]
    fn sanitizer_annotates_extracted_blocks_and_strips_xss() {
        let html = r##"<?xml version="1.0" encoding="utf-8"?>
        <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
          <head><style>body { color: red; }</style><script>alert(1)</script></head>
          <body>
            <span epub:type="pagebreak" role="doc-pagebreak" id="pg12">Page 12</span>
            <h1 style="text-align: center; color: red" onclick="evil()">Chapter 1</h1>
            <p>Read the <a href="#fn1" epub:type="noteref">note</a> and <a href="javascript:alert(2)">bad link</a>.</p>
            <img src="../Images/fig 1.png" onerror="alert(3)" alt="Figure" />
            <svg viewBox="0 0 100 100"><image xlink:href="../Images/cover.jpg"/><script>evil()</script></svg>
            <iframe src="https://evil.test"></iframe>
            <aside epub:type="footnote" id="fn1"><p>Footnote detail here.</p></aside>
          </body>
        </html>"##;

        let extracted = extract_blocks_from_html(html);
        let out = sanitize_and_annotate_chapter(html, "book-1", "Text/ch01.xhtml");

        assert_eq!((out.blocks.len(), out.translated_count, out.unit), (extracted.len(), 0, "词"));
        assert!(out.total_units > 0 && out.footnotes["fn1"].contains("Footnote detail here."));
        for b in &extracted {
            assert!(out.html.contains(&format!("data-lecto-block=\"{}\" data-lecto-hash=\"{}\"", b.block_index, b.source_hash)));
        }
        for banned in ["<script", "<iframe", "onclick", "onerror", "javascript:", "color: red"] {
            assert!(!out.html.contains(banned), "leaked {banned}");
        }
        for wanted in [
            "data-lecto-pagebreak=\"12\"", "data-lecto-align=\"center\"", "data-lecto-noteref=\"fn1\"",
            "src=\"/api/v1/books/book-1/assets/Images/fig%201.png\"",
            "href=\"/api/v1/books/book-1/assets/Images/cover.jpg\"", "viewBox=\"0 0 100 100\"",
        ] {
            assert!(out.html.contains(wanted), "missing {wanted}");
        }
    }

    #[test]
    fn bilingual_wrapping_matches_dom_contract_and_escapes_translations() {
        let html = r#"<html><body>
            <h1>Title</h1>
            <ul><li>List item</li></ul>
            <table><tr><td colspan="2">Cell text</td></tr></table>
            <p>Stale paragraph</p>
        </body></html>"#;
        let blocks = extract_blocks_from_html(html);
        let stored = vec![
            StoredBlock { i: 0, h: blocks[0].source_hash.clone(), t: "标题 <script>".into() },
            StoredBlock { i: 1, h: blocks[1].source_hash.clone(), t: "列表项".into() },
            StoredBlock { i: 2, h: blocks[2].source_hash.clone(), t: "单元格".into() },
            StoredBlock { i: 3, h: "wrong_hash".into(), t: "不应注入".into() },
        ];
        let out = render_chapter(html, "b1", "ch01.xhtml", Some(&stored));
        assert_eq!(out.translated_count, 3);
        assert!(out.html.contains(&format!(
            r#"<div class="lecto-pair" data-lecto-pair="0" data-lecto-tag="h1" data-lecto-has-tr="1"><div class="lecto-orig" data-lecto-block="0" data-lecto-hash="{}" data-lecto-tag="h1"><h1>Title</h1></div><div class="lecto-tr" data-lecto-tr="1" data-block-index="0" data-lecto-tag="h1" data-has-text="1">标题 &lt;script&gt;</div></div>"#,
            blocks[0].source_hash
        )));
        assert!(out.html.contains(&format!(
            r#"<li><div class="lecto-child-pair" data-lecto-pair="1" data-lecto-has-tr="1"><div class="lecto-orig" data-lecto-block="1" data-lecto-hash="{}" data-lecto-tag="li">List item</div><div class="lecto-tr" data-lecto-tr="1" data-block-index="1" data-lecto-tag="li" data-has-text="1">列表项</div></div></li>"#,
            blocks[1].source_hash
        )));
        assert!(out.html.contains(&format!(
            r#"<td colspan="2" data-lecto-mount="cell" data-lecto-has-tr="1"><div class="lecto-orig" data-lecto-block="2" data-lecto-hash="{}" data-lecto-tag="td">Cell text</div><div class="lecto-tr" data-lecto-tr="1" data-block-index="2" data-lecto-tag="td" data-has-text="1">单元格</div></td>"#,
            blocks[2].source_hash
        )));
        assert!(out.html.contains(r#"data-lecto-pair="3" data-lecto-tag="p" data-lecto-has-tr="0""#) && !out.html.contains("不应注入"));
    }

    #[test]
    fn preserves_mathml_and_drops_annotations() {
        let html = r##"<?xml version="1.0" encoding="utf-8"?>
        <html xmlns="http://www.w3.org/1999/xhtml">
          <head><link rel="stylesheet" href="../Styles/book.css" /><style>.sub { color: red; }</style></head>
          <body>
            <p class="sub" style="font-style: italic; color: blue">Intro text.</p>
            <math display="block" class="eq">
              <semantics>
                <mfrac><mi>a</mi><mi>b</mi></mfrac>
                <annotation encoding="application/x-tex">\frac{a}{b}</annotation>
                <annotation-xml encoding="MathML-Content"><apply/></annotation-xml>
              </semantics>
            </math>
          </body>
        </html>"##;
        let out = sanitize_and_annotate_chapter(html, "b1", "Text/ch01.xhtml");
        assert_eq!(out.blocks.len(), 1);
        assert!(!out.html.contains("class=\"sub\"") && !out.html.contains("class=\"eq\"") && !out.html.contains("style="));
        assert!(out.html.contains("<math display=\"block\">") && out.html.contains("<mfrac><mi>a</mi><mi>b</mi></mfrac>"));
        assert!(!out.html.contains("\\frac{a}{b}") && !out.html.contains("<annotation"));
    }

    #[test]
    fn asset_mime_allowlist_blocks_html_and_scripts() {
        for ok in ["image/jpeg", "image/svg+xml", "font/woff2"] { assert!(is_safe_asset_mime(ok)); }
        for bad in ["text/html", "application/xhtml+xml", "application/javascript", "text/css"] { assert!(!is_safe_asset_mime(bad)); }
    }
}
