//! Single-source chapter HTML sanitization, asset URL rewriting, deterministic block
//! annotation (`data-lecto-block`), footnote extraction, and manifest/asset streaming.

use std::collections::{HashMap, HashSet};

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Serialize;

use super::{
    chapter_root, collect_blocks, css, dir_prefix, has_semantic, is_cjk, is_dropped_subtree_tag,
    is_hidden_element, is_pagebreak_element, join_rel_href, normalize_rel_href, normalize_whitespace,
    TranslatableBlock,
};

/// Percent-encode path segments inside `/api/v1/books/{id}/assets/{*path}` while keeping `/` intact.
const ASSET_SEG_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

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

/// Sanitized chapter body with scoped publisher CSS, block annotations, and reading-length statistics.
#[derive(Debug, Clone, Serialize)]
pub struct RenderedChapter {
    pub html: String,
    pub css: String,
    pub blocks: Vec<ChapterBlockMeta>,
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

/// Allowed static asset MIME prefixes/types served via `/api/v1/books/{id}/assets/*path`.
/// Never serves HTML, XHTML, JS, or CSS directly to prevent same-origin script execution.
pub fn is_safe_asset_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    base.starts_with("image/")
        || base.starts_with("font/")
        || base.starts_with("audio/")
        || base.starts_with("video/")
        || matches!(
            base.as_str(),
            "application/font-woff"
                | "application/font-woff2"
                | "application/font-sfnt"
                | "application/vnd.ms-fontobject"
                | "application/x-font-ttf"
                | "application/x-font-opentype"
                | "application/x-font-woff"
        )
}

fn encode_asset_url(book_id: &str, opf_rel_path: &str) -> String {
    let encoded_path = opf_rel_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| utf8_percent_encode(seg, ASSET_SEG_ENCODE_SET).to_string())
        .collect::<Vec<_>>()
        .join("/");
    format!("/api/v1/books/{book_id}/assets/{encoded_path}")
}

fn normalize_print_page_label(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for prefix in ["page", "Page", "PAGE", "p.", "P.", "p ", "P "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
            break;
        }
    }
    (!s.is_empty()).then(|| s.to_string())
}

pub fn parse_nav_print_page_total(nav_html: &str) -> Option<String> {
    let doc = Html::parse_document(nav_html);
    let page_nav = doc
        .select(&Selector::parse("nav").unwrap())
        .find(|n| has_semantic(n, &["page-list"], &["doc-pagelist"]))?;
    page_nav
        .select(&Selector::parse("a").unwrap())
        .filter_map(|a| normalize_print_page_label(&normalize_whitespace(&a.text().collect::<String>())))
        .last()
}

/// Counts readable units per block (CJK chars vs Latin words) matching reader speed estimation.
fn count_readable_units(texts: &[&str]) -> (usize, &'static str, Vec<usize>) {
    let counts: Vec<(usize, usize)> = texts
        .iter()
        .map(|t| (t.chars().filter(|c| is_cjk(*c)).count(), count_non_cjk_words(t)))
        .collect();
    let cjk_total: usize = counts.iter().map(|c| c.0).sum();
    let word_total: usize = counts.iter().map(|c| c.1).sum();
    let prefer_cjk = cjk_total >= word_total && cjk_total > 0;
    let per_block: Vec<usize> = counts
        .iter()
        .map(|&(cjk, words)| if prefer_cjk { cjk + words } else { words + cjk / 2 })
        .collect();
    (per_block.iter().sum(), if prefer_cjk { "字" } else { "词" }, per_block)
}

fn count_non_cjk_words(s: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for c in s.chars() {
        let is_word_char = !is_cjk(c) && (c.is_alphanumeric() || c == '\'' || c == '\u{2019}' || c == '-');
        if is_word_char && !in_word {
            count += 1;
        }
        in_word = is_word_char;
    }
    count
}

struct SanitizeCtx<'a, 'doc> {
    book_id: &'a str,
    chapter_href: &'a str,
    chapter_dir: String,
    footnote_ids: HashSet<String>,
    /// Remaining blocks in document order; the serializer visits elements in the same order.
    pending_blocks: &'a [(ElementRef<'doc>, TranslatableBlock)],
}

impl<'a, 'doc> SanitizeCtx<'a, 'doc> {
    fn new(book_id: &'a str, chapter_href: &'a str) -> Self {
        Self {
            book_id,
            chapter_href,
            chapter_dir: dir_prefix(chapter_href),
            footnote_ids: HashSet::new(),
            pending_blocks: &[],
        }
    }

    fn take_block(&mut self, el: ElementRef<'doc>) -> Option<&'a TranslatableBlock> {
        let ((block_el, block), rest) = self.pending_blocks.split_first()?;
        if *block_el != el {
            return None;
        }
        self.pending_blocks = rest;
        Some(block)
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ForeignNs {
    Html,
    Svg,
    MathMl,
}

fn is_print_only_media(media: Option<&str>) -> bool {
    media.is_some_and(|m| m.trim().eq_ignore_ascii_case("print"))
}

fn is_css_mime_attr(mime: Option<&str>) -> bool {
    match mime.map(|m| m.split(';').next().unwrap_or("").trim()) {
        None | Some("") => true,
        Some(base) => base.eq_ignore_ascii_case("text/css"),
    }
}

/// Extract OPF-relative hrefs of CSS `<link rel="stylesheet">` tags (ignoring `.xpgt` XML templates, etc.).
pub(super) fn extract_linked_stylesheet_hrefs_from_doc(doc: &Html, chapter_href: &str) -> Vec<String> {
    let chapter_dir = dir_prefix(&normalize_rel_href(chapter_href));
    let link_sel = Selector::parse("link[href]").unwrap();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in doc.select(&link_sel) {
        let rel = el.value().attr("rel").unwrap_or("");
        let is_sheet = rel.split_whitespace().any(|t| t.eq_ignore_ascii_case("stylesheet"))
            && !rel.split_whitespace().any(|t| t.eq_ignore_ascii_case("alternate"));
        if !is_sheet
            || is_print_only_media(el.value().attr("media"))
            || !is_css_mime_attr(el.value().attr("type"))
        {
            continue;
        }
        let Some(raw) = el.value().attr("href").map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let lower = raw.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("data:")
            || lower.starts_with("javascript:")
            || lower.ends_with(".xpgt")
        {
            continue;
        }
        let resolved = join_rel_href(&chapter_dir, raw);
        let clean = resolved.split('#').next().unwrap_or(&resolved).to_string();
        if !clean.is_empty() && seen.insert(clean.clone()) {
            out.push(clean);
        }
    }
    out
}

#[cfg(test)]
pub(super) fn extract_linked_stylesheet_hrefs(html_str: &str, chapter_href: &str) -> Vec<String> {
    extract_linked_stylesheet_hrefs_from_doc(&Html::parse_document(html_str), chapter_href)
}

/// Sanitize chapter XHTML with strict allowlist, rewrite asset/internal links, extract footnotes,
/// and stamp `data-lecto-block` on exactly the blocks `extract_blocks_from_html` returns.
pub fn sanitize_and_annotate_chapter(html_str: &str, book_id: &str, chapter_href: &str) -> RenderedChapter {
    sanitize_and_annotate_chapter_with_css(html_str, &[], book_id, chapter_href)
}

pub fn sanitize_and_annotate_chapter_with_css(
    html_str: &str,
    linked_stylesheets: &[String],
    book_id: &str,
    chapter_href: &str,
) -> RenderedChapter {
    let doc = Html::parse_document(html_str);
    sanitize_and_annotate_doc_with_css(&doc, html_str.len(), linked_stylesheets, book_id, chapter_href)
}

pub(super) fn sanitize_and_annotate_doc_with_css(
    doc: &Html,
    size_hint: usize,
    linked_stylesheets: &[String],
    book_id: &str,
    chapter_href: &str,
) -> RenderedChapter {
    let chapter_norm = normalize_rel_href(chapter_href);
    let root = chapter_root(doc);
    let blocks = collect_blocks(root);

    // Sanitize each linked stylesheet + chapter `<style>` block independently via lightningcss AST.
    let style_sel = Selector::parse("style").unwrap();
    let inline_style_blocks: Vec<String> = doc
        .select(&style_sel)
        .filter(|el| !is_print_only_media(el.value().attr("media")) && is_css_mime_attr(el.value().attr("type")))
        .map(|el| el.text().collect::<String>())
        .collect();
    let css = css::sanitize_stylesheets(
        linked_stylesheets
            .iter()
            .map(String::as_str)
            .chain(inline_style_blocks.iter().map(String::as_str)),
    );

    // Pass 1: discover footnote/endnote elements with IDs so `<a href="#fn1">` can be tagged `data-lecto-noteref`.
    let mut footnote_ids = HashSet::new();
    let mut footnote_elements: Vec<(String, ElementRef<'_>)> = Vec::new();
    collect_footnotes(root, &mut footnote_ids, &mut footnote_elements);

    // Detached footnote popup snippets carry no block annotations.
    let mut footnotes = HashMap::new();
    for (fid, el) in footnote_elements {
        let mut buf = String::new();
        serialize_children(el, &mut SanitizeCtx::new(book_id, &chapter_norm), &mut buf, ForeignNs::Html);
        let cleaned = buf.trim();
        if !cleaned.is_empty() {
            footnotes.insert(fid, cleaned.to_string());
        }
    }

    // Pass 2: serialize chapter body with strict allowlist + `data-lecto-block`.
    let mut ctx = SanitizeCtx { footnote_ids, pending_blocks: &blocks, ..SanitizeCtx::new(book_id, &chapter_norm) };
    let mut html = String::with_capacity(size_hint);
    serialize_children(root, &mut ctx, &mut html, ForeignNs::Html);
    debug_assert!(ctx.pending_blocks.is_empty(), "serializer skipped a translatable block");

    let texts: Vec<&str> = blocks.iter().map(|(_, b)| b.text.as_str()).collect();
    let (total_units, unit, per_block) = count_readable_units(&texts);
    let blocks = blocks
        .iter()
        .zip(per_block)
        .map(|((_, b), unit_count)| ChapterBlockMeta { block_index: b.block_index, unit_count })
        .collect();

    RenderedChapter { html, css, blocks, footnotes, total_units, unit }
}

fn is_footnote_element(el: &ElementRef<'_>) -> bool {
    has_semantic(el, &["footnote", "endnote", "rearnote", "note"], &["doc-footnote", "doc-endnote"])
}

fn collect_footnotes<'a>(
    el: ElementRef<'a>,
    ids: &mut HashSet<String>,
    out: &mut Vec<(String, ElementRef<'a>)>,
) {
    if is_footnote_element(&el)
        && let Some(id) = el.value().attr("id").map(str::trim).filter(|s| !s.is_empty())
    {
        if ids.insert(id.to_string()) {
            out.push((id.to_string(), el));
        }
        return;
    }
    for child in el.children().filter_map(ElementRef::wrap) {
        collect_footnotes(child, ids, out);
    }
}

#[rustfmt::skip]
fn is_allowed_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "div" | "section" | "article" | "aside" | "header" | "footer" | "main" | "nav" | "figure" | "figcaption"
            | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "blockquote" | "pre" | "hr"
            | "ul" | "ol" | "li" | "dl" | "dt" | "dd"
            | "table" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "caption" | "colgroup" | "col"
            | "details" | "summary" | "a" | "span" | "em" | "strong" | "b" | "i" | "u" | "s" | "del" | "ins"
            | "mark" | "small" | "sub" | "sup" | "code" | "kbd" | "samp" | "var" | "abbr" | "cite" | "q"
            | "dfn" | "time" | "br" | "wbr" | "ruby" | "rt" | "rp" | "bdi" | "bdo"
            | "img" | "picture" | "source"
    )
}

#[rustfmt::skip]
fn is_allowed_svg_tag(tag: &str) -> bool {
    matches!(
        tag,
        "svg" | "g" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon"
            | "text" | "tspan" | "defs" | "clippath" | "lineargradient" | "radialgradient" | "stop"
            | "image" | "use" | "title" | "desc"
    )
}

#[rustfmt::skip]
fn is_allowed_mathml_tag(tag: &str) -> bool {
    matches!(
        tag,
        "math" | "mrow" | "mi" | "mn" | "mo" | "mtext" | "mspace" | "ms"
            | "mfrac" | "msqrt" | "mroot" | "msup" | "msub" | "msubsup"
            | "munder" | "mover" | "munderover" | "mmultiscripts" | "mprescripts" | "none"
            | "mtable" | "mtr" | "mtd" | "mstyle" | "mpadded" | "mphantom"
            | "menclose" | "mfenced" | "semantics"
    )
}

fn canonical_svg_tag(tag: &str) -> &str {
    match tag {
        "clippath" => "clipPath",
        "lineargradient" => "linearGradient",
        "radialgradient" => "radialGradient",
        other => other,
    }
}

fn is_void_html_tag(tag: &str) -> bool {
    matches!(tag, "br" | "hr" | "img" | "source" | "col" | "wbr")
}

fn extract_safe_align(el: &ElementRef<'_>) -> Option<&'static str> {
    if let Some(align) = el.value().attr("align") {
        match align.trim().to_ascii_lowercase().as_str() {
            "center" => return Some("center"),
            "right" => return Some("right"),
            _ => {}
        }
    }
    let style = el.value().attr("style")?;
    for decl in style.split(';') {
        if let Some((prop, val)) = decl.split_once(':')
            && prop.trim().eq_ignore_ascii_case("text-align")
        {
            match val.split('!').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
                "center" => return Some("center"),
                "right" | "end" => return Some("right"),
                _ => {}
            }
        }
    }
    None
}

fn rewrite_image_src(raw: &str, ctx: &SanitizeCtx<'_, '_>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:image/") {
        if lower.starts_with("data:image/svg") {
            return None; // block inline SVG data URIs
        }
        return Some(trimmed.to_string());
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    if lower.starts_with("javascript:") || lower.starts_with("vbscript:") || lower.starts_with("data:") {
        return None;
    }
    let resolved = join_rel_href(&ctx.chapter_dir, trimmed);
    let clean_path = resolved.split('#').next().unwrap_or(&resolved);
    if clean_path.is_empty() {
        return None;
    }
    Some(encode_asset_url(ctx.book_id, clean_path))
}

fn serialize_children<'doc>(parent: ElementRef<'doc>, ctx: &mut SanitizeCtx<'_, 'doc>, out: &mut String, ns: ForeignNs) {
    for child in parent.children() {
        match child.value() {
            Node::Text(t) => escape_html(t, out),
            Node::Element(_) => {
                if let Some(el) = ElementRef::wrap(child) {
                    serialize_element(el, ctx, out, ns);
                }
            }
            _ => {}
        }
    }
}

fn serialize_element<'doc>(el: ElementRef<'doc>, ctx: &mut SanitizeCtx<'_, 'doc>, out: &mut String, ns: ForeignNs) {
    let tag = el.value().name().to_ascii_lowercase();
    if is_dropped_subtree_tag(&tag) {
        return;
    }

    // Preserve EPUB 3 print pagebreak anchor as an empty zero-text marker.
    if is_pagebreak_element(&el) {
        let raw_label = el
            .value()
            .attr("title")
            .or_else(|| el.value().attr("aria-label"))
            .map(str::to_string)
            .unwrap_or_else(|| normalize_whitespace(&el.text().collect::<String>()));
        let label = normalize_print_page_label(&raw_label).unwrap_or_default();
        let id = el.value().attr("id").map(str::trim).filter(|s| !s.is_empty());
        if !label.is_empty() || id.is_some() {
            out.push_str("<span");
            write_attr("data-lecto-pagebreak", &label, out);
            if let Some(id_val) = id {
                write_attr("id", id_val, out);
            }
            out.push_str("></span>");
        }
        return;
    }

    // Hidden elements are dropped; an embedded `<nav epub:type="toc">` stays visible as links
    // but (being excluded from extraction) contributes no blocks.
    if is_hidden_element(&el) {
        return;
    }

    // Drop `<annotation>` / `<annotation-xml>` inside MathML so LaTeX/XML alt text does not leak beside rendered math.
    if ns == ForeignNs::MathMl && matches!(tag.as_str(), "annotation" | "annotation-xml") {
        return;
    }

    let next_ns = match ns {
        ForeignNs::Html if tag == "svg" => ForeignNs::Svg,
        ForeignNs::Html if tag == "math" => ForeignNs::MathMl,
        other => other,
    };
    let allowed = match next_ns {
        ForeignNs::Html => is_allowed_html_tag(&tag),
        ForeignNs::Svg => is_allowed_svg_tag(&tag),
        ForeignNs::MathMl => is_allowed_mathml_tag(&tag),
    };
    let block = ctx.take_block(el);

    if !allowed {
        // Unwrap unknown non-dangerous wrapper tags (e.g. EPUB XML custom wrappers) so text is never lost.
        serialize_children(el, ctx, out, ns);
        return;
    }

    let emit_tag = if next_ns == ForeignNs::Svg { canonical_svg_tag(&tag) } else { tag.as_str() };
    out.push('<');
    out.push_str(emit_tag);
    if let Some(b) = block {
        write_attr("data-lecto-block", &b.block_index.to_string(), out);
        write_attr("data-lecto-hash", &b.source_hash, out);
        write_attr("data-lecto-tag", &tag, out);
    }
    if is_footnote_element(&el) {
        write_attr("data-lecto-footnote", "1", out);
    }
    if let Some(align) = extract_safe_align(&el).filter(|_| next_ns == ForeignNs::Html) {
        write_attr("data-lecto-align", align, out);
    }
    serialize_attributes(&el, &tag, next_ns, ctx, out);
    out.push('>');

    if next_ns == ForeignNs::Html && is_void_html_tag(&tag) {
        return;
    }
    serialize_children(el, ctx, out, next_ns);
    out.push_str("</");
    out.push_str(emit_tag);
    out.push('>');
}

fn serialize_prefixed_classes(raw: &str, out: &mut String) {
    let prefixed: Vec<String> = raw
        .split_whitespace()
        .filter(|tok| css::is_safe_class_token(tok))
        .map(|tok| format!("{}{tok}", css::EPUB_CLASS_PREFIX))
        .collect();
    if !prefixed.is_empty() {
        write_attr("class", &prefixed.join(" "), out);
    }
}

fn serialize_attributes(el: &ElementRef<'_>, tag: &str, ns: ForeignNs, ctx: &SanitizeCtx<'_, '_>, out: &mut String) {
    // Allowlist only: event handlers, `srcdoc`, unsafe styles/protocols never match below.
    for (k, v) in el.value().attrs() {
        let kl = k.to_ascii_lowercase();

        if ns == ForeignNs::Svg {
            if tag == "image" && (kl == "href" || kl == "xlink:href") {
                if let Some(rewritten) = rewrite_image_src(v, ctx) {
                    write_attr("href", &rewritten, out);
                }
                continue;
            }
            if tag == "use" && (kl == "href" || kl == "xlink:href") {
                let trimmed = v.trim();
                if trimmed.starts_with('#') {
                    write_attr("href", trimmed, out);
                }
                continue;
            }
            let out_name = match kl.as_str() {
                "viewbox" => "viewBox",
                "preserveaspectratio" => "preserveAspectRatio",
                "id" | "width" | "height" | "d" | "x" | "y" | "x1" | "y1" | "x2" | "y2" | "cx" | "cy" | "r"
                | "rx" | "ry" | "points" | "fill" | "stroke" | "stroke-width" | "stroke-linecap"
                | "stroke-linejoin" | "transform" | "opacity" | "fill-opacity" | "stroke-opacity" | "offset"
                | "stop-color" | "stop-opacity" | "clip-path" | "fill-rule" | "text-anchor" => kl.as_str(),
                _ => continue,
            };
            write_attr(out_name, v, out);
            continue;
        }

        if ns == ForeignNs::MathMl {
            if kl == "class" {
                serialize_prefixed_classes(v, out);
                continue;
            }
            if matches!(
                kl.as_str(),
                "display" | "mathvariant" | "mathsize" | "stretchy" | "symmetric" | "maxsize" | "minsize"
                    | "largeop" | "movablelimits" | "accent" | "accentunder" | "lspace" | "rspace"
                    | "linethickness" | "numalign" | "denomalign" | "bevelled" | "open" | "close" | "separators"
                    | "columnalign" | "rowalign" | "columnlines" | "rowlines" | "frame" | "rowspan" | "columnspan"
                    | "width" | "height" | "depth" | "notation" | "dir" | "id"
            ) {
                write_attr(&kl, v, out);
            }
            continue;
        }

        match (tag, kl.as_str()) {
            ("img", "src") | ("source", "src") => {
                if let Some(rewritten) = rewrite_image_src(v, ctx) {
                    write_attr("src", &rewritten, out);
                }
            }
            ("a", "href") => {
                let trimmed = v.trim();
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
                    write_attr("href", trimmed, out);
                    write_attr("target", "_blank", out);
                    write_attr("rel", "noopener noreferrer", out);
                } else if !trimmed.is_empty()
                    && !lower.starts_with("javascript:")
                    && !lower.starts_with("vbscript:")
                    && !lower.starts_with("data:")
                {
                    let (target_href, frag) = if let Some(f) = trimmed.strip_prefix('#') {
                        (format!("{}#{f}", ctx.chapter_href), Some(f.to_string()))
                    } else {
                        let resolved = join_rel_href(&ctx.chapter_dir, trimmed);
                        let f = resolved.split_once('#').map(|(_, f)| f.to_string());
                        (resolved, f)
                    };
                    let same_chapter = target_href.split('#').next().unwrap_or("") == ctx.chapter_href;
                    let noteref = frag.as_deref().filter(|f| {
                        same_chapter && (ctx.footnote_ids.contains(*f) || has_semantic(el, &["noteref"], &["doc-noteref"]))
                    });

                    write_attr("href", &format!("#{}", frag.as_deref().unwrap_or("")), out);
                    write_attr("data-lecto-href", &target_href, out);
                    if let Some(f) = noteref {
                        write_attr("data-lecto-noteref", f, out);
                    }
                }
            }
            (_, "class") => serialize_prefixed_classes(v, out),
            (_, "style") => {
                if let Some(clean_style) = css::sanitize_inline_style(v) {
                    write_attr("style", &clean_style, out);
                }
            }
            (_, "id" | "lang" | "dir" | "title" | "alt" | "colspan" | "rowspan" | "start" | "reversed" | "scope") => {
                write_attr(&kl, v, out);
            }
            _ => {}
        }
    }

    if ns == ForeignNs::Html && tag == "img" {
        write_attr("loading", "lazy", out);
        write_attr("decoding", "async", out);
    }
}

fn write_attr(name: &str, val: &str, out: &mut String) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_html(val, out);
    out.push('"');
}

/// Escapes text and attribute values alike (escaping `"` in text is harmless).
fn escape_html(s: &str, out: &mut String) {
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

        assert_eq!(out.blocks.len(), extracted.len());
        for b in &extracted {
            assert!(out.html.contains(&format!("data-lecto-block=\"{}\" data-lecto-hash=\"{}\"", b.block_index, b.source_hash)));
        }
        assert_eq!(out.unit, "词");
        assert!(out.total_units > 0);
        assert!(out.footnotes["fn1"].contains("Footnote detail here."));

        let sanitized = out.html;
        for banned in ["<script", "<iframe", "onclick", "onerror", "javascript:", "color: red"] {
            assert!(!sanitized.contains(banned), "leaked {banned}");
        }
        assert!(sanitized.contains("data-lecto-pagebreak=\"12\""));
        assert!(sanitized.contains("data-lecto-align=\"center\""));
        assert!(sanitized.contains("data-lecto-noteref=\"fn1\""));
        assert!(sanitized.contains("src=\"/api/v1/books/book-1/assets/Images/fig%201.png\""));
        assert!(sanitized.contains("href=\"/api/v1/books/book-1/assets/Images/cover.jpg\""));
        assert!(sanitized.contains("viewBox=\"10 10 100 100\"") || sanitized.contains("viewBox=\"0 0 100 100\""));
    }

    #[test]
    fn preserves_scoped_publisher_css_prefixed_classes_and_mathml() {
        let html = r##"<?xml version="1.0" encoding="utf-8"?>
        <html xmlns="http://www.w3.org/1999/xhtml">
          <head>
            <link rel="stylesheet" type="application/vnd.adobe-page-template+xml" href="../Styles/page-template.xpgt" />
            <link rel="stylesheet" href="../Styles/book.css" />
            <link rel="stylesheet" media="print" href="../Styles/print.css" />
            <style>.sub { font-weight: bold !important; color: red; }</style>
          </head>
          <body>
            <p class="sub lead" style="font-style: italic; color: blue">Intro text.</p>
            <math display="block">
              <semantics>
                <mfrac><mi>a</mi><mi>b</mi></mfrac>
                <annotation encoding="application/x-tex">\frac{a}{b}</annotation>
              </semantics>
            </math>
          </body>
        </html>"##;

        let hrefs = extract_linked_stylesheet_hrefs(html, "Text/ch01.xhtml");
        assert_eq!(hrefs, vec!["Styles/book.css"]);

        let linked = vec![".lead { font-size: 1.4em; margin-left: 2em; background: yellow; }".to_string()];
        let out = sanitize_and_annotate_chapter_with_css(html, &linked, "b1", "Text/ch01.xhtml");

        assert_eq!(out.blocks.len(), 1); // MathML excluded from translatable blocks
        assert!(out.html.contains("class=\"epub-sub epub-lead\""));
        assert!(out.html.contains("style=\"font-style:italic\""));
        assert!(!out.html.contains("color:blue"));
        assert!(out.html.contains("<math display=\"block\">"));
        assert!(out.html.contains("<semantics>"));
        assert!(out.html.contains("<mfrac><mi>a</mi><mi>b</mi></mfrac>"));
        assert!(out.html.contains("</semantics>"));
        assert!(out.html.contains("</math>"));
        assert!(!out.html.contains("\\frac{a}{b}"));

        assert!(out.css.starts_with("@layer epub-publisher{"));
        assert!(out.css.contains(".lecto-reader-article .epub-lead"));
        assert!(out.css.contains("font-size:1.4em"));
        assert!(out.css.contains("margin-left:2em"));
        assert!(out.css.contains(".lecto-reader-article .epub-sub"));
        assert!(!out.css.contains("!important"));
        assert!(!out.css.contains("yellow"));
        assert!(!out.css.contains("red"));
    }

    #[test]
    fn asset_mime_allowlist_blocks_html_and_scripts() {
        for ok in ["image/jpeg", "image/svg+xml", "font/woff2"] {
            assert!(is_safe_asset_mime(ok));
        }
        for bad in ["text/html", "application/xhtml+xml", "application/javascript", "text/css"] {
            assert!(!is_safe_asset_mime(bad));
        }
    }
}
