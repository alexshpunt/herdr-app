use super::{FontId, FontRun, WindowTextSystem, WrappedLine, WrappedLineLayout};
use crate::{Pixels, SharedString, util::ceil_to_device_pixel};
use collections::FxHashMap;
use std::sync::{Arc, atomic::Ordering};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub(crate) enum LineFit {
    #[default]
    Unchanged,
    Hidden,
    Ellipsized(WrappedLine),
}

impl LineFit {
    pub(crate) fn lines<'a>(&'a self, natural: &'a [WrappedLine]) -> &'a [WrappedLine] {
        match self {
            Self::Unchanged => natural,
            Self::Hidden => &[],
            Self::Ellipsized(line) => std::slice::from_ref(line),
        }
    }

    pub(crate) fn len(&self, natural: usize) -> usize {
        match self {
            Self::Unchanged => natural,
            Self::Hidden => 0,
            Self::Ellipsized(line) => line.text.len(),
        }
    }
}

#[derive(Hash, PartialEq, Eq)]
struct FitKey {
    source: SharedString,
    font: FontId,
    font_size: Pixels,
    scale: u32,
    budget: u64,
}

type FitLayout = (SharedString, Arc<WrappedLineLayout>);

/// Retain fit decisions for the same text and geometry while rows stay in view.
/// Recycle both maps like the line layout cache; no transcript-length cache.
/// The decision depends on glyph geometry, not on colors or decorations.
#[derive(Default)]
pub(super) struct LineFitCache {
    generation: usize,
    current: FxHashMap<FitKey, Option<FitLayout>>,
    previous: FxHashMap<FitKey, Option<FitLayout>>,
}

impl LineFitCache {
    fn get(&mut self, generation: usize, key: &FitKey) -> Option<Option<FitLayout>> {
        if self.generation != generation {
            self.current.clear();
            self.previous.clear();
            self.generation = generation;
        }
        if let Some(value) = self.current.get(key) {
            return Some(value.clone());
        }
        let (key, value) = self.previous.remove_entry(key)?;
        self.current.insert(key, value.clone());
        Some(value)
    }

    pub(super) fn finish_frame(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
    }
}

impl WindowTextSystem {
    pub(crate) fn fit_single_line(
        &self,
        natural: &WrappedLine,
        font: &super::Font,
        font_size: Pixels,
        available: Pixels,
        reserve: Pixels,
        scale: f32,
    ) -> LineFit {
        // Match a measured text element: ceil the logical width, then round up
        // to an integer device pixel before comparing to the snapped bounds.
        let measured =
            |width: Pixels| f64::from(ceil_to_device_pixel(f32::from(width.ceil()), scale) / scale);
        let natural_width = measured(natural.width());
        let budget = f64::from(f32::from(available)) - f64::from(f32::from(reserve));
        if natural_width <= budget {
            return LineFit::Unchanged;
        }
        if budget <= 0. {
            return LineFit::Hidden;
        }

        let generation = self.text_system.font_generation.load(Ordering::Acquire);
        let key = FitKey {
            source: natural.text.clone(),
            font: self.resolve_font(font),
            font_size,
            scale: scale.to_bits(),
            budget: budget.to_bits(),
        };
        let cached = self.line_fits.borrow_mut().get(generation, &key);
        let fitted = cached.unwrap_or_else(|| {
            let fit = fit_line_prefix(&key.source, natural_width, budget, |candidate| {
                let text: SharedString = candidate.into();
                let run = FontRun {
                    len: text.len(),
                    font_id: key.font,
                };
                let layout = self.line_layout_cache.layout_wrapped_line(
                    &text,
                    font_size,
                    &[run],
                    None,
                    None,
                );
                Some((measured(layout.width()), (text, layout)))
            });
            self.line_fits.borrow_mut().current.insert(key, fit.clone());
            fit
        });
        let Some((text, layout)) = fitted else {
            return LineFit::Hidden;
        };

        // Shaping is cached independently from paint. Take the current run's
        // own decorations (including the current hover/theme tint).
        let mut decoration_runs = natural.decoration_runs.clone();
        if let Some(run) = decoration_runs.first_mut() {
            run.len = text.len() as u32;
        }
        LineFit::Ellipsized(WrappedLine {
            layout,
            text,
            decoration_runs,
        })
    }
}

/// Search at grapheme boundaries, measuring the whole candidate with its
/// ellipsis so shaping at the cut (including kerning) is preserved.
fn fit_line_prefix<T>(
    text: &str,
    natural: f64,
    budget: f64,
    mut measure: impl FnMut(String) -> Option<(f64, T)>,
) -> Option<T> {
    if budget <= 0. {
        return None;
    }

    let starts: Vec<_> = text
        .grapheme_indices(true)
        .map(|(start, _)| start)
        .collect();
    let mut low = 0;
    let mut high = starts.len();
    let mut estimate = (high as f64 * budget / natural).floor() as usize;
    estimate = estimate.saturating_sub(1);
    let mut best = None;
    while high - low > 1 {
        let index = estimate.clamp(low + 1, high - 1);
        // Keep the trimming used for script summaries: JS trimEnd includes
        // BOM, but not NEXT LINE (unlike Rust's Unicode White_Space).
        let prefix = text[..starts[index]]
            .trim_end_matches(|c: char| c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace()));
        let mut candidate = String::with_capacity(prefix.len() + "…".len());
        candidate.push_str(prefix);
        candidate.push('…');
        if let Some((width, result)) = measure(candidate)
            && width <= budget
        {
            low = index;
            if !prefix.is_empty() {
                best = Some(result);
            }
        } else {
            high = index;
        }
        estimate = usize::midpoint(low, high);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::px;

    #[test]
    fn fit_line_prefix_measures_the_mark_with_the_prefix() {
        let fit = |budget| {
            fit_line_prefix("ABCDE", 40., budget, |candidate| {
                let width = match candidate.as_str() {
                    "A…" => 11.,
                    "AB…" => 15.,
                    "ABC…" => 23.,
                    "ABCD…" => 35.,
                    _ => panic!("unexpected candidate {candidate:?}"),
                };
                Some((width, candidate))
            })
        };

        assert_eq!(fit(15.).as_deref(), Some("AB…"));
        assert_eq!(fit(22.9).as_deref(), Some("AB…"));
        assert_eq!(fit(23.).as_deref(), Some("ABC…"));
        assert_eq!(fit(10.), None);
    }

    #[test]
    fn fit_line_prefix_keeps_graphemes_and_trims_trailing_space() {
        let text = "e\u{301}👩‍💻 \u{feff}xyz";
        let fit = fit_line_prefix(text, 70., 30., |candidate| {
            let width = match candidate.as_str() {
                "e\u{301}…" => 20.,
                "e\u{301}👩‍💻…" => 30.,
                "e\u{301}👩‍💻 \u{feff}x…" => 50.,
                _ => panic!("unexpected candidate {candidate:?}"),
            };
            Some((width, candidate))
        });
        assert_eq!(fit.as_deref(), Some("e\u{301}👩‍💻…"));

        let bare = fit_line_prefix("  abc", 50., 10., |candidate| {
            let width = if candidate == "…" { 10. } else { 20. };
            Some((width, candidate))
        });
        assert_eq!(bare, None);
    }

    #[test]
    fn fit_decisions_expire_and_do_not_cross_geometry_or_font_generations() {
        let key = |budget: f64| FitKey {
            source: "Long text".into(),
            font: FontId(1),
            font_size: px(12.),
            scale: 1.25f32.to_bits(),
            budget: budget.to_bits(),
        };
        let mut cache = LineFitCache::default();
        assert!(cache.get(0, &key(4.)).is_none());
        cache.current.insert(key(4.), None);
        cache.finish_frame();
        assert!(cache.get(0, &key(5.)).is_none());
        assert!(matches!(cache.get(0, &key(4.)), Some(None)));
        assert!(cache.get(1, &key(4.)).is_none());

        cache.current.insert(key(4.), None);
        cache.finish_frame();
        cache.finish_frame();
        assert!(cache.get(1, &key(4.)).is_none());
    }
}
