// Benchmark mod for the host's cost of resizing the window: two virtual lists side by side of
// monospace text, like the Stereo View GUI, with `frameStats()` sampled every 250 ms.
//
// The mod only draws and samples; something else resizes the window (see README.md). It records
// the samples for `props.seconds` (default 60) and then writes them to
// `<app home>/resize-bench-<time>.json`.
//
// `props.mode`:
//   "lines" (default)  every item is one line of three colored runs, no wrapping;
//   "wrapped"          every item is a paragraph the host wraps to the pane's width; the mod
//                      measures the pane (`on_size_change`) and passes new item sizes
//                      (a `Float64Array`) whenever the width changes;
//   "prewrapped"       the mod wraps the paragraphs itself at the pane's width into lines, one
//                      `div` per line, like Stereo View.

import { View, div } from "gpui-kit";
import { h_flex, v_flex, v_virtual_list } from "gpui-base";
import { frameStats, appHome, writeTextFile, theme, checking, props, settings } from "herdr";

const ROW = 18;
const SAMPLE_MS = 250;
const WORDS = ["const", "render", "frame", "layout", "width", "items", "text", "shape", "cache", "line"];

// Text of 40-400 characters, the same every run.
const textOf = (index, long) => {
  const n = long ? 40 + ((index * 53) % 361) : 40 + ((index * 53) % 121);
  let text = "";
  for (let k = 0; text.length < n; k++) text += WORDS[(index + k * 7) % WORDS.length] + " ";
  return text.slice(0, n);
};

const rowsOf = (index) => (index < 300 ? 80 + (index % 20) : 1 + ((index * 37) % 50));

const split3 = (text) => {
  const cut = Math.floor(text.length / 3);
  return [text.slice(0, cut), text.slice(cut, 2 * cut), text.slice(2 * cut)];
};

// Greedy word wrap at `cols` characters.
const wrap = (text, cols) => {
  const lines = [];
  let line = "";
  for (const word of text.split(" ")) {
    if (line.length + word.length + 1 > cols && line.length) { lines.push(line); line = ""; }
    line += (line.length ? " " : "") + word;
  }
  lines.push(line);
  return lines;
};

export default class ResizeBench extends View {
  init(_props, cx) {
    const p = props() ?? {};
    this.items = Number(p.items) || 6000;
    this.seconds = Number(p.seconds) || 60;
    this.mode = p.mode ?? "lines";
    // "stereo" rows without `whitespace_nowrap`: the host lays their text out for the pane's width.
    this.wrapRows = p.wrapRows === true;
    this.samples = [];
    this.started = Date.now();
    this.done = false;
    this.paneWidth = { left: 600, right: 600 };
    this.texts = [];
    for (let index = 0; index < this.items * 2; index++) this.texts.push(textOf(index, this.mode !== "lines"));
    this.counts = { left: this.items, right: this.items };
    this.sizes = { left: new Float64Array(this.items).fill(ROW), right: new Float64Array(this.items).fill(ROW) };
    if (this.mode === "stereo") {
      // Like Stereo View: lists of 4.5k and 7.5k items, each item a column of one-line rows (the
      // first 300 items have 80-99 rows, the rest 1-50), so about 300 rows are built per list.
      this.items = 7500;
      this.counts = { left: 4500, right: 7500 };
      this.sizes = { left: new Float64Array(4500), right: new Float64Array(7500) };
      for (const side of ["left", "right"]) {
        for (let index = 0; index < this.counts[side]; index++) this.sizes[side][index] = rowsOf(index) * ROW;
      }
    }
    this.sizedAt = { left: 0, right: 0 };
    this.sizeMs = [];
    this.rangeBuildMs = [];
    this.renderMs = [];
    this.rangeItems = 0;
    if (checking()) return;
    frameStats();
    cx.timer.every(SAMPLE_MS, (cx) => this.sample(cx));
  }

  sample(cx) {
    if (this.done) return;
    const now = Date.now();
    const build = this.rangeBuildMs.sort((a, b) => a - b);
    const render = this.renderMs.sort((a, b) => a - b);
    this.samples.push({
      at: now - this.started,
      ...frameStats(),
      sizeP95: this.takeSizeMs(),
      rangeItems: this.rangeItems,
      rangeBuildMax: build.length ? build[build.length - 1] : 0,
      renderMax: render.length ? render[render.length - 1] : 0,
    });
    this.rangeBuildMs = [];
    this.renderMs = [];
    if (now - this.started >= this.seconds * 1000) {
      this.done = true;
      writeTextFile(`${appHome()}/resize-bench-${now}.json`, JSON.stringify(this.samples), null).catch(() => {});
    }
    cx.notify();
  }

  takeSizeMs() {
    const sorted = this.sizeMs.sort((a, b) => a - b);
    this.sizeMs = [];
    return sorted.length ? sorted[Math.floor(sorted.length * 0.95)] : 0;
  }

  // Item heights at the pane's current width, recomputed only when the width changed.
  sizesFor(side, offset) {
    const width = this.paneWidth[side];
    if (this.mode === "lines" || this.mode === "stereo" || this.sizedAt[side] === width) return this.sizes[side];
    const began = Date.now();
    const cols = Math.max(10, Math.floor((width - 16) / 8));
    const sizes = this.sizes[side];
    for (let index = 0; index < this.items; index++) {
      const text = this.texts[index + offset];
      // Estimated from the length: wrapping 6,000 paragraphs here would take more than a render's
      // 50 ms budget (the Stereo View mod gets exact heights from Pi for that reason).
      sizes[index] = Math.ceil(text.length / cols) * ROW;
    }
    this.sizedAt[side] = width;
    this.sizeMs.push(Date.now() - began);
    return sizes;
  }

  pane(side, offset) {
    const t = theme();
    const colors = [t.foreground, t.accent, t.muted];
    const sizes = this.sizesFor(side, offset);
    const cols = Math.max(10, Math.floor((this.paneWidth[side] - 16) / 8));
    return div().id("pane-" + side).flex_1().min_w(0).h_full()
      .on_size_change((size, cx) => {
        const width = Math.round(size.width / (settings().zoom ?? 1));
        if (width !== this.paneWidth[side]) { this.paneWidth[side] = width; cx.notify(); }
      })
      .child(
        v_virtual_list("resize-" + side, this.counts[side], sizes, (index) => String(index), (range) => {
          const began = Date.now();
          const rows = [];
          this.rangeItems = range.end - range.start;
          this.rangeMs = () => Date.now() - began;
          for (let index = range.start; index < range.end; index++) {
            const text = this.texts[(index + offset) % this.texts.length];
            const bg = index % 2 ? t.surface : t.raised;
            if (this.mode === "stereo") {
              const box = v_flex().w_full().h(sizes[index]).px(8).bg(bg);
              for (let r = 0, n = rowsOf(index); r < n; r++) {
                const row = div().h(ROW).text_color(colors[r % 3]).child(text.slice(r % 7));
                box.child(this.wrapRows ? row : row.whitespace_nowrap());
              }
              rows.push(box);
            } else if (this.mode === "lines") {
              const row = h_flex().w_full().h(ROW).px(8).items_center().whitespace_nowrap().bg(bg);
              split3(text).forEach((part, k) => row.child(div().text_color(colors[k]).child(part)));
              rows.push(row);
            } else if (this.mode === "wrapped") {
              rows.push(div().w_full().h(sizes[index]).px(8).bg(bg).text_color(t.foreground).child(text));
            } else {
              const box = v_flex().w_full().h(sizes[index]).px(8).bg(bg).overflow_hidden();
              wrap(text, cols).forEach((line) => {
                const row = h_flex().h(ROW).items_center().whitespace_nowrap();
                split3(line).forEach((part, k) => row.child(div().text_color(colors[k]).child(part)));
                box.child(row);
              });
              rows.push(box);
            }
          }
          this.rangeBuildMs.push(Date.now() - began);
          return rows;
        }),
      );
  }

  render(cx) {
    const began = Date.now();
    const view = this.describe(cx);
    this.renderMs.push(Date.now() - began);
    return view;
  }

  describe(cx) {
    const t = theme();
    const last = this.samples[this.samples.length - 1];
    return v_flex().size_full().bg(t.surface).text_size(13).font_family(settings().font_family ?? "JetBrains Mono")
      .child(div().flex_none().h(24).px(8).bg(t.raised).text_color(t.foreground)
        .child(`${this.mode} ${this.done ? "done" : "sampling"} ${this.samples.length} samples` + (last ? `, last max ${last.max} ms` : "")))
      .child(h_flex().flex_1().min_h(0).child(this.pane("left", 0)).child(this.pane("right", this.items)));
  }
}
