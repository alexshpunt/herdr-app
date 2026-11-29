# Profile the Herdr App host on Windows

How the host's frame cost was profiled (LPT-1955): a sampling profile of one instance, with Rust function names, summed by function over a time window or over the slow frames only.

1. **Build with symbols.** `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release`, preferably with its own `CARGO_TARGET_DIR`. The `.pdb` stays next to the exe in `target/release`; copy both next to the exe you run.
2. **Install `xperf`.** `samply` records with ETW and needs the Windows Performance Toolkit: `adksetup.exe /quiet /features OptionId.WindowsPerformanceToolkit` (from `https://go.microsoft.com/fwlink/?linkid=2243390`, elevated). Install `samply` from its GitHub release (`samply-x86_64-pc-windows-msvc.zip`).
3. **Record, elevated, in the desktop session.** Run `samply record --save-only --no-open --rate 2000 --unstable-presymbolicate --duration 70 -o prof.json.gz herdr-app.exe` from a one-off Interactive scheduled task with `-RunLevel Highest` (the same environment variables as your test instance: `HERDR_APP_HOME`, `HC_SESSION`). Drive the instance during the recording, and run any helper that moves its window elevated too (UIPI blocks a lower-integrity process). Quit the instance with `herdr-app do app.quit` after the duration; `samply` writes the files then.
4. **Name the functions.** `samply`'s own symbols for the exe are `fun_<address>` only. `pdbdump` writes every procedure of the `.pdb` with a demangled name: `cargo run --release --manifest-path pdbdump/Cargo.toml -- herdr_app.pdb syms.tsv`.
5. **Analyze** with Node, in a folder with `prof.json.gz`, `prof.json.syms.json` and `syms.tsv` (set `PROFILE_DIR`; epoch milliseconds select the window, for example the step log of `scripts/resize-bench/resize.ps1`):
   - `node analyze.js <t0> <t1> [threadIndexes|all] [top] [regex]`: inclusive and self time per function of the busiest threads in the window.
   - `node slow-frames.js <t0> <t1> <minMs> [top]`: the main thread's busy runs of at least `minMs`, a table per run and the functions they spend time in, with the same split for the short runs.

The main thread runs JavaScript (`JS_Call`, `call_render_once`, `render_range`), layout (`compute_layout`, `shape_text`) and painting in one frame; the split shows which part to fix.
