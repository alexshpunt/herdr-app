# Virtual list benchmark

A mod that holds a `v_virtual_list` of 200,000 rows with heights between 20 and 60 px and measures the window's frame times with `frameStats()` while it:

1. `scroll`: jumps to a new row every 8 ms (the script re-renders each time and passes its `Float64Array` of sizes again);
2. `scroll+resize`: also changes the height of four rows near the window each tick;
3. `scroll+append`: also adds 20 rows every 50 ms, rebuilding the whole size array.

Each phase runs 6 seconds after a 1.5 second warm-up. The mod shows `p95`, `max` and the number of frames over 16.7 ms per phase and writes the full `frameStats()` of each phase to `<app home>/virtual-list-bench-<time>.json`, together with how often its loop ran (`ticks`, `tickGapMax` in ms) and how long its own `render` took (`scriptRenders`, `scriptRenderP95` in ms, which includes handing the sizes to the host).

`props.count` in the layout block (`"content": { "mod": "virtual-list-bench", "props": { "count": 1000 } }`) changes the row count, for a comparison with a small list. The per-item sizes are limited to 1,000,000 rows, so keep `count` below that when the append phase runs.

Run it in a release build of Herdr App with its own `HERDR_APP_HOME`:

```sh
mkdir -p "$HERDR_APP_HOME/mods/virtual-list-bench"
cp main.js mod.json "$HERDR_APP_HOME/mods/virtual-list-bench/"
```

Then show it in a layout block, for example a `layouts/bench.json` with one block `{ "id": "bench", "type": "block", "content": { "mod": "virtual-list-bench" } }` under a `column` root, and switch to it with `herdr-app do layout.switch --name bench`. It starts its run when it first appears.

The target is a p95 under 16 ms in every phase. `frameStats()` covers the whole window, so close other busy panes first.
