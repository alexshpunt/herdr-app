//! The styling engine behind the script's fluent chain.
//!
//! The script writes exactly what Rust writes — `v_flex():size_full():bg("surface"):p(12)`
//! — so this module has to answer one question for any method name a script
//! calls: is it a style method, and if so how is it applied to a
//! [`StyleRefinement`]?
//!
//! There are two answers, and they exist for different reasons:
//!
//! * **No-argument methods** come from GPUI's inspector reflection
//!   (`gpui_base::styled_ext_reflection_methods` and
//!   `gpui::styled_reflection::methods`). `FunctionReflection::invoke` only
//!   takes a receiver, so reflection covers precisely the `fn(self) -> Self`
//!   style methods — hundreds of names (`flex_col`, `items_center`, `gap_2`,
//!   `rounded_md`, `text_sm`, `size_full`, …) obtained with zero maintenance.
//!   When upstream GPUI adds one, the script gets it for free. They are addressed by a
//!   `u16` index so the spec arena can record a style call in two bytes instead
//!   of a string.
//! * **Methods that take arguments** cannot be reflected and are bound by hand
//!   in [`apply_param`]. This is the only hand-maintained list in the module,
//!   and it is deliberately small: about forty names.
//!
//! Both halves feed [`suggest`], because a mistyped style name must be visible
//! at the call site rather than as a silently ignored no-op — see §13.2 of
//! `docs/gpui-shell.md`.
//!
//! # Availability
//!
//! Reflection lives behind `#[cfg(any(feature = "inspector", debug_assertions))]`
//! in both `gpui-base` and `gpui`. `crates/shell` enables `gpui-base/inspector`
//! (which forwards to `gpui/inspector`), so the table is populated in release
//! builds too. [`tests::the_reflection_table_is_populated`] is the assertion
//! that keeps it that way; run it with `--release` in CI.
//!
//! # Storage
//!
//! `FunctionReflection<StyleRefinement>` is `Copy` and holds only a `&'static
//! str`, a plain `fn` pointer and a `PhantomData`, so it is `Send + Sync` and a
//! `static OnceLock` works — no thread-local fallback is needed. That matters
//! because `nullary_name` is called from `SpecArena::debug_tree`, which runs in
//! tests without a GPUI `App`.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::error::{Result as ShellResult, ShellError};
use gpui::inspector_reflection::FunctionReflection;
use gpui::{
    AbsoluteLength, DefiniteLength, FontWeight, Length, StyleRefinement, Styled, relative, rems,
};
use gpui_base::StyledExt as _;

use crate::value::Bridged;

/// Style methods that take arguments, in the order they are documented.
///
/// Hand-maintained because reflection cannot reach them. The array is also the
/// interning source: [`param_style_name`] hands back a `&'static str` from here
/// so the spec arena can store a name without allocating.
///
/// Deliberately **not** bound, and why:
///
/// * `shadow` — takes a `Vec<BoxShadow>`; the `shadow_*` presets are nullary and
///   already reflected, and a real shadow API belongs with the animation and
///   token work in §13.5 rather than as a positional argument list.
/// * `cursor`, `text_align`, `text_overflow` — take GPUI enums. They need an
///   enum-name mapping of their own; every variant already has a nullary form
///   (`cursor_pointer`, `text_center`, …). `font_weight` is bound separately
///   because GPUI deliberately represents it as a numeric value.
/// * `scrollbar_width` — meaningful only together with overflow configuration
///   that the shell does not expose yet.
///
/// `text_bg`, `min_size` and `max_size` are bound even though the design doc
/// does not name them: they are the same one-line shape as their neighbours and
/// leaving them out would be an arbitrary hole in the surface.
/// Style methods that take an argument, with the sentence the declarations show.
///
/// The description is written here rather than reflected because these methods
/// are bound by hand — reflection reaches no-argument methods only — so there is
/// no upstream doc string to read. Keeping it beside the name is what makes a
/// description that stops matching visible in the same diff as the change.
///
/// Which length type each one accepts is *not* written down: it is probed from
/// the code that enforces it (`argument_of` in `crate::typings`), so the two can
/// never disagree.
const PARAM_STYLES: &[(&str, &str)] = &[
    // Size — `Length`, so `"auto"` is accepted.
    ("w", "Sets the width."),
    ("h", "Sets the height."),
    ("size", "Sets the width and the height together."),
    ("min_w", "Sets the minimum width."),
    ("min_h", "Sets the minimum height."),
    ("min_size", "Sets the minimum width and height together."),
    ("max_w", "Sets the maximum width."),
    ("max_h", "Sets the maximum height."),
    ("max_size", "Sets the maximum width and height together."),
    // Padding — `DefiniteLength`.
    ("p", "Sets the padding on all four sides."),
    ("px", "Sets the padding on the left and right."),
    ("py", "Sets the padding on the top and bottom."),
    ("pt", "Sets the padding on the top."),
    ("pb", "Sets the padding on the bottom."),
    ("pl", "Sets the padding on the left."),
    ("pr", "Sets the padding on the right."),
    // Margin — `Length`.
    ("m", "Sets the margin on all four sides."),
    ("mx", "Sets the margin on the left and right."),
    ("my", "Sets the margin on the top and bottom."),
    ("mt", "Sets the margin on the top."),
    ("mb", "Sets the margin on the bottom."),
    ("ml", "Sets the margin on the left."),
    ("mr", "Sets the margin on the right."),
    // Position — `Length`.
    ("inset", "Sets all four offsets of a positioned element."),
    ("top", "Sets the top offset of a positioned element."),
    ("bottom", "Sets the bottom offset of a positioned element."),
    ("left", "Sets the left offset of a positioned element."),
    ("right", "Sets the right offset of a positioned element."),
    // Flex.
    ("gap", "Sets the gap between children on both axes."),
    (
        "gap_x",
        "Sets the gap between children along the main axis.",
    ),
    (
        "gap_y",
        "Sets the gap between children along the cross axis.",
    ),
    (
        "flex_grow",
        "Sets how much of the free space this child takes.",
    ),
    (
        "flex_shrink",
        "Sets how readily this child gives space back.",
    ),
    (
        "flex_basis",
        "Sets the size this child starts from before growing or shrinking.",
    ),
    // Paint.
    ("bg", "Sets the background colour."),
    (
        "text_color",
        "Sets the text colour, which children inherit.",
    ),
    (
        "text_bg",
        "Sets the background painted behind the text itself.",
    ),
    ("text_size", "Sets the font size."),
    (
        "text_ellipsis_fit",
        "Fits plain single-line text with an end ellipsis in its final width, leaving the given pixel reserve. If no prefix fits, paints no text.",
    ),
    ("font_family", "Sets the font family."),
    (
        "font_weight",
        "Sets the font weight to a number between 100 and 900.",
    ),
    (
        "line_height",
        "Sets the line height. A bare number is a multiplier (`1.45`), not pixels; a string is a length.",
    ),
    (
        "opacity",
        "Sets the opacity of the element and everything in it, from 0 to 1.",
    ),
    // Border and radius — `AbsoluteLength`.
    (
        "border",
        "Sets the border width on all four sides. Draws nothing without a colour.",
    ),
    ("border_t", "Sets the border width on the top."),
    ("border_b", "Sets the border width on the bottom."),
    ("border_l", "Sets the border width on the left."),
    ("border_r", "Sets the border width on the right."),
    ("border_x", "Sets the border width on the left and right."),
    ("border_y", "Sets the border width on the top and bottom."),
    (
        "border_color",
        "Sets the border colour. Draws nothing without a width.",
    ),
    ("rounded", "Sets the corner radius on all four corners."),
    (
        "rounded_t",
        "Sets the corner radius on the two top corners.",
    ),
    (
        "rounded_b",
        "Sets the corner radius on the two bottom corners.",
    ),
    (
        "rounded_l",
        "Sets the corner radius on the two left corners.",
    ),
    (
        "rounded_r",
        "Sets the corner radius on the two right corners.",
    ),
    (
        "rounded_tl",
        "Sets the corner radius on the top-left corner.",
    ),
    (
        "rounded_tr",
        "Sets the corner radius on the top-right corner.",
    ),
    (
        "rounded_bl",
        "Sets the corner radius on the bottom-left corner.",
    ),
    (
        "rounded_br",
        "Sets the corner radius on the bottom-right corner.",
    ),
];

/// The reflected no-argument style methods, plus their name index.
/// No-argument style methods that reflection does not reach.
///
/// `gpui-base` generates its font-weight helpers with a macro, and the
/// reflection pass does not see macro-expanded trait methods, so the whole
/// `font_*` family would otherwise be missing from the script surface. These
/// are appended after the reflected table and addressed by the same `u16`.
type NullaryFn = fn(StyleRefinement) -> StyleRefinement;

const EXTRA_NULLARY: &[(&str, NullaryFn)] = &[
    ("font_thin", |style| style.font_thin()),
    ("font_extralight", |style| style.font_extralight()),
    ("font_light", |style| style.font_light()),
    ("font_normal", |style| style.font_normal()),
    ("font_medium", |style| style.font_medium()),
    ("font_semibold", |style| style.font_semibold()),
    ("font_bold", |style| style.font_bold()),
    ("font_extrabold", |style| style.font_extrabold()),
    ("font_black", |style| style.font_black()),
    ("tabular_numbers", |style| {
        static TABULAR: std::sync::LazyLock<gpui::FontFeatures> = std::sync::LazyLock::new(|| {
            gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
        });
        style.font_features(TABULAR.clone())
    }),
];

struct StyleTable {
    /// Indexed by the `u16` stored in `SpecOp::NullaryStyle`.
    nullary: Vec<FunctionReflection<StyleRefinement>>,
    nullary_fast: Vec<Option<fn(&mut StyleRefinement)>>,
    by_name: HashMap<&'static str, u16>,
}

fn table() -> &'static StyleTable {
    static TABLE: OnceLock<StyleTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let nullary: Vec<_> = [
            gpui_base::styled_ext_reflection_methods::<StyleRefinement>(),
            gpui::styled_reflection::methods::<StyleRefinement>(),
        ]
        .into_iter()
        .flatten()
        .collect();

        // Both traits are in scope on `StyleRefinement`, so a name can appear
        // twice; the first wins, matching Rust's own inherent-before-extension
        // resolution closely enough for a diagnostic table.
        let mut by_name = HashMap::with_capacity(nullary.len() + EXTRA_NULLARY.len());
        for (index, method) in nullary.iter().enumerate() {
            by_name.entry(method.name).or_insert(index as u16);
        }
        for (offset, (name, _)) in EXTRA_NULLARY.iter().enumerate() {
            by_name
                .entry(*name)
                .or_insert((nullary.len() + offset) as u16);
        }

        let nullary_fast = nullary
            .iter()
            .map(|method| direct_nullary(method.name))
            .collect();
        StyleTable { nullary, nullary_fast, by_name }
    })
}

/// Builds the reflection table once, so the first script call does not pay for it.
///
/// Idempotent: every accessor in this module initializes on demand anyway, and
/// `nullary_name` in particular is reached from `SpecArena::debug_tree` in tests
/// that never call [`init`].
pub fn init() {
    let _ = table();
}

/// Index of a no-argument style method, if the name is one.
///
/// The dispatcher calls this first: reflection is the larger and cheaper half of
/// the surface, and an index costs the spec arena two bytes per recorded call.
pub fn nullary_index(name: &str) -> Option<u16> {
    table().by_name.get(name).copied()
}

/// Every no-argument style name with the index that records it.
///
/// The prelude binds one prototype method per entry and closes over the index,
/// so recording `items_center()` sends two integers across the boundary rather
/// than a method name that would have to be resolved back to this table on
/// arrival. Sorted, so the bound surface does not depend on the iteration order
/// of a `HashMap`.
pub fn nullary_styles() -> Vec<(&'static str, u16)> {
    let mut named: Vec<_> = table()
        .by_name
        .iter()
        .map(|(name, index)| (*name, *index))
        .collect();
    named.sort_unstable();
    named
}

/// Every style name that takes an argument, in the order [`param_style_at`]
/// addresses them.
pub fn param_styles() -> impl Iterator<Item = &'static str> {
    PARAM_STYLES.iter().map(|(name, _)| *name)
}

/// The interned name at a position previously handed to the prelude by
/// [`param_styles`].
pub fn param_style_at(index: usize) -> Option<&'static str> {
    PARAM_STYLES.get(index).map(|(name, _)| *name)
}

/// Name for an index previously returned by [`nullary_index`].
///
/// Never panics — spec debug dumps must stay printable even when handed a stale
/// index from an earlier render pass.
pub fn nullary_name(index: u16) -> &'static str {
    let table = table();
    if let Some(method) = table.nullary.get(index as usize) {
        return method.name;
    }
    EXTRA_NULLARY
        .get(index as usize - table.nullary.len())
        .map(|(name, _)| *name)
        .unwrap_or("<unknown style>")
}

/// GPUI's own documentation for a style method, when the reflection carries it.
///
/// The declarations in [`crate::typings`] emit this rather than a hand-written
/// description, for the same reason the method list itself is reflected: a
/// sentence transcribed from upstream is a sentence that can quietly stop being
/// true. `EXTRA_NULLARY` and the parametric styles are named here rather than
/// reflected, so they have none — which is honest, and better than inventing
/// one.
pub fn documentation(name: &str) -> Option<&'static str> {
    if let Some((_, description)) = PARAM_STYLES
        .iter()
        .find(|(candidate, _)| *candidate == name)
    {
        return Some(description);
    }
    if let Some((_, description)) = EXTRA_NULLARY_DOCS
        .iter()
        .find(|(candidate, _)| *candidate == name)
    {
        return Some(description);
    }

    let table = table();
    let index = *table.by_name.get(name)? as usize;
    table.nullary.get(index)?.documentation
}

/// Hand-bound styles that reflection has no documentation for.
const EXTRA_NULLARY_DOCS: &[(&str, &str)] = &[
    ("font_thin", "Sets the font weight to thin (100)."),
    (
        "font_extralight",
        "Sets the font weight to extra light (200).",
    ),
    ("font_light", "Sets the font weight to light (300)."),
    ("font_normal", "Sets the font weight to normal (400)."),
    ("font_medium", "Sets the font weight to medium (500)."),
    ("font_semibold", "Sets the font weight to semibold (600)."),
    ("font_bold", "Sets the font weight to bold (700)."),
    (
        "font_extrabold",
        "Sets the font weight to extra bold (800).",
    ),
    ("font_black", "Sets the font weight to black (900)."),
    (
        "tabular_numbers",
        "Requests equal-width digits in fonts that support OpenType tabular figures.",
    ),
];

/// Applies a no-argument style method.
///
/// An out-of-range index is a no-op rather than a panic, for the same reason
/// [`nullary_name`] is total.
#[cfg(test)]
pub fn apply_nullary(index: u16, mut refinement: StyleRefinement) -> StyleRefinement {
    refine_nullary(index, &mut refinement);
    refinement
}

pub(crate) fn refine_nullary(index: u16, refinement: &mut StyleRefinement) {
    let table = table();
    let index = index as usize;
    if let Some(method) = table.nullary.get(index) {
        if let Some(direct) = table.nullary_fast[index] {
            direct(refinement);
        } else {
            *refinement = method.invoke(std::mem::take(refinement));
        }
    } else if let Some((_, apply)) = EXTRA_NULLARY.get(index - table.nullary.len()) {
        *refinement = apply(std::mem::take(refinement));
    }
}

// Reflection boxes the receiver and result. Keep its discovery and fall back
// to it for uncommon methods, but dispatch common list-row operations on the
// existing style. Both paths use the same GPUI methods.
fn direct_nullary(name: &str) -> Option<fn(&mut StyleRefinement)> {
    macro_rules! direct {
        ($($method:ident),* $(,)?) => {
            match name {
                $(stringify!($method) => Some(|style| { RefinementMut(style).$method(); }),)*
                _ => None,
            }
        };
    }
    direct!(
        absolute, relative, flex, flex_row, flex_col, flex_none, flex_1,
        w_full, h_full, size_full, min_w_0, min_h_0, inset_0, top_0, left_0,
        bottom_0, right_0, items_center, items_start, justify_center,
        justify_start, rounded_full, border_1, border_2, overflow_hidden,
        whitespace_nowrap, whitespace_normal, truncate, cursor_pointer,
    )
}

/// Returns the interned name if `name` is a style method that takes arguments.
///
/// Returning `&'static str` is the point: the spec arena stores the name by
/// reference, so recording `:bg("surface")` allocates nothing for the method
/// name itself.
pub fn param_style_name(name: &str) -> Option<&'static str> {
    PARAM_STYLES
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(name, _)| *name)
}

/// Applies a style method that takes arguments.
///
/// Coercion is never reimplemented here: numbers become pixels and strings
/// become colors through [`Bridged`], so `:p(12)` and `:bg("#ff0000")` mean the
/// same thing everywhere. The only conversion local to this module is the
/// length grammar (`"auto"`, `"50%"`, `"12px"`, `"1rem"`), which exists because
/// `Bridged` has no length concept beyond bare pixels.
pub fn apply_param(
    name: &str,
    args: &[Bridged],
    mut refinement: StyleRefinement,
) -> ShellResult<StyleRefinement> {
    refine_param(name, args, &mut refinement)?;
    Ok(refinement)
}

struct RefinementMut<'a>(&'a mut StyleRefinement);

impl Styled for RefinementMut<'_> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0
    }
}

/// Apply a validated operation without cloning the partially built style.
/// A rejected argument leaves the existing refinement unchanged.
pub(crate) fn refine_param(
    name: &str,
    args: &[Bridged],
    refinement: &mut StyleRefinement,
) -> ShellResult<()> {
    let refinement = RefinementMut(refinement);
    let first = || {
        args.first().ok_or_else(|| {
            ShellError::runtime(format!("`{name}` expects at least 1 argument(s), got 0"))
        })
    };
    /// Reads argument 0 as a `Length` (`"auto"` allowed).
    macro_rules! length {
        () => {
            length(first()?, name)?
        };
    }
    /// Reads argument 0 as a `DefiniteLength` (`"auto"` rejected).
    macro_rules! definite {
        () => {
            definite_length(first()?, name)?
        };
    }
    /// Reads argument 0 as an `AbsoluteLength` (percentages rejected).
    macro_rules! absolute {
        () => {
            absolute_length(first()?, name)?
        };
    }
    /// Reads argument 0 as a color, via token name or `#rrggbb`.
    macro_rules! color {
        () => {
            first()?.as_color()?
        };
    }
    /// Reads argument 0 as a bare number.
    macro_rules! number {
        () => {
            first()?.as_f32()?
        };
    }

    match name {
        "w" => refinement.w(length!()),
        "h" => refinement.h(length!()),
        "size" => refinement.size(length!()),
        "min_w" => refinement.min_w(length!()),
        "min_h" => refinement.min_h(length!()),
        "min_size" => refinement.min_size(length!()),
        "max_w" => refinement.max_w(length!()),
        "max_h" => refinement.max_h(length!()),
        "max_size" => refinement.max_size(length!()),

        "p" => refinement.p(definite!()),
        "px" => refinement.px(definite!()),
        "py" => refinement.py(definite!()),
        "pt" => refinement.pt(definite!()),
        "pb" => refinement.pb(definite!()),
        "pl" => refinement.pl(definite!()),
        "pr" => refinement.pr(definite!()),

        "m" => refinement.m(length!()),
        "mx" => refinement.mx(length!()),
        "my" => refinement.my(length!()),
        "mt" => refinement.mt(length!()),
        "mb" => refinement.mb(length!()),
        "ml" => refinement.ml(length!()),
        "mr" => refinement.mr(length!()),

        "inset" => refinement.inset(length!()),
        "top" => refinement.top(length!()),
        "bottom" => refinement.bottom(length!()),
        "left" => refinement.left(length!()),
        "right" => refinement.right(length!()),

        "gap" => refinement.gap(definite!()),
        "gap_x" => refinement.gap_x(definite!()),
        "gap_y" => refinement.gap_y(definite!()),
        "flex_grow" => refinement.flex_grow(number!()),
        "flex_shrink" => refinement.flex_shrink(number!()),
        "flex_basis" => refinement.flex_basis(length!()),

        "bg" => refinement.bg(color!()),
        "text_color" => refinement.text_color(color!()),
        "text_bg" => refinement.text_bg(color!()),
        "text_size" => refinement.text_size(absolute!()),
        "text_ellipsis_fit" => {
            let reserve = first()?.as_pixels()?;
            if !f32::from(reserve).is_finite() || reserve < gpui::px(0.) {
                return Err(ShellError::runtime(format!(
                    "`{name}` expects a finite, non-negative pixel reserve"
                )));
            }
            let mut refinement = refinement.whitespace_nowrap();
            refinement.text_style().text_overflow = Some(gpui::TextOverflow::FitEnd(reserve));
            refinement
        }
        "font_family" => refinement.font_family(first()?.as_str()?.to_owned()),
        "font_weight" => refinement.font_weight(font_weight(number!(), name)?),
        // Line height is the one length whose bare number is a multiplier, not
        // pixels: `line_height(1.45)` means 1.45x the font size everywhere else
        // in the industry, and 1.45px is never what anyone meant. A string
        // (`"18px"`, `"120%"`) still goes through the ordinary grammar.
        "line_height" => refinement.line_height(line_height(first()?, name)?),
        "opacity" => refinement.opacity(number!()),

        "border" => refinement.border(absolute!()),
        "border_t" => refinement.border_t(absolute!()),
        "border_b" => refinement.border_b(absolute!()),
        "border_l" => refinement.border_l(absolute!()),
        "border_r" => refinement.border_r(absolute!()),
        "border_x" => refinement.border_x(absolute!()),
        "border_y" => refinement.border_y(absolute!()),
        "border_color" => refinement.border_color(color!()),

        "rounded" => refinement.rounded(absolute!()),
        "rounded_t" => refinement.rounded_t(absolute!()),
        "rounded_b" => refinement.rounded_b(absolute!()),
        "rounded_l" => refinement.rounded_l(absolute!()),
        "rounded_r" => refinement.rounded_r(absolute!()),
        "rounded_tl" => refinement.rounded_tl(absolute!()),
        "rounded_tr" => refinement.rounded_tr(absolute!()),
        "rounded_bl" => refinement.rounded_bl(absolute!()),
        "rounded_br" => refinement.rounded_br(absolute!()),

        other => {
            return Err(ShellError::runtime(unknown_message(other)));
        }
    };
    Ok(())
}

/// The closest known style method name, for "did you mean" errors.
///
/// A typo in a style name is otherwise invisible — it does not change the
/// rendering, it just fails to. The threshold is tight on purpose: a wrong
/// suggestion is worse than none, so a candidate is offered only within two
/// edits, relaxed to a third of the name for longer identifiers where two edits
/// is proportionally stricter.
pub fn suggest(name: &str) -> Option<&'static str> {
    let budget = 2.max(name.chars().count() / 3);
    let mut best: Option<(usize, &'static str)> = None;
    for candidate in known_names() {
        let distance = edit_distance(name, candidate);
        if distance > budget {
            continue;
        }
        if best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

/// Every known style method name (nullary + parametric), for diagnostics.
///
/// Sorted so that a dumped list is stable across runs; reflection order is
/// macro-expansion order and carries no meaning for a reader.
pub fn known_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = table()
        .nullary
        .iter()
        .map(|method| method.name)
        .chain(EXTRA_NULLARY.iter().map(|(name, _)| *name))
        .chain(PARAM_STYLES.iter().map(|(name, _)| *name))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn unknown_message(name: &str) -> String {
    match suggest(name) {
        Some(candidate) => format!("unknown style method `{name}` (did you mean: {candidate}?)"),
        None => format!("unknown style method `{name}`"),
    }
}

/// A length as written in a script, before it is narrowed to what a given method
/// accepts.
///
/// The three GPUI length types form a hierarchy (`Length` ⊃ `DefiniteLength` ⊃
/// `AbsoluteLength`), so parsing once and narrowing afterwards lets the error
/// say *which* form was rejected rather than just "bad argument".
enum LengthLiteral {
    Absolute(AbsoluteLength),
    /// A percentage, stored as the fraction GPUI wants.
    Fraction(f32),
    Auto,
}

/// A bare number is pixels — the same rule as [`Bridged::as_pixels`]. Strings
/// carry an explicit unit so `"50%"` and `"1rem"` are unambiguous.
fn parse_length(value: &Bridged, method: &str) -> ShellResult<LengthLiteral> {
    if let Bridged::Str(text) = value {
        let text = text.trim();
        if text == "auto" {
            return Ok(LengthLiteral::Auto);
        }
        if let Some(number) = text.strip_suffix('%') {
            return parse_number(number, text, method)
                .map(|value| LengthLiteral::Fraction(value / 100.));
        }
        if let Some(number) = text.strip_suffix("rem") {
            return parse_number(number, text, method)
                .map(|value| LengthLiteral::Absolute(rems(value).into()));
        }
        if let Some(number) = text.strip_suffix("px") {
            return parse_number(number, text, method)
                .map(|value| LengthLiteral::Absolute(crate::value::scaled_px(value).into()));
        }
        return Err(ShellError::runtime(format!(
            "`{method}` expects a length: a number of pixels, or a string like \
             \"50%\", \"12px\", \"1rem\" or \"auto\"; got \"{text}\""
        )));
    }

    Ok(LengthLiteral::Absolute(value.as_pixels()?.into()))
}

fn parse_number(number: &str, text: &str, method: &str) -> ShellResult<f32> {
    number.trim().parse::<f32>().map_err(|_| {
        ShellError::runtime(format!(
            "`{method}` could not read a number in the length \"{text}\""
        ))
    })
}

fn length(value: &Bridged, method: &str) -> ShellResult<Length> {
    Ok(match parse_length(value, method)? {
        LengthLiteral::Absolute(absolute) => Length::Definite(absolute.into()),
        LengthLiteral::Fraction(fraction) => Length::Definite(relative(fraction)),
        LengthLiteral::Auto => Length::Auto,
    })
}

/// A bare number is a multiplier; anything else follows the length grammar.
fn line_height(value: &Bridged, method: &str) -> ShellResult<DefiniteLength> {
    match value {
        Bridged::Number(multiplier) => Ok(relative(*multiplier as f32)),
        other => definite_length(other, method),
    }
}

fn font_weight(value: f32, method: &str) -> ShellResult<FontWeight> {
    if value.is_finite() && (100. ..=900.).contains(&value) {
        Ok(FontWeight(value))
    } else {
        Err(ShellError::runtime(format!(
            "`{method}` expects a finite number between 100 and 900; got {value}"
        )))
    }
}

fn definite_length(value: &Bridged, method: &str) -> ShellResult<DefiniteLength> {
    match parse_length(value, method)? {
        LengthLiteral::Absolute(absolute) => Ok(absolute.into()),
        LengthLiteral::Fraction(fraction) => Ok(relative(fraction)),
        LengthLiteral::Auto => Err(ShellError::runtime(format!(
            "`{method}` cannot be \"auto\"; it expects a definite length such as 12 or \"50%\""
        ))),
    }
}

fn absolute_length(value: &Bridged, method: &str) -> ShellResult<AbsoluteLength> {
    match parse_length(value, method)? {
        LengthLiteral::Absolute(absolute) => Ok(absolute),
        LengthLiteral::Fraction(_) | LengthLiteral::Auto => Err(ShellError::runtime(format!(
            "`{method}` expects an absolute length such as 8 or \"0.5rem\"; \
             percentages and \"auto\" are not allowed here"
        ))),
    }
}

/// Levenshtein distance over `char`s, with a rolling row so the allocation is
/// one `Vec` per comparison rather than a full matrix.
fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];

    for (i, left_char) in left.chars().enumerate() {
        current[0] = i + 1;
        for (j, right_char) in right.iter().enumerate() {
            let substitution = previous[j] + usize::from(left_char != *right_char);
            current[j + 1] = substitution.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }

    previous[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Fill, Hsla, px};

    #[test]
    fn the_reflection_table_is_populated() {
        // Guards the `gpui-base/inspector` feature: without it this table is
        // empty in release builds and every no-argument style silently stops
        // working. Run this test with `--release` in CI.
        assert!(
            table().nullary.len() > 100,
            "expected hundreds of reflected style methods, got {}",
            table().nullary.len()
        );
    }

    #[test]
    fn a_nullary_name_round_trips_through_its_index() {
        let index = nullary_index("items_center").expect("items_center is a reflected style");
        assert_eq!(nullary_name(index), "items_center");

        let styled = apply_nullary(index, StyleRefinement::default());
        assert_eq!(styled.align_items, Some(gpui::AlignItems::Center));
    }

    #[test]
    fn direct_methods_preserve_the_reflected_style_contract() {
        let table = table();
        let base = StyleRefinement::default()
            .size(px(44.))
            .px(px(6.))
            .text_size(px(13.))
            .border_color(gpui::black())
            .rounded(px(9.))
            .flex()
            .flex_col();
        for (reflected, direct) in table.nullary.iter().zip(&table.nullary_fast) {
            if let Some(direct) = direct {
                let mut actual = base.clone();
                direct(&mut actual);
                assert_eq!(actual, reflected.invoke(base.clone()), "{}", reflected.name);
            }
        }
    }

    #[test]
    fn a_rejected_length_leaves_the_existing_style_intact() {
        let mut style = StyleRefinement::default().p(px(12.)).w(px(100.));
        let original = style.clone();
        let result = refine_param("px", &[Bridged::Str("auto".into())], &mut style);
        assert!(result.is_err());
        assert_eq!(style, original);
    }

    #[test]
    fn text_ellipsis_fit_requires_a_finite_non_negative_pixel_reserve() {
        let apply = |argument| apply_param("text_ellipsis_fit", &[argument], Default::default());
        let fitted = apply(Bridged::Number(2.)).unwrap();

        assert_eq!(fitted.text.white_space, Some(gpui::WhiteSpace::Nowrap));
        assert_eq!(
            fitted.text.text_overflow,
            Some(gpui::TextOverflow::FitEnd(crate::value::scaled_px(2.)))
        );
        for bad in [
            Bridged::Number(-1.),
            Bridged::Number(f64::INFINITY),
            Bridged::Str("2px".into()),
        ] {
            assert!(apply(bad).is_err());
        }
    }

    #[test]
    fn tabular_numbers_opts_into_the_opentype_feature() {
        let base = StyleRefinement::default();
        assert!(base.text.font_features.is_none());
        let index = nullary_index("tabular_numbers").expect("style method");
        let applied = apply_nullary(index, base);
        assert_eq!(
            applied
                .text
                .font_features
                .expect("features")
                .tag_value_list(),
            &[("tnum".to_owned(), 1)]
        );
    }

    #[test]
    fn an_out_of_range_index_is_printable_and_inert() {
        let index = u16::MAX;
        assert_eq!(nullary_name(index), "<unknown style>");
        assert_eq!(
            apply_nullary(index, StyleRefinement::default()),
            StyleRefinement::default()
        );
    }

    #[test]
    fn bg_sets_a_background() {
        let styled = apply_param(
            "bg",
            &[Bridged::Str("#ff0000".into())],
            StyleRefinement::default(),
        )
        .unwrap();

        let expected: Fill = Hsla::from(gpui::rgba(0xff0000ff)).into();
        assert_eq!(styled.background, Some(expected));
    }

    #[test]
    fn font_weight_sets_gpui_font_weight_and_rejects_out_of_range_values() {
        let styled = apply_param(
            "font_weight",
            &[Bridged::Number(600.)],
            StyleRefinement::default(),
        )
        .unwrap();
        let expected = StyleRefinement::default().font_weight(gpui::FontWeight(600.));
        assert_eq!(styled, expected);

        for weight in [99., 901.] {
            let error = apply_param(
                "font_weight",
                &[Bridged::Number(weight)],
                StyleRefinement::default(),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("between 100 and 900"), "{error}");
        }
    }

    #[test]
    fn a_bare_number_is_pixels_and_a_percent_string_is_relative() {
        let padded = apply_param("p", &[Bridged::Number(12.)], StyleRefinement::default()).unwrap();
        assert_eq!(padded.padding.top, Some(px(12.).into()));

        let wide = apply_param(
            "w",
            &[Bridged::Str("50%".into())],
            StyleRefinement::default(),
        )
        .unwrap();
        assert_eq!(wide.size.width, Some(Length::Definite(relative(0.5))));

        let auto = apply_param(
            "w",
            &[Bridged::Str("auto".into())],
            StyleRefinement::default(),
        )
        .unwrap();
        assert_eq!(auto.size.width, Some(Length::Auto));
    }

    #[test]
    fn a_wrongly_typed_argument_names_the_expected_type() {
        let error = apply_param("bg", &[Bridged::Number(1.)], StyleRefinement::default())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("expected a string"),
            "error should name the expected type, got: {error}"
        );

        let error = apply_param(
            "p",
            &[Bridged::Str("auto".into())],
            StyleRefinement::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("definite length"),
            "error should explain why `auto` is rejected, got: {error}"
        );
    }

    #[test]
    fn a_missing_argument_names_the_method() {
        let error = apply_param("p", &[], StyleRefinement::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("`p` expects at least 1 argument"), "{error}");
    }

    #[test]
    fn a_close_typo_gets_a_suggestion() {
        assert_eq!(suggest("items_centre"), Some("items_center"));
        assert_eq!(suggest("text_colour"), Some("text_color"));
        assert_eq!(suggest("rounde"), Some("rounded"));
    }

    #[test]
    fn a_name_with_nothing_close_gets_no_suggestion() {
        assert_eq!(suggest("on_click"), None);
        assert_eq!(suggest("completely_unrelated_name"), None);
    }

    #[test]
    fn every_parametric_name_is_bound_and_disjoint_from_reflection() {
        for (name, _) in PARAM_STYLES {
            assert_eq!(param_style_name(name), Some(*name));
            assert!(
                nullary_index(name).is_none(),
                "`{name}` is both reflected and hand-bound; the dispatcher would have to \
                 pick one arbitrarily"
            );
            // A bound name must not fall through to the unknown-method arm.
            let error = apply_param(name, &[], StyleRefinement::default())
                .expect_err("a style method needs at least one argument")
                .to_string();
            assert!(!error.contains("unknown style method"), "`{name}`: {error}");
        }
    }

    #[test]
    fn known_names_covers_both_halves() {
        let names = known_names();
        assert!(names.contains(&"items_center"));
        assert!(names.contains(&"bg"));
        assert!(names.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn edit_distance_counts_single_edits() {
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("abc", "abc"), 0);
        assert_eq!(edit_distance("items_centre", "items_center"), 2);
    }
}
