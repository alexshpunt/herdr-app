//! One UI type scale for native chrome, Base components and JavaScript mods.

use crate::settings;
use gpui::{FontWeight, Pixels, Styled, px};
use std::cell::RefCell;
use std::rc::Rc;

mod typography;
pub(crate) use typography::{Typography, resolve as resolve_typography};

struct Applied {
    snapshot: Rc<Typography>,
    fonts_added: u64,
}

thread_local! {
    static APPLIED: RefCell<Option<Applied>> = const { RefCell::new(None) };
}

/// An icon-only native control uses the current chrome zoom for its hit target.
pub(crate) fn icon_button(id: impl Into<gpui::ElementId>) -> gpui_base::IconButton {
    gpui_base::IconButton::new(id).hit_target_scale(settings::zoom())
}

/// The current roles for native paint, measurement and the mod bridge.
pub(crate) fn typography() -> Rc<Typography> {
    APPLIED.with(|slot| {
        if let Some(applied) = slot.borrow().as_ref() {
            return applied.snapshot.clone();
        }
        let mut snapshot = resolve_typography(&settings::get());
        snapshot.revision = Some(0);
        let snapshot = Rc::new(snapshot);
        slot.replace(Some(Applied { snapshot: snapshot.clone(), fonts_added: settings::fonts_added() }));
        snapshot
    })
}

/// Publish a new revision before the normal look refresh re-renders mounted copies.
pub(crate) fn publish_typography(settings: &settings::Settings) -> bool {
    let mut snapshot = resolve_typography(settings);
    let fonts_added = settings::fonts_added();
    APPLIED.with_borrow_mut(|applied| {
        if let Some(previous) = applied {
            snapshot.revision = previous.snapshot.revision;
            if *previous.snapshot == snapshot && previous.fonts_added == fonts_added {
                return false;
            }
        }
        snapshot.revision = Some(snapshot.revision.map_or(0, |revision| revision + 1));
        *applied = Some(Applied { snapshot: Rc::new(snapshot), fonts_added });
        true
    })
}

/// Bind native chrome to the same roles that scripts use. The role's lengths
/// start at zoom 1; GPUI applies display scaling separately.
pub(crate) trait TypographyStyle: Styled + Sized {
    fn type_role(self, name: &str) -> Self {
        let type_scale = typography();
        let role = &type_scale.roles[name];
        let mut element = self
            .font_family(role.family.clone())
            .text_size(px(role.size_dip * type_scale.zoom))
            .font_weight(FontWeight(f32::from(role.weight)));
        if let Some(height) = role.line_height_dip {
            element = element.line_height(px(height * type_scale.zoom));
        }
        element
    }
}

impl<T: Styled> TypographyStyle for T {}

/// Chrome dimensions expressed in design pixels keep their size at this setting.
const REFERENCE: f32 = 14.0;

#[derive(Clone, Copy)]
pub(crate) enum Text {
    Caption,
    Secondary,
    Body,
    Heading,
    Title,
}

impl Text {
    const fn rem(self) -> f32 {
        match self {
            Self::Caption => 0.75,
            Self::Secondary => 0.875,
            Self::Body => 1.0,
            Self::Heading => 1.125,
            Self::Title => 1.375,
        }
    }

    pub(crate) fn size(self) -> Pixels {
        let type_scale = typography();
        px(self.rem() * (type_scale.categories.interface.size_dip * type_scale.zoom))
    }
}

/// A chrome dimension in logical pixels, before zoom.
pub(crate) fn logical(design_px: f32) -> f32 {
    design_px * scale()
}

fn scale() -> f32 {
    settings::get().ui_font_pixels() / REFERENCE
}

/// A chrome dimension at the current UI font size and zoom.
pub(crate) fn length(design_px: f32) -> Pixels {
    settings::z(logical(design_px))
}

/// The JavaScript styles consume rem; numbers used for layout math have not been zoomed yet.
pub(crate) fn script() -> String {
    use Text::*;
    format!(
        "export const uiText = Object.freeze({{ caption: \"{}rem\", secondary: \"{}rem\", body: \"{}rem\", heading: \"{}rem\", title: \"{}rem\" }});\n\
         export const uiSize = px => (px / {REFERENCE}) + \"rem\";\n\
         export const uiPixels = px => px * (settings().ui_font_size / {REFERENCE});",
        Caption.rem(), Secondary.rem(), Body.rem(), Heading.rem(), Title.rem()
    )
}

pub(crate) fn apply_tokens(tokens: &mut gpui_base::SemanticThemeTokens) {
    use Text::*;
    let typography = &mut tokens.typography;
    let type_scale = self::typography();
    typography.sans = type_scale.categories.interface.family.clone().into();
    for (token, role) in [
        (&mut typography.xs, Caption),
        (&mut typography.sm, Secondary),
        (&mut typography.md, Body),
        (&mut typography.lg, Heading),
        (&mut typography.xl, Title),
        (&mut typography.mono_md, Body),
    ] {
        token.size = role.size();
        token.line_height = token.size * settings::fonts::INTERFACE_LINE;
    }

    let spacing = &mut tokens.spacing;
    spacing.xxs = length(2.);
    spacing.xs = length(4.);
    spacing.sm = length(8.);
    spacing.md = length(12.);
    spacing.lg = length(16.);
    spacing.xl = length(24.);
    spacing.xxl = length(32.);

    let radius = &mut tokens.radius;
    radius.sm = length(3.);
    radius.md = length(6.);
    radius.lg = length(8.);
    radius.xl = length(12.);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_size_and_zoom_compose_without_changing_terminal_font() {
        let saved = settings::get();
        for (ui_font_size, logical_px) in [(9.75, 13.), (10.5, 14.), (12., 16.)] {
            let zoom = 1.25;
            settings::set(settings::Settings {
                ui_font_size,
                zoom,
                font_size: 10.,
                ..(*saved).clone()
            });
            let for_mod = settings::get().mod_settings().unwrap();
            assert_eq!(for_mod["ui_font_size"], logical_px as f64);
            assert_eq!(for_mod["ui_font_size_pt"], ui_font_size as f64);
            assert_eq!(Text::Body.size(), px(logical_px * zoom));
            assert_eq!(Text::Secondary.size(), Text::Body.size() * 0.875);
            assert_eq!(Text::Caption.size(), Text::Body.size() * 0.75);
            assert_eq!(length(28.), Text::Body.size() * 2.);
            assert_eq!(settings::font_size(), 12.5);

            let mut tokens = gpui_base::SemanticThemeTokens::default();
            apply_tokens(&mut tokens);
            assert_eq!(tokens.typography.md.size, Text::Body.size());
            assert_eq!(tokens.typography.sm.size, Text::Secondary.size());
        }
        settings::set((*saved).clone());
    }
}
