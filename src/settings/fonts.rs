//! Global font preferences and the transactional editor shared by Apply and Undo.

use super::{Person, edit_person_file, parse_person};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};
use std::{collections::BTreeMap, io, path::Path};

pub(crate) const INTERFACE_FAMILY: &str = "Geist";
pub(crate) const INTERFACE_SIZE: f32 = 9.75;
pub(crate) const INTERFACE_LINE: f32 = 1.40;
pub(crate) const TERMINAL_SIZE: f32 = 14.0;
/// Win98 Small Fonts writes this legacy size in the Terminal setting's own unit.
pub(crate) const WIN98_GRID_SIZE: f32 = 16.0;
pub(crate) const TERMINAL_WEIGHT: u16 = 500;
pub(crate) const TERMINAL_BOLD: u16 = 700;
pub(crate) const TERMINAL_LINE: f32 = 1.0;
pub(crate) const TERMINAL_WIDTH: f32 = 1.0;
pub(crate) const CHAT_LINE: f32 = 1.55;
pub(crate) const ACTIVITY_LINE: f32 = 1.45;
pub(crate) const CODE_LINE: f32 = 1.45;

pub(crate) const INTERFACE_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=16.5;
const TERMINAL_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=72.0;
const GRID_FACTOR_RANGE: std::ops::RangeInclusive<f32> = 0.8..=2.0;
pub(crate) const WEIGHT_RANGE: std::ops::RangeInclusive<u16> = 100..=900;
// The Fonts stand uses these bounds for newly editable text categories.
const TEXT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=24.0;
const TEXT_LINE_RANGE: std::ops::RangeInclusive<f32> = 1.0..=2.0;

pub(crate) fn editor_limits() -> Value {
    let bounds = |range: &std::ops::RangeInclusive<f32>| [*range.start(), *range.end()];
    serde_json::json!({
        "interfaceSize": bounds(&INTERFACE_SIZE_RANGE),
        "terminalSize": bounds(&TERMINAL_SIZE_RANGE),
        "textSize": bounds(&TEXT_SIZE_RANGE),
        "terminalLine": bounds(&GRID_FACTOR_RANGE),
        "textLine": bounds(&TEXT_LINE_RANGE),
    })
}

pub(crate) fn clamp_grid_factor(value: f32) -> f32 {
    value.clamp(*GRID_FACTOR_RANGE.start(), *GRID_FACTOR_RANGE.end())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    #[default]
    Default,
    Global,
    Layout,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FontOrigins {
    pub interface_family: Source,
    pub interface_size: Source,
    pub terminal_family: Source,
    pub terminal_size: Source,
    pub terminal_weight: Source,
    pub terminal_bold: Source,
    pub terminal_line: Source,
    pub terminal_width: Source,
}

impl FontOrigins {
    pub(super) fn new(fonts: &FontPreferences, look: &crate::layout::Look) -> Self {
        let source = |layout, global| match (layout, global) {
            (true, _) => Source::Layout,
            (_, true) => Source::Global,
            _ => Source::Default,
        };
        Self {
            interface_family: source(look.ui_font.is_some(), fonts.ui_font.is_some()),
            interface_size: source(false, fonts.ui_font_size.is_some()),
            terminal_family: source(look.font.is_some(), fonts.font.is_some()),
            terminal_size: source(look.font_size.is_some(), fonts.font_size.is_some()),
            terminal_weight: source(look.font_weight.is_some(), fonts.font_weight.is_some()),
            terminal_bold: source(
                look.font_weight_bold.is_some(),
                fonts.font_weight_bold.is_some(),
            ),
            terminal_line: source(
                look.terminal_line_height.is_some(),
                fonts.terminal_line_height.is_some(),
            ),
            terminal_width: source(
                look.terminal_cell_width.is_some(),
                fonts.terminal_cell_width.is_some(),
            ),
        }
    }
}

/// Only explicit Global preferences. The layout and the resolved values never enter this object.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct FontPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight_bold: Option<u16>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "explicit_grid_factor"
    )]
    pub terminal_line_height: Option<f32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "explicit_grid_factor"
    )]
    pub terminal_cell_width: Option<f32>,
    #[serde(skip_serializing_if = "TypographyOverrides::is_empty")]
    pub typography: TypographyOverrides,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TypographyOverrides {
    #[serde(skip_serializing_if = "CategoryOverride::is_empty")]
    pub chat: CategoryOverride,
    #[serde(skip_serializing_if = "CategoryOverride::is_empty")]
    pub activity: CategoryOverride,
    #[serde(skip_serializing_if = "CategoryOverride::is_empty")]
    pub code: CategoryOverride,
}

impl TypographyOverrides {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        for (category, fields) in [
            ("chat", &self.chat),
            ("activity", &self.activity),
            ("code", &self.code),
        ] {
            let key = |field| format!("typography.{category}.{field}");
            validate_family(&key("family"), fields.family.as_deref())?;
            validate_range(&key("size"), fields.size, TEXT_SIZE_RANGE)?;
            validate_range(&key("line_height"), fields.line_height, TEXT_LINE_RANGE)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CategoryOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f32>,
}

impl CategoryOverride {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

fn validate_family(key: &str, value: Option<&str>) -> Result<(), String> {
    if value.is_some_and(|text| text.trim().is_empty() || text.chars().any(char::is_control)) {
        return Err(format!("{key} must name a font family"));
    }
    Ok(())
}

fn validate_range<T: Copy + PartialOrd + std::fmt::Display>(
    key: &str,
    value: Option<T>,
    range: std::ops::RangeInclusive<T>,
) -> Result<(), String> {
    if let Some(value) = value.filter(|v| !range.contains(v)) {
        return Err(format!(
            "{key}: {value} is outside {}..{}",
            range.start(),
            range.end()
        ));
    }
    Ok(())
}

impl FontPreferences {
    pub(crate) fn validate_edit(&self, before: &Self) -> Result<(), String> {
        // Existing files may contain legacy out-of-range values. Do not make an unrelated
        // font edit rewrite or reject one of those values.
        for (key, old, new) in [
            ("ui_font", &before.ui_font, &self.ui_font),
            ("font", &before.font, &self.font),
        ] {
            if old != new {
                validate_family(key, new.as_deref())?;
            }
        }
        for (key, old, new, range) in [
            (
                "ui_font_size",
                before.ui_font_size,
                self.ui_font_size,
                INTERFACE_SIZE_RANGE,
            ),
            (
                "font_size",
                before.font_size,
                self.font_size,
                TERMINAL_SIZE_RANGE,
            ),
            (
                "terminal_line_height",
                before.terminal_line_height,
                self.terminal_line_height,
                GRID_FACTOR_RANGE,
            ),
            (
                "terminal_cell_width",
                before.terminal_cell_width,
                self.terminal_cell_width,
                GRID_FACTOR_RANGE,
            ),
        ] {
            if old != new {
                validate_range(key, new, range)?;
            }
        }
        for (key, old, new) in [
            ("font_weight", before.font_weight, self.font_weight),
            (
                "font_weight_bold",
                before.font_weight_bold,
                self.font_weight_bold,
            ),
        ] {
            if old != new {
                validate_range(key, new, WEIGHT_RANGE)?;
            }
        }
        self.typography.validate()
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum FontSettingsRequest {
    Show {
        open: bool,
    },
    Read,
    Families,
    Preview {
        #[serde(deserialize_with = "editor_preferences")]
        draft: FontPreferences,
    },
    Apply {
        #[serde(deserialize_with = "editor_preferences")]
        before: FontPreferences,
        #[serde(deserialize_with = "editor_preferences")]
        draft: FontPreferences,
    },
}

fn explicit_grid_factor<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<f32>, D::Error> {
    f32::deserialize(de).map(Some)
}

// On disk, font preferences share a flat object with other App and mod settings.
// A typo in the font-only editor payload must not turn it into a reset.
fn editor_preferences<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<FontPreferences, D::Error> {
    let fields = serde_json::Map::<String, Value>::deserialize(de)?;
    for key in fields.keys() {
        if key == super::UI_FONT_SIZE_UNIT || !FONT_KEYS.contains(&key.as_str()) {
            return Err(serde::de::Error::custom(format!(
                "Unknown font preference {key:?}"
            )));
        }
    }
    serde_json::from_value(Value::Object(fields)).map_err(serde::de::Error::custom)
}

pub(super) const FONT_KEYS: &[&str] = &[
    "ui_font",
    "ui_font_size",
    super::UI_FONT_SIZE_UNIT,
    "font",
    "font_size",
    "font_weight",
    "font_weight_bold",
    "terminal_line_height",
    "terminal_cell_width",
    "typography",
];

pub(super) type RawFields = BTreeMap<String, Box<RawValue>>;

fn raw_fonts(fields: &RawFields) -> RawFields {
    FONT_KEYS
        .iter()
        .filter_map(|&key| fields.get(key).map(|value| (key.into(), value.clone())))
        .collect()
}

/// A whole-file JSON writer can reformat a value without changing the preference.
fn same_saved_value(a: &RawValue, b: &RawValue) -> serde_json::Result<bool> {
    let (a, b) = (a.get(), b.get());
    if a == b {
        return Ok(true);
    }
    match (a.as_bytes()[0], b.as_bytes()[0]) {
        (b'{', b'{') => {
            let a: BTreeMap<String, &RawValue> = serde_json::from_str(a)?;
            let b: BTreeMap<String, &RawValue> = serde_json::from_str(b)?;
            if a.len() != b.len() {
                return Ok(false);
            }
            for (key, value) in a {
                let Some(other) = b.get(&key) else {
                    return Ok(false);
                };
                if !same_saved_value(value, other)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (b'[', b'[') => {
            let a: Vec<&RawValue> = serde_json::from_str(a)?;
            let b: Vec<&RawValue> = serde_json::from_str(b)?;
            if a.len() != b.len() {
                return Ok(false);
            }
            for (a, b) in a.into_iter().zip(b) {
                if !same_saved_value(a, b)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (b'"', b'"') => {
            Ok(serde_json::from_str::<String>(a)? == serde_json::from_str::<String>(b)?)
        }
        (b'-' | b'0'..=b'9', b'-' | b'0'..=b'9') => Ok(same_saved_number(a, b)),
        _ => Ok(false),
    }
}

/// A verified JSON number is sign × digits × 10^(exponent + shift).
fn decimal_parts(number: &str) -> (bool, String, &str, i128) {
    let negative = number.starts_with('-');
    let number = number.strip_prefix('-').unwrap_or(number);
    let (mantissa, exponent) = number.split_once(['e', 'E']).unwrap_or((number, "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = [whole, fraction].concat();
    let significant = digits.trim_end_matches('0');
    let shift = (digits.len() - significant.len()) as i128 - fraction.len() as i128;
    (
        negative,
        significant.trim_start_matches('0').into(),
        exponent,
        shift,
    )
}

fn same_saved_number(a: &str, b: &str) -> bool {
    let (negative_a, digits_a, exponent_a, shift_a) = decimal_parts(a);
    let (negative_b, digits_b, exponent_b, shift_b) = decimal_parts(b);
    if digits_a.is_empty() || digits_b.is_empty() {
        return digits_a == digits_b;
    }
    negative_a == negative_b
        && digits_a == digits_b
        && exponent_difference(exponent_a, exponent_b) == Some(shift_b - shift_a)
}

/// Compute the exponent difference, not the individual exponents: JSON
/// allows long exponents whose difference can still be small. An overflowing
/// difference cannot shrink to a mantissa-sized shift with any remaining digits.
fn exponent_difference(a: &str, b: &str) -> Option<i128> {
    fn signed_digits(value: &str) -> (i128, &str) {
        if let Some(digits) = value.strip_prefix('-') {
            (-1, digits)
        } else {
            (1, value.strip_prefix('+').unwrap_or(value))
        }
    }
    let (sign_a, a) = signed_digits(a);
    let (sign_b, b) = signed_digits(b);
    let len = a.len().max(b.len());
    let a = std::iter::repeat_n(b'0', len - a.len()).chain(a.bytes());
    let b = std::iter::repeat_n(b'0', len - b.len()).chain(b.bytes());
    a.zip(b).try_fold(0i128, |difference, (a, b)| {
        let digit_delta = sign_a * i128::from(a - b'0') - sign_b * i128::from(b - b'0');
        difference.checked_mul(10)?.checked_add(digit_delta)
    })
}

fn same_saved_fonts(
    current: &RawFields,
    applied: &RawFields,
    has_interface_size: bool,
) -> io::Result<bool> {
    for &key in FONT_KEYS {
        match (current.get(key), applied.get(key)) {
            (None, None) => {}
            (Some(current), Some(applied)) => {
                if !same_saved_value(current, applied)? {
                    return Ok(false);
                }
            }
            // Reload may add the unit marker without migrating an Interface size.
            (Some(marker), None)
                if key == super::UI_FONT_SIZE_UNIT
                    && !has_interface_size
                    && serde_json::from_str::<String>(marker.get())? == super::POINT_UNIT => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

#[derive(Default)]
pub(crate) struct FontEditor {
    undo: Option<FontUndo>,
}

struct FontUndo {
    before: FontPreferences,
    after: FontPreferences,
    previous_values: RawFields,
    applied_values: RawFields,
}

impl FontEditor {
    /// Apply a validated draft, or restore the exact saved values of this App's
    /// last Apply. Disk comparison on each retry keeps unrelated edits intact.
    pub(crate) fn apply(
        &mut self,
        path: &Path,
        before: &FontPreferences,
        draft: &FontPreferences,
    ) -> io::Result<Option<Person>> {
        let undo = self
            .undo
            .as_ref()
            .filter(|undo| undo.after == *before && undo.before == *draft);
        let mut written = None;
        let mut next_undo = None;
        edit_person_file(path, |previous| {
            let previous = previous.unwrap_or("{}");
            let mut raw: RawFields = serde_json::from_str(previous)?;
            if let Some(undo) = undo
                && !same_saved_fonts(&raw, &undo.applied_values, before.ui_font_size.is_some())?
            {
                return Err(io::Error::other(
                    "Fonts changed since Apply; Undo was not saved",
                ));
            }

            let mut current = parse_person(previous).map_err(io::Error::other)?;
            if let Some(unit) = raw.get(super::UI_FONT_SIZE_UNIT) {
                if serde_json::from_str::<String>(unit.get())? != super::POINT_UNIT {
                    return Err(io::Error::other("Unsupported Interface font size unit"));
                }
            } else if current.fonts.ui_font_size.is_some() {
                return Err(io::Error::other(
                    "Reload settings before editing a legacy Interface font size",
                ));
            }
            if current.fonts != *before {
                return Err(io::Error::other(
                    "Font preferences changed on disk; reopen Fonts to edit them",
                ));
            }
            if before == draft {
                return Ok(None);
            }

            if let Some(undo) = undo {
                let keep_reload_marker =
                    !undo.applied_values.contains_key(super::UI_FONT_SIZE_UNIT);
                raw.retain(|key, _| {
                    !FONT_KEYS.contains(&key.as_str())
                        || (keep_reload_marker && key == super::UI_FONT_SIZE_UNIT)
                });
                raw.extend(undo.previous_values.clone());
            } else {
                draft.validate_edit(before).map_err(io::Error::other)?;
                let previous_values = raw_fonts(&raw);
                let Value::Object(old) = serde_json::to_value(before)? else {
                    unreachable!("font preferences are an object")
                };
                let Value::Object(new) = serde_json::to_value(draft)? else {
                    unreachable!("font preferences are an object")
                };
                for &key in FONT_KEYS {
                    if old.get(key) == new.get(key) {
                        continue;
                    }
                    if let Some(value) = new.get(key) {
                        raw.insert(key.into(), serde_json::value::to_raw_value(value)?);
                    } else {
                        raw.remove(key);
                    }
                }
                if before.ui_font_size != draft.ui_font_size {
                    raw.insert(
                        super::UI_FONT_SIZE_UNIT.into(),
                        serde_json::value::to_raw_value(super::POINT_UNIT)?,
                    );
                }
                next_undo = Some(FontUndo {
                    before: before.clone(),
                    after: draft.clone(),
                    previous_values,
                    applied_values: raw_fonts(&raw),
                });
            }

            current.fonts = draft.clone();
            written = Some(current);
            Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
        })?;
        if written.is_some() {
            self.undo = next_undo;
        }
        Ok(written)
    }
}

#[cfg(test)]
mod tests;
