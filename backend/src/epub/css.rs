//! AST-based EPUB CSS sanitizer & scoper powered by `lightningcss`.
//!
//! - Parses linked chapter stylesheets, `<style>` blocks, and inline `style="..."` attributes.
//! - Strips `!important`, `@import`, `@font-face`, `@page`, `@keyframes`, `url()`, colors,
//!   backgrounds, positioning, fixed pixel font sizes, line-height overrides, and body gutters.
//! - Prefixes every EPUB class with `epub-` and scopes flat selectors under `.lecto-reader-article`,
//!   wrapped in `@layer epub-publisher` so Lecto's `@layer lecto-user` always wins.

use lightningcss::declaration::DeclarationBlock;
use lightningcss::media_query::MediaType;
use lightningcss::printer::Printer;
use lightningcss::properties::border::{BorderSideWidth, BorderStyle, BorderWidth, LineStyle};
use lightningcss::properties::font::{
    AbsoluteFontSize, FontFamily, FontSize, GenericFontFamily, VerticalAlign,
};
use lightningcss::properties::list::{CounterStyle, ListStyleType};
use lightningcss::properties::text::{Spacing, TextDecorationLine};
use lightningcss::properties::Property;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::selector::{Combinator, Component, PseudoElement, Selector, SelectorList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;
use lightningcss::values::color::CssColor;
use lightningcss::values::ident::Ident;
use lightningcss::values::length::{Length, LengthPercentage, LengthPercentageOrAuto, LengthValue};
use lightningcss::values::percentage::{DimensionPercentage, Percentage};
use lightningcss::vendor_prefix::VendorPrefix;

pub const EPUB_CLASS_PREFIX: &str = "epub-";
const SCOPE_CLASS: &str = "lecto-reader-article";

/// Returns true if `token` is a safe CSS class name (alphanumeric, `-`, or `_`).
pub fn is_safe_class_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

/// Sanitize and scope multiple chapter stylesheets/blocks independently into a single
/// `@layer epub-publisher { ... }` block so syntax errors in one file never corrupt subsequent sheets.
pub fn sanitize_stylesheets<'a>(sheets: impl IntoIterator<Item = &'a str>) -> String {
    let mut merged = String::new();
    for raw_css in sheets {
        let trimmed = raw_css.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(mut sheet) = StyleSheet::parse(
            trimmed,
            ParserOptions { error_recovery: true, ..Default::default() },
        ) else {
            continue;
        };
        let mut kept = Vec::new();
        collect_safe_rules(sheet.rules, &mut kept);
        if kept.is_empty() {
            continue;
        }
        sheet.rules = CssRuleList(kept);
        if let Ok(out) = sheet.to_css(PrinterOptions { minify: true, ..Default::default() }) {
            merged.push_str(&out.code);
        }
    }
    if merged.is_empty() { String::new() } else { format!("@layer epub-publisher{{{merged}}}") }
}

/// Sanitize and scope a single stylesheet into a `@layer epub-publisher { ... }` block.
pub fn sanitize_stylesheet(raw_css: &str) -> String {
    sanitize_stylesheets([raw_css])
}

/// Sanitize an inline `style="..."` attribute value using the same allowlist & `!important` stripping.
pub fn sanitize_inline_style(raw_style: &str) -> Option<String> {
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
    let mut out = String::new();
    let mut printer = Printer::new(&mut out, PrinterOptions { minify: true, ..Default::default() });
    decls.to_css(&mut printer).ok()?;
    (!out.is_empty()).then_some(out)
}

// ============================================================================
// Rule Filtering & Flat Selector Allowlist
// ============================================================================

fn collect_safe_rules<'i>(rules: CssRuleList<'i>, out: &mut Vec<CssRule<'i>>) {
    for rule in rules.0 {
        match rule {
            CssRule::Style(mut s) => {
                sanitize_declarations(&mut s.declarations);
                if s.declarations.declarations.is_empty() {
                    continue;
                }
                let scoped: Vec<Selector<'i>> = s.selectors.0.iter().filter_map(scope_selector).collect();
                if !scoped.is_empty() {
                    s.selectors = SelectorList::from_vec(scoped);
                    s.rules = CssRuleList(Vec::new());
                    out.push(CssRule::Style(s));
                }
            }
            // Keep unconditional `all`/`screen` media blocks; drop `print`, dark-mode hacks, etc.
            CssRule::Media(m) => {
                let matches_screen = m.query.media_queries.iter().any(|q| {
                    matches!(q.media_type, MediaType::All | MediaType::Screen)
                        && q.qualifier.is_none()
                        && q.condition.is_none()
                });
                if matches_screen {
                    collect_safe_rules(m.rules, out);
                }
            }
            _ => {}
        }
    }
}

fn scope_selector<'i>(sel: &Selector<'i>) -> Option<Selector<'i>> {
    let combinators: Vec<Combinator> = sel
        .iter_raw_match_order()
        .rev()
        .filter_map(|c| c.as_combinator())
        .collect();
    if combinators
        .iter()
        .any(|c| !matches!(c, Combinator::Descendant | Combinator::Child | Combinator::PseudoElement))
    {
        return None;
    }

    let mut compounds = Vec::new();
    for raw in sel.iter_raw_match_order().as_slice().split(|c| c.is_combinator()).rev() {
        let mut rewritten = Vec::with_capacity(raw.len());
        for comp in raw {
            if let Some(c) = rewrite_component(comp)? {
                rewritten.push(c);
            }
        }
        // Drop empty compounds and unqualified bare `div` selectors (which would match Lecto's `.lecto-*` wrappers).
        let is_bare_div = rewritten.iter().any(|c| {
            matches!(c, Component::LocalName(ln) if ln.lower_name.0.eq_ignore_ascii_case("div"))
        }) && !rewritten.iter().any(|c| matches!(c, Component::Class(_) | Component::ID(_)));
        if rewritten.is_empty() || is_bare_div {
            return None;
        }
        compounds.push(rewritten);
    }

    // Strip leading `html` / `body` compounds; standalone `html {}` / `body {}` is dropped.
    let mut comb_slice = combinators.as_slice();
    while compounds.first().is_some_and(|c| is_root_element_compound(c)) {
        compounds.remove(0);
        let (&first_comb, rest) = comb_slice.split_first()?;
        if !matches!(first_comb, Combinator::Descendant | Combinator::Child) {
            return None;
        }
        comb_slice = rest;
    }
    if compounds.is_empty() {
        return None;
    }

    let mut out = vec![
        Component::Class(Ident(SCOPE_CLASS.into())),
        Component::Combinator(Combinator::Descendant),
    ];
    for (idx, compound) in compounds.into_iter().enumerate() {
        out.extend(compound);
        if let Some(&comb) = comb_slice.get(idx) {
            // Normalize `>` to descendant ` ` so `blockquote > p` keeps matching inside `.lecto-pair > .lecto-orig`.
            out.push(Component::Combinator(if comb == Combinator::Child {
                Combinator::Descendant
            } else {
                comb
            }));
        }
    }
    Some(Selector::from(out))
}

fn is_root_element_compound(compound: &[Component<'_>]) -> bool {
    !compound.is_empty()
        && compound.iter().all(|c| {
            matches!(c, Component::LocalName(ln)
                if ln.lower_name.0.eq_ignore_ascii_case("html") || ln.lower_name.0.eq_ignore_ascii_case("body"))
        })
}

/// Flat selector component allowlist: tag names, `.class` (prefixed `epub-`), `#id`, and `::first-letter`/`::first-line`.
fn rewrite_component<'i>(comp: &Component<'i>) -> Option<Option<Component<'i>>> {
    match comp {
        Component::ExplicitAnyNamespace
        | Component::ExplicitNoNamespace
        | Component::DefaultNamespace(_)
        | Component::Namespace(_, _) => Some(None),

        Component::LocalName(ln) if !super::is_dropped_subtree_tag(&ln.lower_name.0.to_ascii_lowercase()) => {
            Some(Some(comp.clone()))
        }
        Component::ID(ident) if !ident.0.is_empty() => Some(Some(comp.clone())),
        Component::Class(ident) if is_safe_class_token(ident.0.as_ref()) => {
            Some(Some(Component::Class(Ident(format!("{EPUB_CLASS_PREFIX}{}", ident.0).into()))))
        }
        Component::PseudoElement(PseudoElement::FirstLetter | PseudoElement::FirstLine) => {
            Some(Some(comp.clone()))
        }
        _ => None,
    }
}

// ============================================================================
// Declaration Allowlist & Safe Value Clamping
// ============================================================================

fn sanitize_declarations<'i>(block: &mut DeclarationBlock<'i>) {
    let all: Vec<Property<'i>> = block
        .declarations
        .drain(..)
        .chain(block.important_declarations.drain(..))
        .collect();
    let mut clean = Vec::with_capacity(all.len());
    for prop in all {
        filter_property(prop, &mut clean);
    }
    block.declarations = clean;
}

fn push_opt<'i, T>(val: Option<T>, wrap: fn(T) -> Property<'i>, out: &mut Vec<Property<'i>>) {
    if let Some(v) = val {
        out.push(wrap(v));
    }
}

fn filter_property<'i>(prop: Property<'i>, out: &mut Vec<Property<'i>>) {
    match prop {
        p @ (Property::FontStyle(_)
        | Property::FontWeight(_)
        | Property::FontVariantCaps(_)
        | Property::TextTransform(_)
        | Property::TextAlign(_)
        | Property::WhiteSpace(_)
        | Property::ListStylePosition(_)) => out.push(p),

        Property::ListStyleType(lst) if is_safe_list_style_type(&lst) => {
            out.push(Property::ListStyleType(lst));
        }
        Property::ListStyle(ls) if is_safe_list_style_type(&ls.list_style_type) => {
            out.push(Property::ListStyleType(ls.list_style_type));
            out.push(Property::ListStylePosition(ls.position));
        }

        Property::VerticalAlign(va) => push_opt(sanitize_vertical_align(va), Property::VerticalAlign, out),
        Property::LetterSpacing(sp) => push_opt(sanitize_letter_spacing(sp), Property::LetterSpacing, out),
        Property::FontSize(sz) => push_opt(clamp_font_size(sz), Property::FontSize, out),

        Property::FontFamily(fams) if contains_monospace(&fams) => {
            out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
        }
        Property::Font(f) => {
            out.push(Property::FontStyle(f.style));
            out.push(Property::FontWeight(f.weight));
            out.push(Property::FontVariantCaps(f.variant_caps));
            push_opt(clamp_font_size(f.size), Property::FontSize, out);
            if contains_monospace(&f.family) {
                out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
            }
        }

        Property::TextDecoration(td, _) => emit_text_decoration(td.line, out),
        Property::TextDecorationLine(line, _) => emit_text_decoration(line, out),

        Property::MarginLeft(v) => push_opt(clamp_indent(v), Property::MarginLeft, out),
        Property::MarginRight(v) => push_opt(clamp_indent(v), Property::MarginRight, out),
        Property::MarginInlineStart(v) => push_opt(clamp_indent(v), Property::MarginInlineStart, out),
        Property::MarginInlineEnd(v) => push_opt(clamp_indent(v), Property::MarginInlineEnd, out),
        Property::MarginTop(v) => push_opt(clamp_section_top_margin(v), Property::MarginTop, out),
        Property::Margin(m) => {
            push_opt(clamp_section_top_margin(m.top), Property::MarginTop, out);
            push_opt(clamp_indent(m.left), Property::MarginLeft, out);
            push_opt(clamp_indent(m.right), Property::MarginRight, out);
        }
        Property::PaddingLeft(v) => push_opt(clamp_indent(v), Property::PaddingLeft, out),
        Property::PaddingRight(v) => push_opt(clamp_indent(v), Property::PaddingRight, out),
        Property::PaddingInlineStart(v) => push_opt(clamp_indent(v), Property::PaddingInlineStart, out),
        Property::PaddingInlineEnd(v) => push_opt(clamp_indent(v), Property::PaddingInlineEnd, out),
        Property::Padding(p) => {
            push_opt(clamp_indent(p.left), Property::PaddingLeft, out);
            push_opt(clamp_indent(p.right), Property::PaddingRight, out);
        }

        Property::Border(b) => {
            let style = effective_border_style(b.style, &b.color);
            if style != LineStyle::None
                && let Some(w) = clamp_border_width(b.width)
            {
                out.push(Property::BorderWidth(BorderWidth { top: w.clone(), right: w.clone(), bottom: w.clone(), left: w }));
            }
            out.push(Property::BorderStyle(BorderStyle { top: style, right: style, bottom: style, left: style }));
        }
        Property::BorderTop(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderTopWidth, Property::BorderTopStyle, out),
        Property::BorderBottom(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderBottomWidth, Property::BorderBottomStyle, out),
        Property::BorderLeft(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderLeftWidth, Property::BorderLeftStyle, out),
        Property::BorderRight(b) => emit_border_side(b.width, b.style, &b.color, Property::BorderRightWidth, Property::BorderRightStyle, out),
        Property::BorderTopWidth(w) => push_opt(clamp_border_width(w), Property::BorderTopWidth, out),
        Property::BorderBottomWidth(w) => push_opt(clamp_border_width(w), Property::BorderBottomWidth, out),
        Property::BorderLeftWidth(w) => push_opt(clamp_border_width(w), Property::BorderLeftWidth, out),
        Property::BorderRightWidth(w) => push_opt(clamp_border_width(w), Property::BorderRightWidth, out),
        Property::BorderWidth(bw) => {
            if let (Some(t), Some(r), Some(b), Some(l)) = (
                clamp_border_width(bw.top),
                clamp_border_width(bw.right),
                clamp_border_width(bw.bottom),
                clamp_border_width(bw.left),
            ) {
                out.push(Property::BorderWidth(BorderWidth { top: t, right: r, bottom: b, left: l }));
            }
        }
        p @ (Property::BorderStyle(_)
        | Property::BorderTopStyle(_)
        | Property::BorderBottomStyle(_)
        | Property::BorderLeftStyle(_)
        | Property::BorderRightStyle(_)) => out.push(p),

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
        push_opt(clamp_border_width(width), make_width, out);
    }
    out.push(make_style(s));
}

fn clamp_border_width(w: BorderSideWidth) -> Option<BorderSideWidth> {
    match w {
        BorderSideWidth::Thin | BorderSideWidth::Medium | BorderSideWidth::Thick => Some(w),
        BorderSideWidth::Length(Length::Value(lv)) => {
            let px = match lv {
                LengthValue::Px(v) => v,
                LengthValue::Pt(v) => v * (4.0 / 3.0),
                LengthValue::Em(v) | LengthValue::Rem(v) => v * 16.0,
                _ => return None,
            };
            (px.is_finite() && px >= 0.0)
                .then(|| BorderSideWidth::Length(Length::Value(LengthValue::Px(px.clamp(0.0, 4.0)))))
        }
        _ => None,
    }
}

fn clamp_font_size(sz: FontSize) -> Option<FontSize> {
    match sz {
        FontSize::Length(lp) => {
            let em = match lp {
                DimensionPercentage::Dimension(LengthValue::Em(v) | LengthValue::Rem(v)) => v,
                DimensionPercentage::Percentage(Percentage(p)) => p,
                _ => return None,
            };
            if !em.is_finite() || em <= 0.0 || (0.96..=1.04).contains(&em) {
                return None;
            }
            Some(FontSize::Length(DimensionPercentage::Dimension(LengthValue::Em(em.clamp(0.72, 2.2)))))
        }
        FontSize::Relative(r) => Some(FontSize::Relative(r)),
        FontSize::Absolute(a) => {
            let em = match a {
                AbsoluteFontSize::XXSmall | AbsoluteFontSize::XSmall | AbsoluteFontSize::Small => 0.84,
                AbsoluteFontSize::Medium => return None,
                AbsoluteFontSize::Large => 1.2,
                AbsoluteFontSize::XLarge => 1.45,
                AbsoluteFontSize::XXLarge | AbsoluteFontSize::XXXLarge => 1.75,
            };
            Some(FontSize::Length(DimensionPercentage::Dimension(LengthValue::Em(em))))
        }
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

fn sanitize_vertical_align(va: VerticalAlign) -> Option<VerticalAlign> {
    match va {
        VerticalAlign::Keyword(k) => Some(VerticalAlign::Keyword(k)),
        VerticalAlign::Length(lp) => {
            let em = match lp {
                LengthPercentage::Dimension(LengthValue::Em(v)) => v,
                LengthPercentage::Percentage(Percentage(p)) => p,
                _ => return None,
            };
            em.is_finite()
                .then(|| VerticalAlign::Length(LengthPercentage::Dimension(LengthValue::Em(em.clamp(-0.6, 0.8)))))
        }
    }
}

fn sanitize_letter_spacing(sp: Spacing) -> Option<Spacing> {
    match sp {
        Spacing::Normal => Some(Spacing::Normal),
        Spacing::Length(Length::Value(LengthValue::Em(v))) if v.is_finite() => {
            Some(Spacing::Length(Length::Value(LengthValue::Em(v.clamp(-0.06, 0.35)))))
        }
        _ => None,
    }
}

/// Keep intentional horizontal indentation (quotes/epigraphs/poems); drop tiny page gutters (< 1.2em or < 5%).
fn clamp_indent(v: LengthPercentageOrAuto) -> Option<LengthPercentageOrAuto> {
    let LengthPercentageOrAuto::LengthPercentage(lp) = v else { return None };
    let clamped = match lp {
        DimensionPercentage::Dimension(LengthValue::Em(x) | LengthValue::Rem(x)) if x.is_finite() && x >= 1.2 => {
            DimensionPercentage::Dimension(LengthValue::Em(x.min(4.0)))
        }
        DimensionPercentage::Percentage(Percentage(p)) if p.is_finite() && p >= 0.05 => {
            DimensionPercentage::Percentage(Percentage(p.min(0.18)))
        }
        DimensionPercentage::Dimension(LengthValue::Px(px)) if px.is_finite() && px >= 18.0 => {
            DimensionPercentage::Dimension(LengthValue::Em((px / 16.0).clamp(1.125, 4.0)))
        }
        DimensionPercentage::Dimension(LengthValue::Pt(pt)) if pt.is_finite() && pt >= 14.0 => {
            DimensionPercentage::Dimension(LengthValue::Em((pt / 12.0).clamp(1.125, 4.0)))
        }
        _ => return None,
    };
    Some(LengthPercentageOrAuto::LengthPercentage(clamped))
}

/// Keep significant top spacing (e.g. pseudo-subheadings `margin-top: 2em`), ignore small/zero paragraph margins.
fn clamp_section_top_margin(v: LengthPercentageOrAuto) -> Option<LengthPercentageOrAuto> {
    let LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
        LengthValue::Em(x) | LengthValue::Rem(x),
    )) = v
    else {
        return None;
    };
    (x.is_finite() && x >= 1.4).then(|| {
        LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(LengthValue::Em(x.min(2.4))))
    })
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

        let out = sanitize_stylesheet(raw);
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
        assert!(out.contains("font-size:.72em") || out.contains("font-size:0.72em"));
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
            ul.roman { list-style-type: lower-roman; }
            ul.track { list-style-type: symbols(cyclic url("https://evil.test/px.gif")); }
            div:nth-child(1n of .lecto-tr[data-lecto-tr="1"]) { font-size: 2em; }
            .chapter > p:first-of-type { font-variant: small-caps; }
            h2 + p { font-weight: bold; }
            p[data-lecto-block] { font-style: italic; }
            button { font-weight: bold; }
            ::highlight(lecto-hl-yellow) { text-decoration: line-through; }
            blockquote div { font-style: italic; }
            div.quote { text-align: center; }
            td.clean { border: 2px solid transparent; }
        "#;

        let out = sanitize_stylesheet(raw);
        assert!(out.contains("ul.epub-roman{list-style-type:lower-roman}"));
        assert!(out.contains("div.epub-quote{text-align:center}"));
        assert!(out.contains("td.epub-clean{border-style:none}"));

        for banned in [
            "evil.test", "symbols(", "url(", "nth-child", "first-of-type",
            "h2", "data-lecto-block", "button", "highlight", "blockquote div", "2px",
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
