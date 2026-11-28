//! `frameStats()` for mods: how long the app's frames took to draw since the mod last asked.
//!
//! GPUI records a trace of every drawn and presented frame while its profiler trace is on
//! (`gpui::profiler::set_trace_enabled`). The first call of a mod switches the trace on and
//! starts that mod's own cursor into it; each later call summarizes the frames recorded since the
//! previous one. The trace is window-level: GPUI paints one window, so a pane view's cost cannot
//! be told from the rest of the frame.

use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use gpui::profiler::{FrameEvent, FrameTimingCollector, set_trace_enabled};
use serde_json::{Value, json};

/// A frame whose draw took longer than this missed a 60 Hz display's interval.
pub const BUDGET: Duration = Duration::from_micros(16_667);

struct Reader {
    collector: FrameTimingCollector,
    since: Instant,
    /// When the last frame of the previous call was presented, so a gap that spans two calls shows.
    last_present: Option<Instant>,
}

thread_local! {
    static READERS: RefCell<HashMap<u64, Reader>> = RefCell::new(HashMap::new());
}

/// The frames recorded since `copy` last asked, or an empty reading the first time.
pub fn take(copy: u64) -> Value {
    // Idempotent. It reports a change when the trace was off, and clears the buffer then, so
    // every cursor into the old buffer is stale.
    let restarted = set_trace_enabled(true);
    READERS.with_borrow_mut(|readers| {
        if restarted {
            readers.clear();
        }
        let now = Instant::now();
        let Some(reader) = readers.get_mut(&copy) else {
            readers.insert(
                copy,
                Reader {
                    collector: FrameTimingCollector::new(),
                    since: now,
                    last_present: None,
                },
            );
            return summarize(&[], &[], None, Duration::ZERO);
        };
        let mut draws = Vec::new();
        let mut presents = Vec::new();
        for event in reader.collector.collect_unseen() {
            match event {
                FrameEvent::Draw(timing) => draws.push(timing.draw_duration()),
                FrameEvent::Present(timing) => presents.push(timing.present_end),
            }
        }
        let span = now.duration_since(reader.since);
        let value = summarize(&draws, &presents, reader.last_present, span);
        reader.since = now;
        if let Some(last) = presents.last() {
            reader.last_present = Some(*last);
        }
        value
    })
}

/// Forgets a mod's cursor when its copy closes.
pub fn forget(copy: u64) {
    READERS.with_borrow_mut(|readers| {
        readers.remove(&copy);
    });
}

fn millis(d: Duration) -> f64 {
    (d.as_secs_f64() * 1e5).round() / 100.
}

/// The draw time `p` of the frames came in at or under: the nearest rank, so every number is a
/// frame that was really drawn.
fn percentile(sorted: &[Duration], p: f64) -> Duration {
    match sorted.len() {
        0 => Duration::ZERO,
        n => sorted[((p * (n - 1) as f64).round() as usize).min(n - 1)],
    }
}

fn summarize(
    draws: &[Duration],
    presents: &[Instant],
    previous_present: Option<Instant>,
    span: Duration,
) -> Value {
    let mut sorted = draws.to_vec();
    sorted.sort_unstable();
    let mut gap = Duration::ZERO;
    let mut last = previous_present;
    for at in presents {
        if let Some(last) = last {
            gap = gap.max(at.saturating_duration_since(last));
        }
        last = Some(*at);
    }
    json!({
        "count": draws.len(),
        "p50": millis(percentile(&sorted, 0.5)),
        "p95": millis(percentile(&sorted, 0.95)),
        "max": millis(sorted.last().copied().unwrap_or_default()),
        "dropped": draws.iter().filter(|d| **d > BUDGET).count(),
        "presented": presents.len(),
        "gapMax": millis(gap),
        "seconds": (span.as_secs_f64() * 1000.).round() / 1000.,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn draw_times_are_summarized_at_the_nearest_rank() {
        let draws: Vec<Duration> = (1..=20).rev().map(ms).collect();
        let v = summarize(&draws, &[], None, ms(500));
        assert_eq!(v["count"], 20);
        assert_eq!(v["p50"], 11.0);
        assert_eq!(v["p95"], 19.0);
        assert_eq!(v["max"], 20.0);
        // 17..=20 ms are over a 60 Hz frame.
        assert_eq!(v["dropped"], 4);
        assert_eq!(v["seconds"], 0.5);
    }

    #[test]
    fn nothing_drawn_reads_as_zeros() {
        let v = summarize(&[], &[], None, Duration::ZERO);
        assert_eq!(
            (
                v["count"].as_u64(),
                v["max"].as_f64(),
                v["dropped"].as_u64(),
                v["gapMax"].as_f64()
            ),
            (Some(0), Some(0.0), Some(0), Some(0.0))
        );
    }

    #[test]
    fn the_longest_wait_between_presents_counts_across_calls() {
        let start = Instant::now();
        let presents = [
            start + ms(16),
            start + ms(32),
            start + ms(150),
            start + ms(166),
        ];
        // The previous call ended with a frame 4 ms before `start`, so the first interval is 20 ms.
        let v = summarize(&[ms(2); 4], &presents, Some(start - ms(4)), ms(170));
        assert_eq!(v["gapMax"], 118.0);
        assert_eq!(v["presented"], 4);
        let v = summarize(&[ms(2)], &[start + ms(20)], Some(start - ms(40)), ms(60));
        assert_eq!(v["gapMax"], 60.0);
    }
}
