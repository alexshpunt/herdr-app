//! Standalone HUD metrics; the overlay must stay compact when App fonts change.

use gpui::{Pixels, px};

pub(crate) const TEXT_SIZE: Pixels = px(10.);
pub(crate) const FIGURE_SIZE: Pixels = px(28.);
pub(crate) const HEADLINE_LINE: f32 = 1.0;

// Prefer a platform monospace face; not every backend recognizes the alias.
#[cfg(target_os = "macos")]
pub(crate) const DEFAULT_FONT: &str = "Menlo";
#[cfg(target_os = "windows")]
pub(crate) const DEFAULT_FONT: &str = "Consolas";
// The iOS backend resolves this native family but not the generic monospace alias.
#[cfg(target_os = "ios")]
pub(crate) const DEFAULT_FONT: &str = ".SystemUIFont";
// Android's cosmic-text backend has no `monospace` alias either (GPUI panics when
// neither it nor its desktop fallbacks resolve); every Android ships this family.
#[cfg(target_os = "android")]
pub(crate) const DEFAULT_FONT: &str = "Droid Sans Mono";
#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "ios",
    target_os = "android"
)))]
pub(crate) const DEFAULT_FONT: &str = "monospace";
