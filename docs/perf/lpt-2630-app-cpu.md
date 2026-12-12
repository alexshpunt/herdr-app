# LPT-2630: where the live App's CPU goes with a few agents

Measured on the user's laptop, on the live App (`0.1.20-fork.215.1`, exe sha256 `BF222727…BAE2`) with the live agents, on 2026-12-11/12. Process kinds and numbers only; no session content. Recordings are not committed; their paths are at the end.

## Result in one paragraph

The live App uses about one full core (median 103%, p95 115%) with 17 live agents, 6 of them working. About half of it is the **main thread running mod scripts**: 357 ms of every second (median) goes to script renders, 60 of them per second, while the window itself is drawn only 12 times per second at about 45 ms per frame. **Drawing terminals costs almost nothing** (0 terminal draws per second at the median, 4 ms/s of window render). Status and title changes are **not** what drives the script renders (0.14 and 0.02 events per second against 60 renders per second). The other half of the App's CPU is **not on the main thread** and the counters can't see it. Two things remain unknown and need a profile or one more counter: which mod the script time belongs to, and what the other threads do.

## How it was measured

| Step | File | Window | What was live |
|---|---|---|---|
| Baseline, counters off | `~/.local/state/herdr-perf/20261211T204900Z.jsonl` (+ `.events.jsonl`) | 20:49:09–20:59:09Z, 121 samples | 7–11 live agents, 3–8 working (**not idle**: the executors of other tasks were running) |
| Counters on | `~/.local/state/herdr-perf-lpt2630/20261212T053410Z.jsonl` (+ `.events.jsonl`), counters in `C:\Users\ZinLaptop\.tmp\lpt-2630\bench-counters.jsonl` | 05:34:20–05:44:10Z, 119 samples, 594 counter seconds | 17 live agents (median; p95 18), median 6 working |

The counters come from `HERDR_APP_BENCH` (`src/bench.rs`), one line per second. The App was restarted twice on the same exe and home (counters on at 05:33Z, off at 05:45Z, through Explorer so the App is not a child of WSL); Core, agents and the preview App (pid 36692) were untouched. The terminals before and after were the same, apart from two agents that finished or were closed by their owners meanwhile. The counters recording ran on its own state directory (`HERDR_PERF_DIR`), because another agent's recorder held the default one. `scripts/perf/event_rates` follows `hc events` read only and counts events per second and label changes (by hash, no values kept).

## Numbers

Median and p95 over the window.

| | Baseline (counters off) | Counters on |
|---|---|---|
| App CPU, % of one core | 86 / 104 | 103 / 115 |
| Live agents | 10 | 17 |
| Working agents | 5 (3–8) | 6 (p95 8) |
| WSL `herdr-core` CPU % | 8.6 / 12.6 | 15.2 / 22.8 |
| Windows `herdr-core` CPU % | 2.5 / 6.6 | 4.1 / 8.4 |
| All Pi processes CPU % | 65 / 171 | 87 / 182 |
| Windows free memory, MB | 2536 median, 42 lowest | 1364 / 3705 (p95) |

The two recordings are different loads (10 vs 17 live agents), so the table does not show a trend, only the level. With 3 to 8 working agents in the baseline the App's CPU is 80–96% at every count, and its correlation with the working count is 0.23: most of the cost is there before agents work.

App counters, per second (median / p95), counters-on window:

| Counter | Value | Meaning |
|---|---|---|
| `scripts` | 60 / 86 | mod script renders |
| `script_ms` | 357 / 510 | time in those script renders |
| `materialize` / `materialize_ms` | 222 / 336 and 29.7 / 42.8 | native rebuilds of what the scripts described |
| `window` | 12 / 17 | window frames rendered |
| `window_ms` | 4.1 / 5.0 | the window's own render |
| `frame_ms` | 544 / 610 | main-thread time from the window's render to the end of its paint, summed over the frames of that second |
| `terminal`, `grid`, `rows` | 0 / 1, 0 / 1, 0 / 0 | terminal draws, grid rebuilds, rebuilt terminal rows |

The smallest second in 594 had 14 script renders, 93 ms of script time and 210 ms of frame time. There is no quiet second.

## Causes and their share

Shares are of the App's median CPU (103% of one core), under the stated assumption.

1. **Script time on the main thread: about 36 points (357 ms/s).** 60 renders a second against 12 window frames means about 5 script renders per frame, about 30 ms of script per frame. This is the largest piece we can see. It is *not* attributed to a mod: `HERDR_APP_BENCH` has one script total. Layout `pierdr` mounts `project-spaces`, `project-status`, `project-tabs`, `project-chrome` (twice), `workspace-chrome`, `pierdr-pane`, `paste-composer` (twice), `changes` and `files`. Of these, only `project-spaces` ever appears in `render-interrupts.log` (the only mod over its 50 ms budget): 12 overruns in 5 minutes on this build (pid 42652, 20:14–20:20Z), median 54 ms, peak 103 ms; the previous build had 376 overruns in 08:29–11:11Z, median 55 ms, peak 133 ms.
2. **Native rebuilds and layout/paint on the main thread: about 3 + 15 points.** `materialize_ms` is 30 ms/s. `frame_ms − script_ms − materialize_ms − window_ms` is about 153 ms/s of layout and painting, assuming all script time falls inside frames (an upper bound for this remainder, since part of the script time runs in event handlers outside frames).
3. **Other threads: about 49 points.** The main thread is busy about 54% of the time (`frame_ms`), the App's total is 103%, so about half of the App's CPU runs elsewhere: the Core connection, event handling, `exec` calls of mods, GPU driver threads. The counters don't cover it. This is the part that needs a profile.
4. **Terminal drawing: about 0.** `terminal` is 0 per second at the median (1 at p95), `rows` 0. Even with 6 agents working, the visible terminal is not what costs time.

## The three suspects

1. **Mods re-render on every status or title change of every agent: no.** In the counters window Core sent 0.14 `status` events per second and 0.02 `title` events per second. The mods ran 60 script renders per second, 14 at the least. The correlation of renders per second with all Core events is 0.22 in the same second and 0.12 or less one second earlier or later.
   What the events *are* is a lead: **39.9 events per second**, of which 31 are `doc` events and 8.5 `labels` events, and 7.7 of those per second change the value of the label `herdr.app.request`. Each such change is a fact event the App receives. Whether they cause renders is not shown (correlation 0.21 with `scripts`, 0.12 with `script_ms`). The saved event-rate counters do not retain document names, so they cannot establish how many of the `doc` events belong to any particular document; see [LPT-2674](https://linear.app/alexshpunt/issue/LPT-2674) for the writer investigation.
   Other triggers that exist in the live mods and were *not* measured: timers (`changes` and `files` every 500 ms, `project-chrome` every 3 s) and the working-agent spinners (`.spin(...)` in several mods).
2. **The sidebar over a large state: likely yes, not measured.** `project-spaces` is the only mod over budget, on the new and the old build, and it runs over a 256 KB `view.json` / 194 KB `shared.json`. Its share of the 357 ms/s is not known because the counter is not per mod.
3. **Drawing the streaming terminal: no.** See cause 4 above.

## What is missing, and why

- **Per-mod script time** (Outcome of the task): `HERDR_APP_BENCH` has no per-mod split. It needs a counter in `crates/herdr-shell` keyed by mod, or a profile.
- **The samply profile** was not taken. The laptop has no `samply`, no `xperf` (Windows Performance Toolkit is not installed), the WSL session is not elevated, the live exe has no PDB (a symbol build of the same revision is needed), and free Windows memory was 1.4–2.3 GB, below the 2.5 GB rule. It needs an install, an elevated Interactive task (`scripts/profile-windows/README.md`) and a decision.

## Draft fix tasks

Each task: Kind and project in its header; each Outcome is a before/after delta from `scripts/perf/recorder` for the same workload (counters on, 10 minutes, same agent count within ±2) and proof that the behavior did not change. No absolute targets.

### 1. Split the App's script time per mod (herdr-app, `crates/herdr-shell`)

*Problem.* The live App spends 357 ms of every second in mod scripts, but `HERDR_APP_BENCH` only has the total, so no mod can be fixed on evidence.
*Outcome.* `HERDR_APP_BENCH` lines carry `script_ms` and `scripts` per mod id; the recorder's summary shows them. Before/after: none (instrumentation); the delta is the new fields present, and the existing totals unchanged within noise in the same workload. The first recording names the share of each mod of the 357 ms/s.

### 2. Fewer script renders per frame (herdr-app / herdr-app-plugins; after 1)

*Problem.* 60 script renders per second against 12 frames, 14 at the least, with weak correlation to Core events. Something renders mods for reasons other than state change.
*Outcome.* The triggers of the top mods are named (timers, spinners, events, own notifications) from the per-mod counters; the ones that render without a visible change stop. Recorder delta, same workload: `scripts` per second, `script_ms` per second and App CPU all lower. Proof that behavior is unchanged: the sidebar, tabs and spinners show the same on screenshots of a test instance.

### 3. Keep `project-spaces` inside its 50 ms render budget on the live state (herdr-app-plugins)

*Problem.* The sidebar is over budget 12 times in 5 minutes on 215.1 (median 54 ms, peak 103 ms), on a 256 KB view state; each overrun is a visible hitch and CPU time on the main thread.
*Outcome.* Recorder delta for the same workload: overruns per hour in `render-interrupts.log` and the mod's `script_ms` per second (after task 1) both lower. Proof: the rendered rows are identical for a fixed state (`scripts/spaces-view.js` test).

### 4. Profile the half of the App's CPU that is not on the main thread (herdr-app; Research)

*Problem.* The main thread is busy about 54% of the time, the App uses 103%; the other 49 points are unexplained.
*Outcome.* One `samply` profile of the live App under normal load, at least 60 s, with function names (`scripts/profile-windows`), and the top threads and functions in a report. Each cause above 5 points of CPU gets its own fix task with a recorder delta. Needs: `samply` and WPT installed on the laptop, an elevated Interactive task, a symbol build of the live revision, free memory ≥ 2.5 GB. The user decides the install.

### 5. Find who changes `herdr.app.request` 7.7 times a second (herdr-app / herdr-core; Research)

*Problem.* Core sends about 40 fact events per second to the App at idle-like load; 31 are `doc` events and 7.7 are changes of one label, `herdr.app.request`. Each reaches the App's main thread.
*Outcome.* The writers of that label and of the `ho.*` documents are named, and the ones that change without a reason are fixed. Recorder + `scripts/perf/event_rates` delta, same workload: events per second and label changes per second lower; the feature that uses the label still works (a request round trip still answers).

## Reproducing the run

Everything above was run from the laptop's WSL; commands in the task's runbook were:

- `herdr-app do app.quit` (pid checked before; preview App must stay alive), then `explorer.exe C:\Users\ZinLaptop\.tmp\lpt-2630\start-bench.cmd` (`set HERDR_APP_BENCH=…` then `start "" "%LOCALAPPDATA%\Programs\herdr-app\herdr-app.exe"`);
- `HERDR_PERF_DIR=… scripts/perf/recorder start --bench 'C:\Users\ZinLaptop\.tmp\lpt-2630\bench-counters.jsonl'` and `scripts/perf/event_rates <file> 600`;
- off: `recorder stop`, `herdr-app do app.quit`, `explorer.exe "%LOCALAPPDATA%\Programs\herdr-app\herdr-app.exe"`.
  Rollback was the plain start of the unchanged exe; nothing was installed or replaced. `app.restart` is not used to switch off, because its relaunch helper inherits `HERDR_APP_BENCH`.
