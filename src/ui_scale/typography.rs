//! The shared, pre-zoom typography contract. Measurement and paint start from the same role.

use super::Text;
use crate::settings::{self, fonts::*};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Weights {
    pub body: u16,
    pub medium: u16,
    pub label: u16,
    pub strong: u16,
}

const WEIGHTS: Weights = Weights {
    body: 400,
    medium: 500,
    label: 600,
    strong: 700,
};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Category {
    Interface,
    Terminal,
    Chat,
    Activity,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SizeUnit {
    Pt,
    Dip,
}

impl SizeUnit {
    fn dip(self, size: f32) -> f32 {
        match self {
            Self::Pt => settings::points_to_pixels(size),
            Self::Dip => size,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FamilyFallback {
    /// GPUI resolves the configured name with its usual platform face fallback.
    Platform,
    /// The grid and Code use the bundled mono face when the configured one is missing.
    Bundled,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Provenance {
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherited_from: Option<Category>,
}

impl Provenance {
    fn new(source: Source, layout: Option<&str>) -> Self {
        let layout = layout
            .filter(|_| source == Source::Layout)
            .map(str::to_owned);
        Self {
            source,
            layout,
            inherited_from: None,
        }
    }

    fn inherited(&self, parent: Category) -> Self {
        Self {
            inherited_from: Some(parent),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CategorySources {
    pub family: Provenance,
    pub size: Provenance,
    pub line_height: Provenance,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CategoryTypography {
    pub requested_family: String,
    pub family: String,
    pub fallback: Option<FamilyFallback>,
    /// Base size in the unit of its source, which can differ from the category's edit unit.
    pub size: f32,
    pub size_unit: SizeUnit,
    pub edit_size_unit: SizeUnit,
    pub size_dip: f32,
    /// The Terminal category has a grid factor instead of typographic leading.
    pub line_height: Option<f32>,
    pub provenance: CategorySources,
}

fn family(
    family: &str,
    mono: bool,
    exists: &impl Fn(&str) -> bool,
) -> (String, Option<FamilyFallback>) {
    if exists(family) {
        (family.into(), None)
    } else if mono {
        (settings::DEFAULT_FONT.into(), Some(FamilyFallback::Bundled))
    } else {
        (family.into(), Some(FamilyFallback::Platform))
    }
}

impl CategoryTypography {
    fn follower(
        &self,
        parent: Category,
        overrides: &CategoryOverride,
        default_line: f32,
        unit: SizeUnit,
        exists: &impl Fn(&str) -> bool,
    ) -> Self {
        let global = Provenance::new(Source::Global, None);
        let default = Provenance::new(Source::Default, None);
        let (family, fallback) = overrides.family.as_ref().map_or_else(
            || (self.family.clone(), self.fallback),
            |name| family(name, parent == Category::Terminal, exists),
        );
        let (size, size_unit) = overrides
            .size
            .map_or((self.size, self.size_unit), |size| (size, unit));
        Self {
            requested_family: overrides
                .family
                .as_ref()
                .unwrap_or(&self.requested_family)
                .clone(),
            family,
            fallback,
            size,
            size_unit,
            edit_size_unit: unit,
            size_dip: size_unit.dip(size),
            line_height: Some(overrides.line_height.unwrap_or(default_line)),
            provenance: CategorySources {
                family: if overrides.family.is_some() {
                    global.clone()
                } else {
                    self.provenance.family.inherited(parent)
                },
                size: if overrides.size.is_some() {
                    global.clone()
                } else {
                    self.provenance.size.inherited(parent)
                },
                line_height: if overrides.line_height.is_some() {
                    global
                } else {
                    default
                },
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Categories {
    pub interface: CategoryTypography,
    pub terminal: CategoryTypography,
    pub chat: CategoryTypography,
    pub activity: CategoryTypography,
    pub code: CategoryTypography,
}

impl Categories {
    fn get(&self, category: Category) -> &CategoryTypography {
        match category {
            Category::Interface => &self.interface,
            Category::Terminal => &self.terminal,
            Category::Chat => &self.chat,
            Category::Activity => &self.activity,
            Category::Code => &self.code,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TerminalGrid {
    pub icon_family: &'static str,
    pub weight: u16,
    pub bold_weight: u16,
    pub line_factor: f32,
    pub cell_width: f32,
    pub ligatures: bool,
    pub rtl: bool,
    pub provenance: BTreeMap<&'static str, Provenance>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Role {
    pub category: Category,
    pub family: String,
    pub size_dip: f32,
    pub weight: u16,
    /// Relative leading, or None for a host paragraph or the terminal grid.
    pub line_height: Option<f32>,
    /// Pre-zoom DIP. Legacy roles can preserve an explicit pitch upstream of zoom and snapping.
    pub line_height_dip: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Typography {
    /// Absent on a draft. Compare only revisions from this App process.
    pub revision: Option<u64>,
    pub zoom: f32,
    pub categories: Categories,
    pub roles: BTreeMap<&'static str, Role>,
    pub weights: Weights,
    pub terminal_grid: TerminalGrid,
}

impl Typography {
    /// Zoomed logical pixels on the grid path. Keep the deployed multiplication
    /// order so a change of rounding at a device-pixel boundary cannot resize the PTY.
    pub(crate) fn terminal_grid_font_size(&self) -> gpui::Pixels {
        let terminal = &self.categories.terminal;
        gpui::px(terminal.size_unit.dip(terminal.size * self.zoom))
    }
}

/// The same roles for a validated draft and the live Settings snapshot. Display scale does
/// not participate: it is applied to logical pixels after layout and App zoom.
pub(crate) fn resolve(s: &settings::Settings) -> Typography {
    settings::with_family_support(|exists| {
        resolve_with(s, cfg!(windows), cfg!(target_os = "macos"), exists)
    })
}

fn resolve_with(
    s: &settings::Settings,
    windows: bool,
    macos: bool,
    exists: impl Fn(&str) -> bool,
) -> Typography {
    let unit = if windows { SizeUnit::Pt } else { SizeUnit::Dip };
    let origins = &s.font_origins;
    let source = |kind| Provenance::new(kind, s.font_layout.as_deref());
    let (ui_family, ui_fallback) = family(&s.ui_font_family, false, &exists);
    let interface = CategoryTypography {
        requested_family: s.ui_font_family.clone(),
        family: ui_family,
        fallback: ui_fallback,
        size: s.ui_font_size,
        size_unit: SizeUnit::Pt,
        edit_size_unit: SizeUnit::Pt,
        size_dip: s.ui_font_pixels(),
        line_height: Some(INTERFACE_LINE),
        provenance: CategorySources {
            family: source(origins.interface_family),
            size: source(origins.interface_size),
            line_height: source(Source::Default),
        },
    };
    let (term_family, term_fallback) = family(&s.font_family, true, &exists);
    let terminal = CategoryTypography {
        requested_family: s.font_family.clone(),
        family: term_family,
        fallback: term_fallback,
        size: s.font_size,
        size_unit: unit,
        edit_size_unit: unit,
        size_dip: unit.dip(s.font_size),
        line_height: None,
        provenance: CategorySources {
            family: source(origins.terminal_family),
            size: source(origins.terminal_size),
            line_height: source(origins.terminal_line),
        },
    };
    let categories = Categories {
        chat: interface.follower(
            Category::Interface,
            &s.typography.chat,
            CHAT_LINE,
            unit,
            &exists,
        ),
        activity: interface.follower(
            Category::Interface,
            &s.typography.activity,
            ACTIVITY_LINE,
            unit,
            &exists,
        ),
        code: terminal.follower(
            Category::Terminal,
            &s.typography.code,
            CODE_LINE,
            unit,
            &exists,
        ),
        interface,
        terminal,
    };
    let weight = |w: u16| w.clamp(*WEIGHT_RANGE.start(), *WEIGHT_RANGE.end());
    let terminal_grid = TerminalGrid {
        icon_family: settings::SYMBOLS_FONT,
        weight: weight(s.font_weight),
        bold_weight: weight(s.font_weight_bold),
        line_factor: s.terminal_line_height,
        cell_width: s.terminal_cell_width,
        ligatures: s.font_ligatures,
        rtl: s.terminal_rtl,
        provenance: [
            ("weight", source(origins.terminal_weight)),
            ("boldWeight", source(origins.terminal_bold)),
            ("lineFactor", source(origins.terminal_line)),
            ("cellWidth", source(origins.terminal_width)),
            ("iconFamily", source(Source::Default)),
        ]
        .into(),
    };
    let mut roles = semantic_roles(&categories);
    roles.insert(
        "terminal.grid",
        Role {
            category: Category::Terminal,
            family: categories.terminal.family.clone(),
            size_dip: categories.terminal.size_dip,
            weight: terminal_grid.weight,
            line_height: None,
            line_height_dip: None,
        },
    );
    roles.extend(legacy_roles(s, windows, macos));
    roles.extend(win98_roles());
    roles.extend(legacy_app_roles(&categories.interface));
    Typography {
        revision: None,
        zoom: s.zoom,
        categories,
        roles,
        weights: WEIGHTS,
        terminal_grid,
    }
}

fn semantic_roles(categories: &Categories) -> BTreeMap<&'static str, Role> {
    use Category::*;
    use Text::{Body, Caption, Heading, Secondary, Title};
    let Weights {
        body,
        medium,
        label,
        strong,
    } = WEIGHTS;
    let definitions = [
        ("chrome.title", Interface, Body, label),
        ("chrome.tab", Interface, Body, body),
        ("chrome.badge", Interface, Caption, label),
        ("pane.title", Interface, Body, medium),
        ("pane.context", Interface, Secondary, body),
        ("pane.badge", Interface, Caption, label),
        ("sidebar.item", Interface, Body, body),
        ("sidebar.group", Interface, Body, strong),
        ("sidebar.detail", Interface, Secondary, body),
        ("sidebar.caption", Interface, Caption, body),
        ("sidebar.badge", Interface, Caption, label),
        ("sidebar.alert", Interface, Caption, strong),
        ("sidebar.quota", Interface, Body, label),
        ("settings.title", Interface, Title, label),
        ("settings.heading", Interface, Heading, label),
        ("settings.label", Interface, Body, body),
        ("settings.control", Interface, Body, medium),
        ("settings.resetCount", Interface, Body, label),
        ("settings.help", Interface, Secondary, body),
        ("settings.source", Interface, Secondary, body),
        ("settings.value", Interface, Body, body),
        ("settings.code", Code, Body, body),
        ("chat.body", Chat, Body, body),
        ("chat.table", Chat, Body, body),
        ("chat.h1", Chat, Title, label),
        ("chat.h2", Chat, Heading, label),
        ("chat.h3", Chat, Body, label),
        ("chat.meta", Chat, Secondary, body),
        ("activity.body", Activity, Body, body),
        ("activity.section", Activity, Body, label),
        ("activity.meta", Activity, Secondary, body),
        ("activity.h1", Activity, Title, label),
        ("activity.h2", Activity, Heading, label),
        ("activity.h3", Activity, Body, label),
        ("composer.body", Chat, Body, body),
        ("composer.meta", Chat, Secondary, body),
        ("composer.section", Chat, Heading, label),
        ("composer.shell", Code, Body, body),
        ("code.inline", Code, Body, body),
        ("code.block", Code, Body, body),
        ("code.toolName", Code, Body, label),
        ("code.toolHint", Code, Body, body),
    ];
    definitions
        .into_iter()
        .map(|(key, category, step, weight)| {
            let base = categories.get(category);
            let size_dip = base.size_dip * step.rem();
            let line_height = base.line_height.filter(|_| key != "code.inline");
            (
                key,
                Role {
                    category,
                    family: base.family.clone(),
                    size_dip,
                    weight,
                    line_height,
                    line_height_dip: line_height.map(|line| size_dip * line),
                },
            )
        })
        .collect()
}

// Compatibility values copied from the old consumers, not used by the semantic roles above.
fn legacy_roles(s: &settings::Settings, windows: bool, macos: bool) -> [(&'static str, Role); 15] {
    const STEREO_CHROME: f32 = 12.0;
    const STEREO_HISTORY_RANGE: std::ops::RangeInclusive<f32> = 9.0..=14.0;
    const STEREO_HISTORY_LINE_RATIO: f64 = 1.32;
    const STEREO_PREVIEW_META_DELTA: f32 = 2.0;
    const PASTE_BODY: f32 = 12.0;
    const PASTE_META: f32 = 11.0;
    const ANSWER_BODY: f32 = 14.0;
    const ANSWER_META: f32 = 13.0;
    const LEGACY_PREVIEW_LEADING: f64 = 1.45;
    const PASTE_RPC: f32 = 14.0;
    const WINDOWS_PASTE_FAMILY: &str = "Segoe UI";
    const STEREO_DIAGRAM_FAMILY: &str = "Arial";
    const STEREO_DIAGRAM_SIZE: f32 = 13.0;

    use Category::{Code, Interface, Terminal};
    let role = |category, family: &str, size_dip, weight, line_height_dip| Role {
        category,
        family: family.into(),
        size_dip,
        weight,
        line_height: None,
        line_height_dip,
    };
    // Legacy Stereo used the raw font_size number as DIP even on Windows, and read
    // settings().font (the host only exports font_family), so history was JetBrains Mono.
    let history_size = s
        .font_size
        .clamp(*STEREO_HISTORY_RANGE.start(), *STEREO_HISTORY_RANGE.end());
    let history_line =
        (history_size as f64 * STEREO_HISTORY_LINE_RATIO * s.terminal_line_height as f64 * 10.0)
            .round() as f32
            / 10.0;
    let preview_size = s.ui_font_pixels();
    let preview_line = (preview_size as f64 * LEGACY_PREVIEW_LEADING).ceil() as f32;
    let paste_family = if windows {
        WINDOWS_PASTE_FAMILY
    } else if macos {
        ".SystemUIFont"
    } else {
        "Noto Sans"
    };
    [
        (
            "legacy.stereoChrome",
            role(
                Interface,
                &s.ui_font_family,
                STEREO_CHROME,
                WEIGHTS.body,
                None,
            ),
        ),
        (
            "legacy.stereoHistory",
            role(
                Terminal,
                settings::DEFAULT_FONT,
                history_size,
                WEIGHTS.body,
                Some(history_line),
            ),
        ),
        (
            "legacy.stereoPreview",
            role(
                Interface,
                &s.ui_font_family,
                preview_size,
                WEIGHTS.body,
                Some(preview_line),
            ),
        ),
        (
            "legacy.stereoPreviewCode",
            role(Code, &s.font_family, s.font_size, WEIGHTS.body, None),
        ),
        (
            "legacy.stereoPreviewMeta",
            role(
                Interface,
                &s.ui_font_family,
                preview_size - STEREO_PREVIEW_META_DELTA,
                WEIGHTS.body,
                None,
            ),
        ),
        (
            "legacy.stereoDiagramLabel",
            role(
                Interface,
                STEREO_DIAGRAM_FAMILY,
                STEREO_DIAGRAM_SIZE,
                WEIGHTS.body,
                None,
            ),
        ),
        (
            "legacy.stereoDiagramTitle",
            role(
                Interface,
                STEREO_DIAGRAM_FAMILY,
                STEREO_DIAGRAM_SIZE,
                WEIGHTS.strong,
                None,
            ),
        ),
        (
            "legacy.pasteBody",
            role(Interface, paste_family, PASTE_BODY, WEIGHTS.body, None),
        ),
        (
            "legacy.pasteMeta",
            role(Interface, paste_family, PASTE_META, WEIGHTS.body, None),
        ),
        (
            "legacy.pasteShell",
            role(Code, &s.font_family, PASTE_BODY, WEIGHTS.body, None),
        ),
        (
            "legacy.pasteRpcBody",
            role(Interface, paste_family, PASTE_RPC, WEIGHTS.body, None),
        ),
        (
            "legacy.pasteRpcShell",
            role(Code, &s.font_family, PASTE_RPC, WEIGHTS.body, None),
        ),
        (
            "legacy.pasteAnswerMeta",
            role(Interface, paste_family, PASTE_BODY, WEIGHTS.body, None),
        ),
        (
            "legacy.answerBody",
            role(
                Interface,
                WINDOWS_PASTE_FAMILY,
                ANSWER_BODY,
                WEIGHTS.body,
                None,
            ),
        ),
        (
            "legacy.answerMeta",
            role(
                Interface,
                WINDOWS_PASTE_FAMILY,
                ANSWER_META,
                WEIGHTS.body,
                None,
            ),
        ),
    ]
}

// Preserve the line boxes of auxiliary frames and controls which have not
// adopted the prose scale. Ratios are measured against the Interface base.
fn legacy_app_roles(
    interface: &CategoryTypography,
) -> impl Iterator<Item = (&'static str, Role)> + '_ {
    use Text::{Body, Caption, Heading, Secondary};
    [
        ("legacy.feedbackJson", Caption, 15.0 / super::REFERENCE),
        ("legacy.releaseNotes", Body, 20.0 / super::REFERENCE),
        ("legacy.machineWarning", Body, 18.0 / super::REFERENCE),
        ("legacy.machineIntro", Body, 19.0 / super::REFERENCE),
        ("legacy.stepperGlyph", Heading, Heading.rem() * 1.1),
        ("legacy.settingsList", Body, 18.0 / super::REFERENCE),
        ("legacy.workflowPrompt", Body, 20.0 / super::REFERENCE),
        ("legacy.settingsNavHint", Secondary, 16.0 / super::REFERENCE),
        ("legacy.sidebarEmpty", Secondary, 18.0 / super::REFERENCE),
    ]
    .into_iter()
    .map(|(key, step, leading): (&'static str, Text, f32)| {
        (
            key,
            Role {
                category: Category::Interface,
                family: interface.family.clone(),
                size_dip: interface.size_dip * step.rem(),
                weight: WEIGHTS.body,
                line_height: Some(leading / step.rem()),
                line_height_dip: Some(interface.size_dip * leading),
            },
        )
    })
}

// Design pixels at the Win98 reference size. The mod also scales them with the
// surrounding pixel art and its independent Small/Large Fonts switch.
fn win98_roles() -> impl Iterator<Item = (&'static str, Role)> {
    const PIXEL: &str = "Pixelated MS Sans Serif";
    [
        ("legacy.win98Body", PIXEL, 11.0, Some(13.0), WEIGHTS.body),
        (
            "legacy.win98Dos",
            "PxPlus IBM VGA 8x16",
            32.0,
            Some(40.0),
            WEIGHTS.body,
        ),
        ("legacy.win98Splash", PIXEL, 14.0, None, WEIGHTS.strong),
        ("legacy.win98Welcome", PIXEL, 22.0, Some(26.0), WEIGHTS.body),
        (
            "legacy.win98WelcomeTitle",
            PIXEL,
            22.0,
            Some(26.0),
            WEIGHTS.strong,
        ),
        (
            "legacy.win98HelpTitle",
            PIXEL,
            16.0,
            Some(20.0),
            WEIGHTS.strong,
        ),
        (
            "legacy.win98MineNumber",
            "Arial",
            14.0,
            Some(14.0),
            WEIGHTS.strong,
        ),
        ("legacy.win98Stock", PIXEL, 32.0, None, WEIGHTS.body),
    ]
    .into_iter()
    .map(|(key, family, size_dip, line_height_dip, weight)| {
        (
            key,
            Role {
                category: Category::Interface,
                family: family.into(),
                size_dip,
                weight,
                line_height: None,
                line_height_dip,
            },
        )
    })
}

#[cfg(test)]
mod tests;
