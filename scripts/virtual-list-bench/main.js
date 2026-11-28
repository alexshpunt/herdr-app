// Benchmark mod: a virtual list of 200,000 rows of different heights that scrolls, changes sizes
// and grows while `frameStats()` records the window's frame times. See README.md.
//
// It is not a shipped mod. Copy this folder to `<HERDR_APP_HOME>/mods/virtual-list-bench/` and show
// it in a layout block (`{ "type": "block", "content": { "mod": "virtual-list-bench" } }`). It
// runs its phases once, shows the numbers and writes them to
// `<app home>/virtual-list-bench-<time>.json`.

import { View, div } from "gpui-kit";
import { v_flex, h_flex, v_virtual_list, VirtualListScrollHandle } from "gpui-base";
import { frameStats, appHome, writeTextFile, theme, checking, props } from "herdr";

const COUNT = 200000;
const TICK_MS = 8;
const WARMUP_MS = 1500;
const PHASE_MS = 6000;

const PHASES = [
  { name: "scroll", note: "jump the list to a new row every tick; the script re-renders each time" },
  { name: "scroll+resize", note: "also change the height of four rows near the window each tick" },
  { name: "scroll+append", note: "also add 20 rows at the end every 50 ms (the whole array is rebuilt)" },
];

// Heights between 20 and 60 px, the same every run.
const heightOf = (index) => 20 + ((index * 37) % 41);

export default class VirtualListBench extends View {
  init(_props, cx) {
    // `props.count` in the layout block overrides the size, for a comparison with a small list.
    this.count = Number(props()?.count) || COUNT;
    this.sizes = new Float64Array(this.count);
    for (let index = 0; index < this.count; index++) this.sizes[index] = heightOf(index);
    this.scroll = VirtualListScrollHandle.new();
    this.position = 0;
    this.direction = 1;
    this.phase = -1; // -1 warm-up, then an index into PHASES, then PHASES.length when done
    this.results = [];
    this.appended = 0;
    this.sinceAppend = 0;
    this.started = Date.now();
    this.phaseStarted = this.started;
    this.ticks = 0;
    this.tickGapMax = 0;
    this.lastTick = this.started;
    this.renderTimes = [];
    if (checking()) return;
    frameStats(); // starts the recording
    cx.timer.every(TICK_MS, (cx) => this.tick(cx));
  }

  tick(cx) {
    if (this.phase >= PHASES.length) return;
    const now = Date.now();
    // How often the loop runs, and how long it waits between two runs: a script render that is
    // slow shows here even when `frameStats()` (the window's draw time) does not.
    this.ticks += 1;
    this.tickGapMax = Math.max(this.tickGapMax, now - this.lastTick);
    this.lastTick = now;
    const limit = this.phase < 0 ? WARMUP_MS : PHASE_MS;
    if (now - this.phaseStarted >= limit) {
      const stats = frameStats();
      if (this.phase >= 0) {
        const renders = this.renderTimes.sort((a, b) => a - b);
        this.results.push({
          phase: PHASES[this.phase].name,
          rows: this.count,
          ...stats,
          ticks: this.ticks,
          tickGapMax: this.tickGapMax,
          scriptRenders: renders.length,
          scriptRenderP95: renders.length ? renders[Math.floor(renders.length * 0.95)] : 0,
        });
      }
      this.ticks = 0;
      this.tickGapMax = 0;
      this.renderTimes = [];
      this.phase += 1;
      this.phaseStarted = now;
      if (this.phase >= PHASES.length) {
        this.finish(cx);
        return;
      }
    }
    // Jump through the list, bouncing between its ends.
    this.position += this.direction * 53;
    if (this.position >= this.count - 1 || this.position <= 0) {
      this.direction = -this.direction;
      this.position = Math.max(0, Math.min(this.count - 1, this.position));
    }
    this.scroll.scroll_to_item(this.position);
    if (this.phase >= 1) {
      for (let k = 0; k < 4; k++) {
        const index = Math.min(this.count - 1, this.position + k * 7);
        this.sizes[index] = this.sizes[index] === 20 ? 60 : 20;
      }
    }
    if (this.phase >= 2) {
      this.sinceAppend += TICK_MS;
      if (this.sinceAppend >= 50) {
        this.sinceAppend = 0;
        const bigger = new Float64Array(this.count + 20);
        bigger.set(this.sizes);
        for (let k = 0; k < 20; k++) bigger[this.count + k] = heightOf(this.count + k);
        this.sizes = bigger;
        this.count += 20;
        this.appended += 20;
      }
    }
    cx.notify();
  }

  finish(cx) {
    const verdict = this.results.map((r) => `${r.phase}: p95 ${r.p95} ms, max ${r.max} ms, ${r.dropped}/${r.count} over 16.7 ms`);
    this.summary = verdict;
    writeTextFile(`${appHome()}/virtual-list-bench-${Date.now()}.json`, JSON.stringify(this.results, null, 2), null)
      .catch((error) => { this.summary = [...verdict, `could not write the results: ${error}`]; cx.notify(); });
    cx.notify();
  }

  render(cx) {
    const began = Date.now();
    const view = this.describe(cx);
    this.renderTimes.push(Date.now() - began);
    return view;
  }

  describe(cx) {
    const t = theme();
    const done = this.phase >= PHASES.length;
    const title = done
      ? "Done"
      : this.phase < 0 ? "Warming up" : `${PHASES[this.phase].name}: ${PHASES[this.phase].note}`;
    return v_flex().size_full().bg(t.surface).text_size(12)
      .child(
        v_flex().flex_none().p(8).gap(2).bg(t.raised)
          .child(div().text_color(t.foreground).child(`${this.count} rows (${this.appended} appended) - ${title}`))
          .children((this.summary ?? []).map((line) => div().text_color(t.muted).child(line))),
      )
      .child(
        div().flex_1().min_h(0).child(
          v_virtual_list("bench-rows", this.count, this.sizes, (index) => String(index), (range) => {
            const rows = [];
            for (let index = range.start; index < range.end; index++) {
              rows.push(
                h_flex().w_full().h(this.sizes[index]).px(8).items_center()
                  .bg(index % 2 ? t.surface : t.raised)
                  .child(div().text_color(t.foreground).child(`row ${index}  (${this.sizes[index]} px)`)),
              );
            }
            return rows;
          }).track_scroll(this.scroll),
        ),
      );
  }
}
