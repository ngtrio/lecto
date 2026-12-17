//! AST-based EPUB CSS sanitizer & scoper powered by `lightningcss`.
//!
//! - Parses linked chapter stylesheets, `<style>` blocks, and inline `style="..."` attributes.
//! - Strips `!important`, `@import`, `@font-face`, `@page`, `@keyframes`, `url()`, colors,
//!   backgrounds, positioning, fixed pixel font sizes, line-height overrides, and body gutters.
//! - Prefixes every EPUB class with `epub-` and scopes flat selectors under `.lecto-reader-article`,
//!   wrapped in `@layer epub-publisher` so Lecto's `@layer lecto-user` always wins.

use lightningcss::declaration::DeclarationBlock;
use lightningcss::media_query::{MediaList, MediaType};
use lightningcss::properties::border::{BorderSideWidth, BorderStyle, BorderWidth, LineStyle};
use lightningcss::properties::font::{FontFamily, FontSize, GenericFontFamily};
use lightningcss::properties::list::{CounterStyle, ListStyleType};
use lightningcss::properties::text::TextDecorationLine;
use lightningcss::properties::Property;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::selector::{Combinator, Component, PseudoElement, Selector, SelectorList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;
use lightningcss::values::color::CssColor;
use lightningcss::values::ident::Ident;
use lightningcss::values::length::{LengthPercentageOrAuto, LengthValue};
use lightningcss::values::percentage::{DimensionPercentage, Percentage};
use lightningcss::vendor_prefix::VendorPrefix;

pub(super) const EPUB_CLASS_PREFIX: &str = "epub-";
const SCOPE_CLASS: &str = "lecto-reader-article";

/// Returns true if `token` is a safe CSS class name (alphanumeric, `-`, or `_`).
pub(super) fn is_safe_class_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

/// Sanitize and scope chapter stylesheets/blocks independently into a single
/// `@layer epub-publisher { ... }` block so syntax errors in one file never corrupt subsequent sheets.
pub(super) fn sanitize_stylesheets<'a>(sheets: impl IntoIterator<Item = &'a str>) -> String {
    let merged: String = sheets.into_iter().filter_map(sanitize_one_sheet).collect();
    if merged.is_empty() { String::new() } else { format!("@layer epub-publisher{{{merged}}}") }
}

fn sanitize_one_sheet(raw_css: &str) -> Option<String> {
    let trimmed = raw_css.trim();
    if trimmed.is_empty() {
        return None;
    }
    let sheet = StyleSheet::parse(
        trimmed,
        ParserOptions { error_recovery: true, ..Default::default() },
    )
    .ok()?;
    CssRuleList(sanitize_rules(sheet.rules.0))
        .to_css_string(PrinterOptions { minify: true, ..Default::default() })
        .ok()
        .filter(|s| !s.is_empty())
}

/// Sanitize an inline `style="..."` attribute value using the same allowlist & `!important` stripping.
pub(super) fn sanitize_inline_style(raw_style: &str) -> Option<String> {
    let trimmed = raw_style.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut decls = DeclarationBlock::parse_string(
        trimmed,
        ParserOptions { error_recovery: true, ..Default::default() },
    )
    .ok()?;
    sanitize_declarations(&mut decls);
    if decls.declarations.is_empty() {
        return None;
    }
    decls
        .to_css_string(PrinterOptions { minify: true, ..Default::default() })
        .ok()
        .filter(|s| !s.is_empty())
}

// ============================================================================
// Rule Filtering & Flat Selector Allowlist
// ============================================================================

fn is_unconditional_screen_media(query: &MediaList<'_>) -> bool {
    query.media_queries.iter().any(|q| {
        matches!(q.media_type, MediaType::All | MediaType::Screen)
            && q.qualifier.is_none()
            && q.condition.is_none()
    })
}

fn sanitize_rules(rules: Vec<CssRule<'_>>) -> Vec<CssRule<'_>> {
    let mut out = Vec::with_capacity(rules.len());
    for rule in rules {
        match rule {
            CssRule::Style(mut s) => {
                sanitize_declarations(&mut s.declarations);
                if s.declarations.declarations.is_empty() {
                    continue;
                }
                let scoped: Vec<_> = s.selectors.0.iter().filter_map(scope_selector).collect();
                if !scoped.is_empty() {
                    s.selectors = SelectorList::from_vec(scoped);
                    s.rules = CssRuleList(Vec::new());
                    out.push(CssRule::Style(s));
                }
            }
            // Keep unconditional `all`/`screen` media blocks; drop `print`, dark-mode hacks, etc.
            CssRule::Media(m) if is_unconditional_screen_media(&m.query) => {
                out.extend(sanitize_rules(m.rules.0));
            }
            _ => {}
        }
    }
    out
}

fn scope_selector<'i>(sel: &Selector<'i>) -> Option<Selector<'i>> {
    let combinators: Vec<Combinator> = sel
        .iter_raw_match_order()
        .rev()
        .filter_map(Component::as_combinator)
        .map(|c| {
            matches!(c, Combinator::Descendant | Combinator::Child | Combinator::PseudoElement).then_some(c)
        })
        .collect::<Option<Vec<_>>>()?;

    let compounds: Vec<Vec<Component<'i>>> = sel
        .iter_raw_match_order()
        .as_slice()
        .split(Component::is_combinator)
        .rev()
        .map(rewrite_compound)
        .collect::<Option<Vec<_>>>()?;

    // Strip leading `html` / `body` compounds (including `body.calibre`); standalone `body {}` is dropped.
    let mut comp_slice = compounds.as_slice();
    let mut comb_slice = combinators.as_slice();
    while let Some((first, rest_comps)) = comp_slice.split_first()
        && is_root_element_compound(first)
    {
        let (&first_comb, rest_combs) = comb_slice.split_first()?;
        if !matches!(first_comb, Combinator::Descendant | Combinator::Child) {
            return None;
        }
        comp_slice = rest_comps;
        comb_slice = rest_combs;
    }
    if comp_slice.iter().any(|c| is_root_element_compound(c)) {
        return None;
    }
    let (first_comp, tail_comps) = comp_slice.split_first()?;

    let mut out = vec![
        Component::Class(Ident(SCOPE_CLASS.into())),
        Component::Combinator(Combinator::Descendant),
    ];
    out.extend_from_slice(first_comp);
    for (&comb, comp) in comb_slice.iter().zip(tail_comps) {
        // Normalize `>` to descendant ` ` so `blockquote > p` keeps matching inside `.lecto-pair > .lecto-orig`.
        out.push(Component::Combinator(if comb == Combinator::Child {
            Combinator::Descendant
        } else {
            comb
        }));
        out.extend_from_slice(comp);
    }
    Some(Selector::from(out))
}

fn rewrite_compound<'i>(raw: &[Component<'i>]) -> Option<Vec<Component<'i>>> {
    let rewritten: Vec<Component<'i>> = raw
        .iter()
        .filter(|c| !is_namespace_qualifier(c))
        .map(rewrite_component)
        .collect::<Option<Vec<_>>>()?;

    // Drop empty compounds and unqualified bare `div` selectors (which would match Lecto's `.lecto-*` wrappers).
    let is_bare_div = rewritten.iter().any(|c| {
        matches!(c, Component::LocalName(ln) if ln.lower_name.0.eq_ignore_ascii_case("div"))
    }) && !rewritten.iter().any(|c| matches!(c, Component::Class(_) | Component::ID(_)));

    (!rewritten.is_empty() && !is_bare_div).then_some(rewritten)
}

fn is_namespace_qualifier(comp: &Component<'_>) -> bool {
    matches!(
        comp,
        Component::ExplicitAnyNamespace
            | Component::ExplicitNoNamespace
            | Component::DefaultNamespace(_)
            | Component::Namespace(_, _)
    )
}

fn is_root_element_compound(compound: &[Component<'_>]) -> bool {
    compound.iter().any(|c| {
        matches!(c, Component::LocalName(ln)
            if ln.lower_name.0.eq_ignore_ascii_case("html") || ln.lower_name.0.eq_ignore_ascii_case("body"))
    })
}

/// Flat selector component allowlist: tag names, `.class` (prefixed `epub-`), `#id`, and `::first-letter`/`::first-line`.
fn rewrite_component<'i>(comp: &Component<'i>) -> Option<Component<'i>> {
    match comp {
        Component::LocalName(ln) if !super::is_dropped_subtree_tag(&ln.lower_name.0.to_ascii_lowercase()) => {
            Some(comp.clone())
        }
        Component::ID(ident) if !ident.0.is_empty() => Some(comp.clone()),
        Component::Class(ident) if is_safe_class_token(ident.0.as_ref()) => {
            Some(Component::Class(Ident(format!("{EPUB_CLASS_PREFIX}{}", ident.0).into())))
        }
        Component::PseudoElement(PseudoElement::FirstLetter | PseudoElement::FirstLine) => {
            Some(comp.clone())
        }
        _ => None,
    }
}

// ============================================================================
// Declaration Allowlist
// ============================================================================

fn sanitize_declarations<'i>(block: &mut DeclarationBlock<'i>) {
    let normal = std::mem::take(&mut block.declarations);
    let important = std::mem::take(&mut block.important_declarations);
    let mut clean = Vec::with_capacity(normal.len() + important.len());
    for prop in normal.into_iter().chain(important) {
        filter_property(prop, &mut clean);
    }
    block.declarations = clean;
}

fn filter_property<'i>(prop: Property<'i>, out: &mut Vec<Property<'i>>) {
    match prop {
        Property::FontStyle(_)
        | Property::FontWeight(_)
        | Property::FontVariantCaps(_)
        | Property::TextTransform(_)
        | Property::TextAlign(_)
        | Property::WhiteSpace(_)
        | Property::VerticalAlign(_)
        | Property::LetterSpacing(_)
        | Property::ListStylePosition(_)
        | Property::BorderWidth(_)
        | Property::BorderTopWidth(_)
        | Property::BorderBottomWidth(_)
        | Property::BorderLeftWidth(_)
        | Property::BorderRightWidth(_)
        | Property::BorderStyle(_)
        | Property::BorderTopStyle(_)
        | Property::BorderBottomStyle(_)
        | Property::BorderLeftStyle(_)
        | Property::BorderRightStyle(_) => out.push(prop),

        Property::ListStyleType(lst) if is_safe_list_style_type(&lst) => {
            out.push(Property::ListStyleType(lst));
        }
        Property::ListStyle(ls) if is_safe_list_style_type(&ls.list_style_type) => {
            out.push(Property::ListStyleType(ls.list_style_type));
            out.push(Property::ListStylePosition(ls.position));
        }

        Property::FontSize(sz) => {
            if let Some(rel) = relative_font_size(sz) {
                out.push(Property::FontSize(rel));
            }
        }
        Property::FontFamily(fams) if contains_monospace(&fams) => {
            out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
        }
        Property::Font(f) => {
            out.push(Property::FontStyle(f.style));
            out.push(Property::FontWeight(f.weight));
            out.push(Property::FontVariantCaps(f.variant_caps));
            if let Some(rel) = relative_font_size(f.size) {
                out.push(Property::FontSize(rel));
            }
            if contains_monospace(&f.family) {
                out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
            }
        }

        Property::TextDecoration(td, _) => emit_text_decoration(td.line, out),
        Property::TextDecorationLine(line, _) => emit_text_decoration(line, out),

        Property::MarginLeft(ref v)
        | Property::MarginRight(ref v)
        | Property::MarginInlineStart(ref v)
        | Property::MarginInlineEnd(ref v)
        | Property::PaddingLeft(ref v)
        | Property::PaddingRight(ref v)
        | Property::PaddingInlineStart(ref v)
        | Property::PaddingInlineEnd(ref v)
            if is_intentional_indent(v) =>
        {
            out.push(prop);
        }
        Property::MarginTop(v) if is_section_top_margin(&v) => out.push(Property::MarginTop(v)),
        Property::Margin(m) => {
            if is_section_top_margin(&m.top) {
                out.push(Property::MarginTop(m.top));
            }
            if is_intentional_indent(&m.left) {
                out.push(Property::MarginLeft(m.left));
            }
            if is_intentional_indent(&m.right) {
                out.push(Property::MarginRight(m.right));
            }
        }
        Property::Padding(p) => {
            if is_intentional_indent(&p.left) {
                out.push(Property::PaddingLeft(p.left));
            }
            if is_intentional_indent(&p.right) {
                out.push(Property::PaddingRight(p.right));
            }
        }

        Property::Border(b) => {
            let style = effective_border_style(b.style, &b.color);
            if style != LineStyle::None {
                out.push(Property::BorderWidth(BorderWidth {
                    top: b.width.clone(),
                    right: b.width.clone(),
                    bottom: b.width.clone(),
                    left: b.width,
                }));
            }
            out.push(Property::BorderStyle(BorderStyle { top: style, right: style, bottom: style, left: style }));
        }
        Property::BorderTop(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderTopWidth, Property::BorderTopStyle, out),
        Property::BorderBottom(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderBottomWidth, Property::BorderBottomStyle, out),
        Property::BorderLeft(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderLeftWidth, Property::BorderLeftStyle, out),
        Property::BorderRight(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderRightWidth, Property::BorderRightStyle, out),

        _ => {}
    }
}

fn is_safe_list_style_type(lst: &ListStyleType<'_>) -> bool {
    matches!(lst, ListStyleType::None | ListStyleType::CounterStyle(CounterStyle::Predefined(_)))
}

fn emit_text_decoration<'i>(line: TextDecorationLine, out: &mut Vec<Property<'i>>) {
    let safe = line & (TextDecorationLine::Underline | TextDecorationLine::LineThrough | TextDecorationLine::Overline);
    if !safe.is_empty() || line.is_empty() {
        out.push(Property::TextDecorationLine(safe, VendorPrefix::None));
    }
}

fn effective_border_style(style: LineStyle, color: &CssColor) -> LineStyle {
    if matches!(color, CssColor::RGBA(rgba) if rgba.alpha == 0) { LineStyle::None } else { style }
}

fn emit_border_side<'i>(
    width: BorderSideWidth,
    style: LineStyle,
    color: &CssColor,
    make_width: fn(BorderSideWidth) -> Property<'i>,
    make_style: fn(LineStyle) -> Property<'i>,
    out: &mut Vec<Property<'i>>,
) {
    let s = effective_border_style(style, color);
    if s != LineStyle::None {
        out.push(make_width(width));
    }
    out.push(make_style(s));
}

/// Keep positive relative font sizes (`em`, `%`, `smaller`/`larger`) so Lecto's `--r-font-size` slider scales text;
/// rewrite `rem` to `em` since EPUB `rem` targets the book root rather than the web app's `<html>`.
fn relative_font_size(sz: FontSize) -> Option<FontSize> {
    match sz {
        FontSize::Length(DimensionPercentage::Dimension(LengthValue::Em(v) | LengthValue::Rem(v)))
            if v.is_finite() && v > 0.0 =>
        {
            Some(FontSize::Length(DimensionPercentage::Dimension(LengthValue::Em(v))))
        }
        FontSize::Length(DimensionPercentage::Percentage(Percentage(p))) if p.is_finite() && p > 0.0 => {
            Some(sz)
        }
        FontSize::Relative(_) => Some(sz),
        _ => None,
    }
}

fn contains_monospace(fams: &[FontFamily<'_>]) -> bool {
    fams.iter().any(|f| match f {
        FontFamily::Generic(GenericFontFamily::Monospace | GenericFontFamily::UIMonospace) => true,
        FontFamily::FamilyName(name) => {
            let lower = name.to_css_string(PrinterOptions::default()).unwrap_or_default().to_ascii_lowercase();
            lower.contains("mono") || lower.contains("courier")
        }
        _ => false,
    })
}

/// Keep intentional block indents (quotes/epigraphs/poems); drop negative values and tiny page gutters.
fn is_intentional_indent(v: &LengthPercentageOrAuto) -> bool {
    let LengthPercentageOrAuto::LengthPercentage(lp) = v else { return false };
    match lp {
        DimensionPercentage::Dimension(LengthValue::Em(x) | LengthValue::Rem(x)) => *x >= 1.2,
        DimensionPercentage::Percentage(Percentage(p)) => *p >= 0.05,
        DimensionPercentage::Dimension(LengthValue::Px(px)) => *px >= 20.0,
        DimensionPercentage::Dimension(LengthValue::Pt(pt)) => *pt >= 15.0,
        _ => false,
    }
}

/// Keep scene-break top spacing (>= 1.4em); drop normal paragraph margins so `.lecto-pair` owns vertical rhythm.
fn is_section_top_margin(v: &LengthPercentageOrAuto) -> bool {
    matches!(
        v,
        LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
            LengthValue::Em(x) | LengthValue::Rem(x)
        )) if *x >= 1.4
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_scopes_prefixes_and_strips_dangerous_rules() {
        let raw = r#"
            @namespace h "http://www.w3.org/1999/xhtml";
            @import url("https://evil.test/steal.css");
            @page { margin: 5pt; }
            @font-face { font-family: "Evil"; src: url("evil.woff2"); }
            * { color: red !important; }
            :root { --x: 1; }
            body { margin: 2em; background: #fff !important; color: #000 !important; }
            body p.sub, .class_s4K-0 {
                font-size: 1.5em !important;
                font-weight: bold !important;
                font-style: italic;
                text-align: center;
                color: #222;
                background-image: url("https://evil.test/px.gif");
                position: fixed;
                line-height: 1.0;
                margin-top: 2.1em;
                margin-bottom: 0;
                margin-left: 1.563%;
                margin-right: 1.563%;
            }
            .quote { margin-left: 14.062%; margin-right: 14.062%; border-left: 2px solid #105A34; }
            .code { font-family: "Courier New", monospace; white-space: pre-wrap; font-size: 12px; }
            .fn { vertical-align: super; font-size: 0.65em; }
            blockquote > p.lead::first-letter { font-variant: small-caps; text-decoration: underline #f00; }
            @media print { .class_s4K-0 { font-weight: normal; } }
        "#;

        let out = sanitize_stylesheets([raw]);
        assert!(out.starts_with("@layer epub-publisher{"));
        assert!(out.contains(".lecto-reader-article p.epub-sub"));
        assert!(out.contains(".lecto-reader-article .epub-class_s4K-0"));
        assert!(out.contains("font-size:1.5em"));
        assert!(out.contains("font-weight:700") || out.contains("font-weight:bold"));
        assert!(out.contains("font-style:italic"));
        assert!(out.contains("text-align:center"));
        assert!(out.contains("margin-top:2.1em"));
        assert!(out.contains("margin-left:14.062%"));
        assert!(out.contains("border-left-width:2px"));
        assert!(out.contains("border-left-style:solid"));
        assert!(out.contains("font-family:monospace"));
        assert!(out.contains("white-space:pre-wrap"));
        assert!(out.contains("vertical-align:super"));
        assert!(out.contains("font-size:.65em") || out.contains("font-size:0.65em"));
        assert!(
            out.contains(".lecto-reader-article blockquote p.epub-lead:first-letter")
                || out.contains(".lecto-reader-article blockquote p.epub-lead::first-letter")
        );
        assert!(out.contains("text-decoration-line:underline"));

        for banned in [
            "!important", "@import", "@page", "@font-face", "@namespace", "url(", "evil.test",
            "position:fixed", "color:", "background", "line-height", "1.563%", "margin-bottom",
            "12px", "#105a34", "#105A34", "Courier", "@media print", "body", ":root",
        ] {
            assert!(!out.contains(banned), "leaked `{banned}` in:\n{out}");
        }
    }

    #[test]
    fn sanitizes_font_shorthand_and_inline_styles() {
        let style = sanitize_inline_style(
            "font: italic bold 1.3em/1.1 Georgia, serif !important; color: red; text-align: right; position: absolute",
        )
        .expect("should keep safe declarations");
        assert!(style.contains("font-style:italic"));
        assert!(style.contains("font-weight:700") || style.contains("font-weight:bold"));
        assert!(style.contains("font-size:1.3em"));
        assert!(style.contains("text-align:right"));
        for banned in ["!important", "color", "Georgia", "position", "1.1"] {
            assert!(!style.contains(banned), "leaked `{banned}` in: {style}");
        }

        assert!(sanitize_inline_style("color: red; background: url(x.png); position: fixed").is_none());
        assert!(sanitize_inline_style(r#"list-style: symbols(cyclic url("https://evil.test/px.gif"))"#).is_none());
    }

    #[test]
    fn enforces_flat_selector_allowlist_and_isolates_multiple_sheets() {
        let raw = r#"
            /*! license comment should not leak */
            ul.roman { list-style-type: lower-roman; }
            h3.normal { font-size: 1em; }
            ul.track { list-style-type: symbols(cyclic url("https://evil.test/px.gif")); }
            div:nth-child(1n of .lecto-tr[data-lecto-tr="1"]) { font-size: 2em; }
            .chapter > p:first-of-type { font-variant: small-caps; }
            h2 + p { font-weight: bold; }
            p[data-lecto-block] { font-style: italic; }
            button { font-weight: bold; }
            ::highlight(lecto-hl-yellow) { text-decoration: line-through; }
            html.calibre body.calibre1 p.calibre2 { font-style: italic; }
            body.calibre1 { margin-left: 2em; }
            blockquote div { font-style: italic; }
            div.quote { text-align: center; }
            td.clean { border: 2px solid transparent; }
        "#;

        let out = sanitize_stylesheets([raw]);
        assert!(out.contains("ul.epub-roman{list-style-type:lower-roman}"));
        assert!(out.contains("h3.epub-normal{font-size:1em}"));
        assert!(out.contains(".lecto-reader-article p.epub-calibre2{font-style:italic}"));
        assert!(out.contains("div.epub-quote{text-align:center}"));
        assert!(out.contains("td.epub-clean{border-style:none}"));

        for banned in [
            "license", "evil.test", "symbols(", "url(", "nth-child", "first-of-type",
            "h2", "data-lecto-block", "button", "highlight", "blockquote div", "calibre1", "2px",
        ] {
            assert!(!out.contains(banned), "leaked `{banned}` in:\n{out}");
        }

        let xpgt = "<?xml version=\"1.0\"?>\n<ade:template></ade:template>";
        let unclosed_comment = ".ok1 { font-weight: bold; } /* unclosed";
        let next_sheet = ".ok2 { font-style: italic; }";
        let multi = sanitize_stylesheets([xpgt, unclosed_comment, next_sheet]);
        assert!(multi.contains(".lecto-reader-article .epub-ok1"));
        assert!(multi.contains(".lecto-reader-article .epub-ok2"));
    }
}
