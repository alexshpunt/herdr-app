# Virtual list benchmark

A mod that holds a `v_virtual_list` of 200,000 rows with heights between 20 and 60 px and measures the window's frame times with `frameStats()` while it:

1. `scroll`: jumps to a new row every 8 ms (the script re-renders each time and passes its `Float64Array` of sizes again);
2. `scroll+resize`: also changes the height of four rows near the window each tick;
3. `scroll+append`: also adds 20 rows every 50 ms, rebuilding the whole size array.

Each phase runs 6 seconds after a 1.5 second warm-up. The mod shows `p95`, `max` and the number of frames over 16.7 ms per phase and writes the full `frameStats()` of each phase to `<app home>/virtual-list-bench-<time>.json`.

Run it in a release build of Herdr App with its own `HERDR_APP_HOME`:

```sh
mkdir -p "$HERDR_APP_HOME/mods/virtual-list-bench"
cp main.js mod.json "$HERDR_APP_HOME/mods/virtual-list-bench/"
```

The target is a p95 under 16 ms in every phase. `frameStats()` covers the whole window, so close other busy panes first.
