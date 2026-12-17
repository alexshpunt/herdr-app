//! Contrast of the semantic colors where the bundled UI actually draws them.
//! Surface layers run from the opaque base to the topmost overlay.

use super::*;

#[derive(Clone, Copy)]
struct Color {
    rgb: [f64; 3],
    alpha: f64,
}

impl Color {
    fn parse(hex: &str) -> Self {
        let hex = hex.strip_prefix('#').expect("resolved color starts with #");
        assert!(
            hex.len() == 6 || hex.len() == 8,
            "invalid resolved color: {hex}"
        );
        let channel = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap() as f64 / 255.0;
        Self {
            rgb: [channel(0), channel(2), channel(4)],
            alpha: if hex.len() == 8 { channel(6) } else { 1.0 },
        }
    }

    fn over(self, base: Self) -> Self {
        assert_eq!(base.alpha, 1.0, "surface stack needs an opaque base");
        Self {
            rgb: std::array::from_fn(|i| {
                self.rgb[i] * self.alpha + base.rgb[i] * (1.0 - self.alpha)
            }),
            alpha: 1.0,
        }
    }

    fn luminance(self) -> f64 {
        let linear = |v: f64| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(self.rgb[0]) + 0.7152 * linear(self.rgb[1]) + 0.0722 * linear(self.rgb[2])
    }
}

struct Pair {
    ink: &'static str,
    surfaces: &'static [&'static str],
    minimum: f64,
}

fn ratio(theme: &Theme, pair: &Pair) -> f64 {
    let mut surfaces = pair.surfaces.iter();
    let mut base = Color::parse(&theme[*surfaces.next().expect("at least one surface")]);
    assert_eq!(base.alpha, 1.0, "first surface must be opaque");
    for surface in surfaces {
        base = Color::parse(&theme[*surface]).over(base);
    }
    let ink = Color::parse(&theme[pair.ink]).over(base);
    let (a, b) = (ink.luminance(), base.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

// Each entry is drawn in the cited view; the surfaces are composited bottom-up.
// Border checks are for control boundaries, not decorative dividers.
// Selection checks measure the only current visual cue against its parent.
const PAIRS: &[Pair] = &[
    // Spaces sidebar: defaults/mods/spaces/main.js:525-569.
    Pair {
        ink: "foreground",
        surfaces: &["chrome"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["chrome"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["chrome"],
        minimum: 3.0,
    },
    // Spaces inactive hovered row.
    Pair {
        ink: "foreground",
        surfaces: &["chrome", "hover"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["chrome", "hover"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["chrome", "hover"],
        minimum: 3.0,
    },
    // Spaces active row.
    Pair {
        ink: "foreground",
        surfaces: &["chrome", "selected"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["chrome", "selected"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["chrome", "selected"],
        minimum: 3.0,
    },
    // Worktree and feedback: defaults/mods/worktree/main.js:325-330, defaults/frame/feedback/main.js:84-98.
    Pair {
        ink: "foreground",
        surfaces: &["popover"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["popover"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["popover"],
        minimum: 3.0,
    },
    // Hovered worktree row: defaults/mods/worktree/main.js:300-317; picker: defaults/mods/picker/main.js:198-209.
    Pair {
        ink: "foreground",
        surfaces: &["popover", "hover"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["popover", "hover"],
        minimum: 4.5,
    },
    Pair {
        ink: "accent",
        surfaces: &["popover", "hover"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["popover", "hover"],
        minimum: 3.0,
    },
    // Selected worktree row and new-menu hint: defaults/mods/worktree/main.js:300-317, defaults/mods/new-menu/main.js:90-95.
    Pair {
        ink: "foreground",
        surfaces: &["popover", "selected"],
        minimum: 4.5,
    },
    Pair {
        ink: "accent",
        surfaces: &["popover", "selected"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["popover", "selected"],
        minimum: 3.0,
    },
    // Settings preview: defaults/frame/settings/fonts-preview.js:169-187.
    Pair {
        ink: "foreground",
        surfaces: &["surface"],
        minimum: 4.5,
    },
    Pair {
        ink: "muted",
        surfaces: &["surface"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["surface"],
        minimum: 3.0,
    },
    // Provider monogram and feedback notice: defaults/frame/settings/account-providers.js:173-178, defaults/frame/feedback/main.js:98.
    Pair {
        ink: "foreground",
        surfaces: &["raised"],
        minimum: 4.5,
    },
    Pair {
        ink: "accent",
        surfaces: &["raised"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["raised"],
        minimum: 3.0,
    },
    // Feedback JSON and input: defaults/frame/feedback/main.js:84-108; worktree input: defaults/mods/worktree/main.js:335.
    Pair {
        ink: "foreground",
        surfaces: &["background"],
        minimum: 4.5,
    },
    Pair {
        ink: "dim",
        surfaces: &["background"],
        minimum: 3.0,
    },
    Pair {
        ink: "accent",
        surfaces: &["popover"],
        minimum: 4.5,
    },
    // In-use badge: defaults/frame/settings/main.js:613-619.
    Pair {
        ink: "accent",
        surfaces: &["surface", "hover"],
        minimum: 4.5,
    },
    // Welcome button: defaults/frame/welcome/main.js:192-205.
    Pair {
        ink: "solid_foreground",
        surfaces: &["solid"],
        minimum: 4.5,
    },
    // Primary button: defaults/frame/settings/schema-controls.js:136-143.
    Pair {
        ink: "accent_foreground",
        surfaces: &["accent"],
        minimum: 4.5,
    },
    Pair {
        ink: "border",
        surfaces: &["background"],
        minimum: 3.0,
    },
    Pair {
        ink: "input",
        surfaces: &["background"],
        minimum: 3.0,
    },
    Pair {
        ink: "accent",
        surfaces: &["background"],
        minimum: 3.0,
    },
    Pair {
        ink: "selected",
        surfaces: &["chrome"],
        minimum: 3.0,
    },
    Pair {
        ink: "selected",
        surfaces: &["popover"],
        minimum: 3.0,
    },
    Pair {
        ink: "ring",
        surfaces: &["surface"],
        minimum: 3.0,
    },
    Pair {
        ink: "muted",
        surfaces: &["raised"],
        minimum: 4.5,
    },
    Pair {
        ink: "input",
        surfaces: &["popover"],
        minimum: 3.0,
    },
    Pair {
        ink: "border",
        surfaces: &["popover"],
        minimum: 3.0,
    },
    Pair {
        ink: "accent",
        surfaces: &["popover"],
        minimum: 3.0,
    },
];

// Known visible failures awaiting a design decision. Each exception names the
// exact theme, token and surface stack and rejects any further deterioration.
// dim: faint secondary text; input/border: field boundaries; selected: row cue.
const EXCEPTIONS: &[(&str, &str, &str, f64)] = &[
    ("graphite", "dim", "chrome + selected", 2.776),
    ("graphite", "dim", "popover", 2.761),
    ("graphite", "dim", "popover + hover", 2.340),
    ("graphite", "dim", "popover + selected", 2.086),
    ("graphite", "dim", "raised", 2.513),
    ("graphite", "border", "background", 1.301),
    ("graphite", "input", "background", 1.527),
    ("graphite", "selected", "chrome", 1.250),
    ("graphite", "selected", "popover", 1.318),
    ("graphite", "input", "popover", 1.565),
    ("graphite", "border", "popover", 1.335),
    ("ink", "dim", "chrome + selected", 2.763),
    ("ink", "dim", "popover", 2.790),
    ("ink", "dim", "popover + hover", 2.371),
    ("ink", "dim", "popover + selected", 2.115),
    ("ink", "dim", "raised", 2.544),
    ("ink", "border", "background", 1.290),
    ("ink", "input", "background", 1.513),
    ("ink", "selected", "chrome", 1.243),
    ("ink", "selected", "popover", 1.314),
    ("ink", "input", "popover", 1.561),
    ("ink", "border", "popover", 1.331),
    ("moss", "dim", "chrome + selected", 2.782),
    ("moss", "dim", "popover", 2.739),
    ("moss", "dim", "popover + hover", 2.319),
    ("moss", "dim", "popover + selected", 2.068),
    ("moss", "dim", "raised", 2.513),
    ("moss", "border", "background", 1.306),
    ("moss", "input", "background", 1.533),
    ("moss", "selected", "chrome", 1.254),
    ("moss", "selected", "popover", 1.319),
    ("moss", "input", "popover", 1.565),
    ("moss", "border", "popover", 1.336),
    ("paper", "border", "background", 1.220),
    ("paper", "input", "background", 1.407),
    ("paper", "selected", "chrome", 1.164),
    ("paper", "selected", "popover", 1.166),
    ("paper", "input", "popover", 1.407),
    ("paper", "border", "popover", 1.220),
    ("atom-one-dark", "dim", "chrome + selected", 2.794),
    ("atom-one-dark", "dim", "popover", 2.631),
    ("atom-one-dark", "dim", "popover + hover", 2.220),
    ("atom-one-dark", "dim", "popover + selected", 1.982),
    ("atom-one-dark", "dim", "raised", 2.373),
    ("atom-one-dark", "border", "background", 1.332),
    ("atom-one-dark", "input", "background", 1.562),
    ("atom-one-dark", "selected", "chrome", 1.284),
    ("atom-one-dark", "selected", "popover", 1.321),
    ("atom-one-dark", "input", "popover", 1.559),
    ("atom-one-dark", "border", "popover", 1.338),
    ("win98", "dim", "chrome + hover", 2.959),
    ("win98", "dim", "chrome + selected", 2.981),
    ("win98", "dim", "popover", 2.166),
    ("win98", "dim", "popover + hover", 2.959),
    ("win98", "dim", "popover + selected", 1.867),
    ("win98", "dim", "surface", 2.166),
    ("win98", "dim", "raised", 2.959),
    ("win98", "input", "background", 0.995),
    ("win98", "selected", "chrome", 1.164),
    ("win98", "selected", "popover", 1.155),
    ("win98", "input", "popover", 1.814),
    ("win98", "border", "popover", 2.166),
];

fn failures(theme: &Theme) -> Vec<String> {
    PAIRS
        .iter()
        .filter_map(|pair| {
            let actual = ratio(theme, pair);
            (actual < pair.minimum).then(|| {
                format!(
                    "{} on {}: {actual:.3}:1 < {:.1}:1",
                    pair.ink,
                    pair.surfaces.join(" + "),
                    pair.minimum
                )
            })
        })
        .collect()
}

#[test]
fn bundled_themes_meet_contrast_minimums() {
    let themes = PRESETS
        .iter()
        .map(|&name| (name, resolve(preset(name).unwrap(), &BTreeMap::new())))
        .chain(THEMES.iter().map(|&(name, source)| {
            let (palette, overrides) = parse_theme_file(name, source).unwrap();
            (name, resolve(&palette, &overrides))
        }));
    let mut problems = Vec::new();
    let mut seen = Vec::new();
    for (name, theme) in themes {
        for pair in PAIRS {
            let actual = ratio(&theme, pair);
            let surface = pair.surfaces.join(" + ");
            let exception = EXCEPTIONS
                .iter()
                .find(|(n, ink, stack, _)| *n == name && *ink == pair.ink && *stack == surface);
            if actual < pair.minimum {
                match exception {
                    Some((_, _, _, floor)) if actual >= *floor => {
                        seen.push((name, pair.ink, surface))
                    }
                    _ => problems.push(format!(
                        "{name}: {} on {surface}: {actual:.3}:1 < {:.1}:1",
                        pair.ink, pair.minimum
                    )),
                }
            }
        }
    }
    for (name, ink, surface, _) in EXCEPTIONS {
        if !seen
            .iter()
            .any(|(n, i, s)| n == name && i == ink && s == surface)
        {
            problems.push(format!("stale exception: {name}: {ink} on {surface}"));
        }
    }
    assert!(
        problems.is_empty(),
        "bundled theme contrast failures:\n{}",
        problems.join("\n")
    );
}

#[test]
fn fixture_detects_text_and_non_text_failures() {
    let mut theme = resolve(&GRAPHITE, &BTreeMap::new());
    theme.insert("foreground".into(), theme["surface"].clone());
    theme.insert("ring".into(), theme["surface"].clone());
    let found = failures(&theme);
    assert!(
        found
            .iter()
            .any(|f| f.starts_with("foreground on surface:")),
        "text failure missing: {found:?}"
    );
    assert!(
        found.iter().any(|f| f.starts_with("ring on surface:")),
        "non-text failure missing: {found:?}"
    );
}

#[test]
fn wcag_ratio_and_alpha_compositing() {
    let theme = Theme::from([
        ("black".into(), "#000000".into()),
        ("white".into(), "#ffffff".into()),
        ("half_white".into(), "#ffffff80".into()),
    ]);
    let pair = |ink, surfaces| Pair {
        ink,
        surfaces,
        minimum: 0.0,
    };
    assert!((ratio(&theme, &pair("white", &["black"])) - 21.0).abs() < 1e-10);
    // Half-transparent white is composited in sRGB, not linear light.
    assert!((ratio(&theme, &pair("half_white", &["black"])) - 5.317).abs() < 0.001);
    assert!((ratio(&theme, &pair("black", &["black", "half_white"])) - 5.317).abs() < 0.001);
}
