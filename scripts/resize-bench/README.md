# Resize benchmark

A mod with two `v_virtual_list` panes of monospace text, like the Stereo View GUI. It samples `frameStats()` every 250 ms for `props.seconds` seconds (default 60) and writes the samples to `<app home>/resize-bench-<time>.json`: `{ at, count, p50, p95, max, dropped, sizeP95, rangeItems, rangeBuildMax, renderMax }` per sample (`at` is ms since the start; the file name's time is the last sample's wall-clock time).

`props.mode`:

- `lines` (default): every item is one line of three colored runs, 6,000 items per pane.
- `wrapped`: every item is a paragraph the host wraps to the pane's width; the mod measures the pane (`on_size_change`) and passes new item sizes (a `Float64Array`) when the width changes.
- `prewrapped`: the mod wraps the paragraphs into lines itself, one `div` per line.
- `stereo`: 4.5k and 7.5k items, each a column of one-line rows (the first 300 items have 80-99 rows), so about 200 rows are built per pane. `props.wrapRows: true` leaves `whitespace_nowrap` off the rows.

It only draws and samples. `resize.ps1` resizes the window from outside (8 sizes, 0.6 s apart) and writes the time of every step; run it in the desktop session. Compare the samples that contain a size change with the idle ones.

Install it like `scripts/virtual-list-bench`: copy `main.js` and `mod.json` to `<HERDR_APP_HOME>/mods/resize-bench/` and show it in a layout block.

**The synthetic modes do not show what a real mod costs.** Rows of repeated text hit the line layout cache, so all modes stay under 10 ms per frame while resizing. Resizing with Stereo View's real content (every row a distinct string, whole items of ~100 rows built) gave 20-66 ms frames. Profile the real mod, see `scripts/profile-windows`.
