//! AST-based EPUB CSS sanitizer & scoper powered by `lightningcss`.
//!
//! - Parses linked chapter stylesheets, `<style>` blocks, and inline `style="..."` attributes.
//! - Strips `!important`, `@import`, `@font-face`, `@page`, `@keyframes`, `url()`, colors,
//!   backgrounds, positioning, fixed pixel font sizes, line-height overrides, and body gutters.
//! - Prefixes every EPUB class with `epub-` and scopes all selectors under `.lecto-reader-article`,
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
use lightningcss::selector::{Combinator, Component, PseudoClass, PseudoElement, Selector, SelectorList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;
use lightningcss::values::color::CssColor;
use lightningcss::values::ident::Ident;
use lightningcss::values::length::{Length, LengthPercentage, LengthPercentageOrAuto, LengthValue};
use lightningcss::values::percentage::{DimensionPercentage, Percentage};
use lightningcss::vendor_prefix::VendorPrefix;

pub const EPUB_CLASS_PREFIX: &str = "epub-";
const SCOPE_CLASS: &str = "lecto-reader-article";
const MAX_CSS_INPUT_BYTES: usize = 512 * 1024;
const LECTO_WRAPPER_CLASSES: &[&str] = &[
    "lecto-pair",
    "lecto-child-pair",
    "lecto-orig",
    "lecto-tr",
    "lecto-inline-notes",
];

/// Returns true if `token` is a safe ASCII/Unicode CSS class name (no whitespace, quotes, or brackets).
pub fn is_safe_class_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
}

/// Sanitize and scope multiple chapter stylesheets/blocks independently into a single
/// `@layer epub-publisher { ... }` block so syntax errors or non-CSS payloads in one file
/// never corrupt subsequent stylesheets.
pub fn sanitize_stylesheets<'a>(sheets: impl IntoIterator<Item = &'a str>) -> String {
    let mut remaining_budget = MAX_CSS_INPUT_BYTES;
    let mut merged = String::new();

    for raw_css in sheets {
        if remaining_budget == 0 {
            break;
        }
        let trimmed = raw_css.trim();
        if trimmed.is_empty() {
            continue;
        }
        let capped = if trimmed.len() > remaining_budget {
            let cut = trimmed.floor_char_boundary(remaining_budget);
            &trimmed[..cut]
        } else {
            trimmed
        };
        remaining_budget = remaining_budget.saturating_sub(capped.len());

        let Ok(mut sheet) = StyleSheet::parse(
            capped,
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
        if let Ok(out) = sheet.to_css(PrinterOptions { minify: true, ..Default::default() })
            && !out.code.is_empty()
        {
            merged.push_str(&out.code);
        }
    }

    if merged.is_empty() {
        String::new()
    } else {
        format!("@layer epub-publisher{{{merged}}}")
    }
}

/// Sanitize and scope a chapter stylesheet into a single `@layer epub-publisher { ... }` block.
pub fn sanitize_stylesheet(raw_css: &str) -> String {
    sanitize_stylesheets([raw_css])
}

/// Sanitize an inline `style="..."` attribute value using the same allowlist & `!important` stripping.
pub fn sanitize_inline_style(raw_style: &str) -> Option<String> {
    let trimmed = raw_style.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return None;
    }
    let Ok(mut decls) = DeclarationBlock::parse_string(
        trimmed,
        ParserOptions { error_recovery: true, ..Default::default() },
    ) else {
        return None;
    };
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
// Rule Filtering & Selector Scoping
// ============================================================================

fn collect_safe_rules<'i>(rules: CssRuleList<'i>, out: &mut Vec<CssRule<'i>>) {
    for rule in rules.0 {
        match rule {
            CssRule::Style(mut s) => {
                sanitize_declarations(&mut s.declarations);
                if s.declarations.declarations.is_empty() {
                    continue;
                }
                if let Some(scoped) = scope_selector_list(&s.selectors) {
                    s.selectors = scoped;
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

fn scope_selector_list<'i>(list: &SelectorList<'i>) -> Option<SelectorList<'i>> {
    let scoped: Vec<Selector<'i>> = list.0.iter().filter_map(scope_selector).collect();
    (!scoped.is_empty()).then(|| SelectorList::from_vec(scoped))
}

fn scope_selector<'i>(sel: &Selector<'i>) -> Option<Selector<'i>> {
    let (mut compounds, mut combinators) = split_parse_order(sel, false)?;

    // Strip leading `html` / `body` compounds (e.g. `body p` -> `.lecto-reader-article p`).
    // Standalone `body {}` or `html {}` is dropped so publisher page margins/resets never hit the article shell.
    while let Some(first) = compounds.first() {
        if is_root_element_compound(first) {
            compounds.remove(0);
            if combinators.is_empty() {
                return None;
            }
            let comb = combinators.remove(0);
            if !matches!(comb, Combinator::Descendant | Combinator::Child) {
                return None;
            }
        } else {
            break;
        }
    }

    if compounds.is_empty() {
        return None;
    }

    let mut out = Vec::with_capacity(compounds.iter().map(Vec::len).sum::<usize>() + combinators.len() + 2);
    out.push(Component::Class(Ident(SCOPE_CLASS.into())));
    out.push(Component::Combinator(Combinator::Descendant));

    for (idx, compound) in compounds.into_iter().enumerate() {
        out.extend(compound);
        if let Some(&comb) = combinators.get(idx) {
            // Convert `>` to descendant ` ` so rules like `blockquote > p` keep matching
            // after Lecto wraps leaf blocks inside `.lecto-pair > .lecto-orig`.
            let normalized = if comb == Combinator::Child { Combinator::Descendant } else { comb };
            out.push(Component::Combinator(normalized));
        }
    }

    Some(Selector::from(out))
}

fn is_root_element_compound(compound: &[Component<'_>]) -> bool {
    !compound.is_empty()
        && compound.iter().all(|c| match c {
            Component::LocalName(ln) => {
                ln.lower_name.0.eq_ignore_ascii_case("html") || ln.lower_name.0.eq_ignore_ascii_case("body")
            }
            _ => false,
        })
}

fn split_parse_order<'i>(
    sel: &Selector<'i>,
    in_nested: bool,
) -> Option<(Vec<Vec<Component<'i>>>, Vec<Combinator>)> {
    let raw_compounds: Vec<&[Component<'i>]> = sel
        .iter_raw_match_order()
        .as_slice()
        .split(|c| c.is_combinator())
        .rev()
        .collect();
    let combinators: Vec<Combinator> = sel
        .iter_raw_match_order()
        .rev()
        .filter_map(|c| c.as_combinator())
        .collect();

    // Reject sibling (`+`, `~`) and shadow combinators because bilingual `.lecto-pair` wrapping
    // changes sibling adjacency between leaf blocks.
    if combinators
        .iter()
        .any(|c| !matches!(c, Combinator::Descendant | Combinator::Child | Combinator::PseudoElement))
    {
        return None;
    }

    let mut compounds = Vec::with_capacity(raw_compounds.len());
    for raw in raw_compounds {
        let mut rewritten = Vec::with_capacity(raw.len());
        for comp in raw {
            if let Some(c) = rewrite_component(comp)? {
                rewritten.push(c);
            }
        }
        if rewritten.is_empty() {
            return None;
        }

        // Prevent unqualified `div` selectors (e.g. `blockquote div`) from matching Lecto's
        // injected `.lecto-pair` / `.lecto-orig` / `.lecto-tr` wrapper `<div>`s.
        let has_div_tag = rewritten.iter().any(|c| {
            matches!(c, Component::LocalName(ln) if ln.lower_name.0.eq_ignore_ascii_case("div"))
        });
        let has_class_or_id = rewritten
            .iter()
            .any(|c| matches!(c, Component::Class(_) | Component::ID(_)));
        if has_div_tag && !has_class_or_id {
            if in_nested {
                return None;
            }
            let exclusions: Vec<Selector<'i>> = LECTO_WRAPPER_CLASSES
                .iter()
                .map(|&cls| Selector::from(Component::Class(Ident(cls.into()))))
                .collect();
            rewritten.push(Component::Negation(exclusions.into_boxed_slice()));
        }

        compounds.push(rewritten);
    }
    Some((compounds, combinators))
}

/// Strict selector component allowlist.
/// Returns `Some(Some(c))` to keep/rewrite, `Some(None)` to drop a benign namespace marker,
/// or `None` to reject the entire selector.
fn rewrite_component<'i>(comp: &Component<'i>) -> Option<Option<Component<'i>>> {
    match comp {
        // Drop namespace qualifiers because `@namespace` rules are stripped.
        Component::ExplicitAnyNamespace
        | Component::ExplicitNoNamespace
        | Component::DefaultNamespace(_)
        | Component::Namespace(_, _) => Some(None),

        Component::LocalName(ln) => {
            let tag = ln.lower_name.0.to_ascii_lowercase();
            if super::is_dropped_subtree_tag(&tag) {
                return None;
            }
            Some(Some(comp.clone()))
        }

        Component::ID(ident) => {
            (!ident.0.is_empty() && ident.0.len() <= 128).then(|| Some(comp.clone()))
        }

        Component::Class(ident) => {
            if !is_safe_class_token(ident.0.as_ref()) {
                return None;
            }
            let prefixed = format!("{EPUB_CLASS_PREFIX}{}", ident.0);
            Some(Some(Component::Class(Ident(prefixed.into()))))
        }

        Component::Empty => Some(Some(Component::Empty)),

        Component::NonTSPseudoClass(PseudoClass::Lang { .. } | PseudoClass::Dir { .. }) => {
            Some(Some(comp.clone()))
        }

        Component::PseudoElement(PseudoElement::FirstLetter | PseudoElement::FirstLine) => {
            Some(Some(comp.clone()))
        }

        Component::Negation(list) => Some(Some(Component::Negation(rewrite_nested_selectors(list)?))),
        Component::Is(list) => Some(Some(Component::Is(rewrite_nested_selectors(list)?))),
        Component::Where(list) => Some(Some(Component::Where(rewrite_nested_selectors(list)?))),
        Component::Any(vp, list) => Some(Some(Component::Any(*vp, rewrite_nested_selectors(list)?))),

        // Reject everything else: `*`, `:root`, `:host`, `:has()`, `[attr]`, `:first-child` /
        // `:nth-child` / `:nth-child(of ...)` (which misfire once blocks are wrapped in
        // `.lecto-pair > .lecto-orig`), `::highlight()`, and custom functional pseudos.
        _ => None,
    }
}

fn rewrite_nested_selectors<'i>(list: &[Selector<'i>]) -> Option<Box<[Selector<'i>]>> {
    let rewritten: Vec<Selector<'i>> = list
        .iter()
        .filter_map(|sel| {
            let (compounds, combinators) = split_parse_order(sel, true)?;
            let mut out = Vec::new();
            for (idx, compound) in compounds.into_iter().enumerate() {
                out.extend(compound);
                if let Some(&comb) = combinators.get(idx) {
                    let normalized = if comb == Combinator::Child { Combinator::Descendant } else { comb };
                    out.push(Component::Combinator(normalized));
                }
            }
            Some(Selector::from(out))
        })
        .collect();
    (!rewritten.is_empty()).then(|| rewritten.into_boxed_slice())
}

// ============================================================================
// Declaration Allowlist & Safe Value Clamping
// ============================================================================

fn sanitize_declarations<'i>(block: &mut DeclarationBlock<'i>) {
    // Strip `!important` by folding important_declarations into normal declarations.
    // Put important declarations last so author cascade order within the same rule is preserved.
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

fn filter_property<'i>(prop: Property<'i>, out: &mut Vec<Property<'i>>) {
    match prop {
        // Directly safe typographic properties
        p @ (Property::FontStyle(_)
        | Property::FontWeight(_)
        | Property::FontVariantCaps(_)
        | Property::TextTransform(_)
        | Property::TextAlign(_)
        | Property::WhiteSpace(_)
        | Property::ListStylePosition(_)) => out.push(p),

        // Only allow `none` and predefined counter keywords (blocks `symbols(url(...))`).
        Property::ListStyleType(lst) if is_safe_list_style_type(&lst) => {
            out.push(Property::ListStyleType(lst));
        }

        Property::ListStyle(ls) if is_safe_list_style_type(&ls.list_style_type) => {
            out.push(Property::ListStyleType(ls.list_style_type));
            out.push(Property::ListStylePosition(ls.position));
            // `ls.image` intentionally dropped to block `url(...)`.
        }

        Property::VerticalAlign(va) => {
            if let Some(safe) = sanitize_vertical_align(va) {
                out.push(Property::VerticalAlign(safe));
            }
        }

        Property::LetterSpacing(sp) => {
            if let Some(safe) = sanitize_letter_spacing(sp) {
                out.push(Property::LetterSpacing(safe));
            }
        }

        Property::FontSize(sz) => {
            if let Some(clamped) = clamp_font_size(sz) {
                out.push(Property::FontSize(clamped));
            }
        }

        // Only allow monospace font families so publisher body fonts never override reader font choice.
        Property::FontFamily(fams) if contains_monospace(&fams) => {
            out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
        }

        // Decompose `font:` shorthand: keep style/weight/caps/clamped-size/monospace, drop line-height & body fonts.
        Property::Font(f) => {
            out.push(Property::FontStyle(f.style));
            out.push(Property::FontWeight(f.weight));
            out.push(Property::FontVariantCaps(f.variant_caps));
            if let Some(clamped) = clamp_font_size(f.size) {
                out.push(Property::FontSize(clamped));
            }
            if contains_monospace(&f.family) {
                out.push(Property::FontFamily(vec![FontFamily::Generic(GenericFontFamily::Monospace)]));
            }
        }

        // Keep underline/line-through/overline, strip hardcoded decoration color and blink.
        Property::TextDecoration(td, _) => {
            let line = td.line & (TextDecorationLine::Underline | TextDecorationLine::LineThrough | TextDecorationLine::Overline);
            if !line.is_empty() || td.line.is_empty() {
                out.push(Property::TextDecorationLine(line, VendorPrefix::None));
            }
        }
        Property::TextDecorationLine(line, _) => {
            let safe = line & (TextDecorationLine::Underline | TextDecorationLine::LineThrough | TextDecorationLine::Overline);
            if !safe.is_empty() || line.is_empty() {
                out.push(Property::TextDecorationLine(safe, VendorPrefix::None));
            }
        }

        // Horizontal indents (quotes, epigraphs, poems) & large top section spacers.
        // Drop `margin-bottom: 0` / small body gutters (e.g. `1.563%`) so Lecto's paragraph rhythm stays intact.
        Property::MarginLeft(v) => if let Some(c) = clamp_indent(v) { out.push(Property::MarginLeft(c)); }
        Property::MarginRight(v) => if let Some(c) = clamp_indent(v) { out.push(Property::MarginRight(c)); }
        Property::MarginInlineStart(v) => if let Some(c) = clamp_indent(v) { out.push(Property::MarginInlineStart(c)); }
        Property::MarginInlineEnd(v) => if let Some(c) = clamp_indent(v) { out.push(Property::MarginInlineEnd(c)); }
        Property::MarginTop(v) => if let Some(c) = clamp_section_top_margin(v) { out.push(Property::MarginTop(c)); }
        Property::Margin(m) => {
            if let Some(c) = clamp_section_top_margin(m.top) { out.push(Property::MarginTop(c)); }
            if let Some(c) = clamp_indent(m.left) { out.push(Property::MarginLeft(c)); }
            if let Some(c) = clamp_indent(m.right) { out.push(Property::MarginRight(c)); }
        }
        Property::PaddingLeft(v) => if let Some(c) = clamp_indent(v) { out.push(Property::PaddingLeft(c)); }
        Property::PaddingRight(v) => if let Some(c) = clamp_indent(v) { out.push(Property::PaddingRight(c)); }
        Property::PaddingInlineStart(v) => if let Some(c) = clamp_indent(v) { out.push(Property::PaddingInlineStart(c)); }
        Property::PaddingInlineEnd(v) => if let Some(c) = clamp_indent(v) { out.push(Property::PaddingInlineEnd(c)); }
        Property::Padding(p) => {
            if let Some(c) = clamp_indent(p.left) { out.push(Property::PaddingLeft(c)); }
            if let Some(c) = clamp_indent(p.right) { out.push(Property::PaddingRight(c)); }
        }

        // Borders: keep width (clamped <= 4px) + style, strip hardcoded colors so theme hairline color applies.
        // Explicit `transparent` borders become `none` so spacer/borderless-table borders do not turn visible.
        Property::Border(b) => {
            let style = if is_transparent_color(&b.color) { LineStyle::None } else { b.style };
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
        Property::BorderTopWidth(w) => if let Some(c) = clamp_border_width(w) { out.push(Property::BorderTopWidth(c)); }
        Property::BorderBottomWidth(w) => if let Some(c) = clamp_border_width(w) { out.push(Property::BorderBottomWidth(c)); }
        Property::BorderLeftWidth(w) => if let Some(c) = clamp_border_width(w) { out.push(Property::BorderLeftWidth(c)); }
        Property::BorderRightWidth(w) => if let Some(c) = clamp_border_width(w) { out.push(Property::BorderRightWidth(c)); }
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

        // Drop everything else: colors, backgrounds, positioning, floats, fixed dimensions,
        // line-height, text-indent, z-index, overflow, opacity, url(), custom/unparsed properties.
        _ => {}
    }
}

fn is_safe_list_style_type(lst: &ListStyleType<'_>) -> bool {
    matches!(lst, ListStyleType::None | ListStyleType::CounterStyle(CounterStyle::Predefined(_)))
}

fn is_transparent_color(color: &CssColor) -> bool {
    matches!(color, CssColor::RGBA(rgba) if rgba.alpha == 0)
}

fn emit_border_side<'i>(
    width: BorderSideWidth,
    style: LineStyle,
    color: &CssColor,
    make_width: fn(BorderSideWidth) -> Property<'i>,
    make_style: fn(LineStyle) -> Property<'i>,
    out: &mut Vec<Property<'i>>,
) {
    let effective_style = if is_transparent_color(color) { LineStyle::None } else { style };
    if effective_style != LineStyle::None
        && let Some(w) = clamp_border_width(width)
    {
        out.push(make_width(w));
    }
    out.push(make_style(effective_style));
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
            if !px.is_finite() || px < 0.0 {
                return None;
            }
            Some(BorderSideWidth::Length(Length::Value(LengthValue::Px(px.clamp(0.0, 4.0)))))
        }
        _ => None,
    }
}

fn clamp_font_size(sz: FontSize) -> Option<FontSize> {
    match sz {
        FontSize::Length(lp) => {
            let em = match lp {
                DimensionPercentage::Dimension(LengthValue::Em(v))
                | DimensionPercentage::Dimension(LengthValue::Rem(v)) => v,
                DimensionPercentage::Percentage(Percentage(p)) => p,
                _ => return None, // drop absolute px/pt/mm font sizes
            };
            if !em.is_finite() || em <= 0.0 {
                return None;
            }
            // Ignore no-op ~1em sizes so Lecto's base font size rules stay clean.
            if (0.96..=1.04).contains(&em) {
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
            lower.contains("mono")
                || lower.contains("courier")
                || lower.contains("consolas")
                || lower.contains("menlo")
                || lower.contains("fira code")
                || lower.contains("jetbrains")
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
            if !em.is_finite() {
                return None;
            }
            Some(VerticalAlign::Length(LengthPercentage::Dimension(LengthValue::Em(em.clamp(-0.6, 0.8)))))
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
    match lp {
        DimensionPercentage::Dimension(LengthValue::Em(x))
        | DimensionPercentage::Dimension(LengthValue::Rem(x))
            if x.is_finite() && x >= 1.2 =>
        {
            Some(LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
                LengthValue::Em(x.min(4.0)),
            )))
        }
        DimensionPercentage::Percentage(Percentage(p)) if p.is_finite() && p >= 0.05 => {
            Some(LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Percentage(
                Percentage(p.min(0.18)),
            )))
        }
        DimensionPercentage::Dimension(LengthValue::Px(px)) if px.is_finite() && px >= 18.0 => {
            let em = (px / 16.0).clamp(1.125, 4.0);
            Some(LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
                LengthValue::Em(em),
            )))
        }
        DimensionPercentage::Dimension(LengthValue::Pt(pt)) if pt.is_finite() && pt >= 14.0 => {
            let em = (pt / 12.0).clamp(1.125, 4.0);
            Some(LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
                LengthValue::Em(em),
            )))
        }
        _ => None,
    }
}

/// Keep significant top spacing (e.g. pseudo-subheadings `margin-top: 2em`), ignore small/zero paragraph margins.
fn clamp_section_top_margin(v: LengthPercentageOrAuto) -> Option<LengthPercentageOrAuto> {
    let LengthPercentageOrAuto::LengthPercentage(lp) = v else { return None };
    match lp {
        DimensionPercentage::Dimension(LengthValue::Em(x))
        | DimensionPercentage::Dimension(LengthValue::Rem(x))
            if x.is_finite() && x >= 1.4 =>
        {
            Some(LengthPercentageOrAuto::LengthPercentage(DimensionPercentage::Dimension(
                LengthValue::Em(x.min(2.4)),
            )))
        }
        _ => None,
    }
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
            blockquote > p:not(.plain) { font-variant: small-caps; text-decoration: underline #f00; }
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
        assert!(out.contains("font-size:.72em") || out.contains("font-size:0.72em")); // clamped from 0.65em
        assert!(out.contains(".lecto-reader-article blockquote p:not(.epub-plain)"));
        assert!(out.contains("text-decoration-line:underline"));

        for banned in [
            "!important",
            "@import",
            "@page",
            "@font-face",
            "@namespace",
            "url(",
            "evil.test",
            "position:fixed",
            "color:",
            "background",
            "line-height",
            "1.563%",
            "margin-bottom",
            "12px",
            "#105a34",
            "#105A34",
            "Courier",
            "@media print",
            "body",
            ":root",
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
    fn blocks_symbols_url_structural_pseudos_and_protects_lecto_wrappers() {
        let raw = r#"
            ul.roman { list-style-type: lower-roman; }
            ul.track { list-style-type: symbols(cyclic url("https://evil.test/px.gif")); }
            div:nth-child(1n of .lecto-tr[data-lecto-tr="1"]) { font-size: 2em; }
            .chapter > p:first-of-type { font-variant: small-caps; }
            .chapter p:first-child::first-letter { font-size: 2em; }
            h2 + p { font-weight: bold; }
            p[data-lecto-block] { font-style: italic; }
            button { font-weight: bold; }
            ::highlight(lecto-hl-yellow) { text-decoration: line-through; }
            blockquote div { font-style: italic; }
            div.quote { text-align: center; }
            p:not(div) { font-weight: bold; }
            td.clean { border: 2px solid transparent; border-top: 1px solid rgba(0, 0, 0, 0); }
        "#;

        let out = sanitize_stylesheet(raw);
        assert!(out.contains("ul.epub-roman{list-style-type:lower-roman}"));
        assert!(out.contains("div.epub-quote{text-align:center}"));
        assert!(out.contains(
            "blockquote div:not(.lecto-pair,.lecto-child-pair,.lecto-orig,.lecto-tr,.lecto-inline-notes){font-style:italic}"
        ));
        assert!(out.contains("td.epub-clean{border-style:none}") || out.contains("border-top-style:none"));

        for banned in [
            "evil.test",
            "symbols(",
            "url(",
            "nth-child",
            "first-of-type",
            "first-child",
            "h2",
            "data-lecto-block",
            "button",
            "highlight",
            ":not(div)",
            "2px",
        ] {
            assert!(!out.contains(banned), "leaked `{banned}` in:\n{out}");
        }
    }

    #[test]
    fn isolates_multiple_stylesheets_across_malformed_xml_or_comments() {
        let xpgt = "<?xml version=\"1.0\"?>\n<ade:template xmlns=\"http://www.w3.org/1999/xhtml\"></ade:template>";
        let unclosed_comment = ".ok1 { font-weight: bold; } /* unclosed comment at EOF";
        let next_sheet = ".ok2 { font-style: italic; }";

        let out = sanitize_stylesheets([xpgt, unclosed_comment, next_sheet]);
        assert!(out.contains(".lecto-reader-article .epub-ok1"));
        assert!(out.contains(".lecto-reader-article .epub-ok2"));
    }
}
