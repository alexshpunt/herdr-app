# Herdr App stand

A stand runs a throwaway Herdr App on a **private Windows desktop** of ZinPC and drives it only through its test surface (`herdr-app do`, `status`, `shot`; see [docs/test-surface.md](../../docs/test-surface.md)). It takes no desktop lock, so several stands run at the same time next to the user's own session. LPT-2304.

What it replaces: the per-task `PrivateDesktop.cs`, the scheduled task and `launch.vbs`, the OCR landmark mapper (`landmarks.py`) with its request/reply mailbox, and `points.json` measured from frames. The desktop, the job and the cleanup come from the machine runner `windows-desktops/scripts/private-desktop.sh` (LPT-2292); elements are found by id, label and role with `ui.find` and clicked where they are with `ui.click`.

## Layout

| File | Role |
|---|---|
| `stand.sh` | WSL entry: `install`, `plugins`, `run`, `stop`. Starts the WSL Core, joins the runner's desktop with the worker, and cleans up. |
| `worker.ps1` | Runs on the private desktop: loads the library, builds the fixture, runs the scenario, writes `<run>.worker.json`. |
| `Stand.ps1` | The driver library (below). |
| `Fixture.ps1` | Starts Windows and WSL Cores, real Pi agents, and an App home from a plugins archive. |
| `scenarios/states.ps1` | LPT-2273: the sidebar's Collection / Hierarchy switch states (hover, tooltip, focus ring) at widths 300/260/200/170 and render scales 100/150/175: 84 frames. |
| `scenarios/settings.ps1` | LPT-2278: the Sidebar page a mod declares in App Settings: three choices and a switch, each flipped by its label at four scales, persistence across an App restart. |
| `scenarios/typography.ps1` | LPT-2416: applied and draft native font specimens, Markdown/ANSI alongside a live inert TUI, measured cell-grid invariants, raw settings and status parity, Apply/Undo, zoom and layout precedence. Run once in Paper (`-light` in the run ID) and once in Ink. |
| `scenarios/fonts.ps1` | LPT-2418: shipped Look and Fonts pages at 100% and 150%. Drives the draft, family menu, resets, discard, Apply and Undo. Compares measured preview cell pitch with the live terminal. |
| `scenarios/typography-recheck.ps1` | LPT-2417: Paper/Ink, 100%/150% Interface, Code and Terminal Apply/Undo, Settings controls and byte-preservation recheck. Evidence is under the run's `typography-evidence` directory. |
| `compare-frames.py` | Pixel comparison of two stands' frames that allows for animation noise (Pillow). |
| `fixture-wsl.sh`, `profile/`, `provider/` | WSL Core, per-run Pi snapshots and a scripted local model provider. |
| `scenarios/smoke.ps1` | Release smoke: the personal layout and mods, a real Pi turn and its sidebar row. |
| `scenarios/gui-v2.ps1` | Real Pi TUI and GUI v2 view switches on a synthetic session. |
| `scenarios/notice.ps1` | Pi notifications in Stereo GUI v2, with peer and notice hover captures and App-remount replay. |

## Release check

The release gate is CI plus the `smoke` scenario. For each explicitly selected
candidate, the smoke uses its CI artifacts. An omitted candidate uses the
current published release, verified by its asset hashes. The smoke uses plugins
`main` and records each input's identity. It checks
for mod errors during the first 60 seconds and runs a scripted Pi turn. It does
not run `gui-v2`, theme or scale scenarios.

Run `tools/release-check/release-check.py` from a committed checkout. It checks
candidate ancestry and CI, fetches and verifies the builds, and runs the smoke
on the native runner. The resulting evidence identifies the checked set.
Promotion validates that set, then fast-forwards Core and App in that order. If
the App push fails after Core was released, rerun promotion to finish it.

```sh
python3 tools/release-check/release-check.py --app <app-sha> --core <core-sha> --results /tmp/release-evidence
python3 tools/release-check/release-check.py --app <app-sha> --core <core-sha> --receipt /tmp/release-evidence/release-result.json --promote --dry-run
python3 tools/release-check/release-check.py --app <app-sha> --core <core-sha> --receipt /tmp/release-evidence/release-result.json --promote
```

Omit `--app` or `--core` to use that product's current published release as
the unchanged base; it will not be promoted. `--promote` can also follow a
fresh smoke in the same invocation; `--dry-run` checks promotion without pushing.
Use a new evidence directory outside a repository. The configured clanker Git
credential helper is used for promotion; never force or roll a partially
released pair back.

## Running

Run the stand inside an admitted `native-check` job on ZinPC. The runner supplies its private desktop, scratch directories, and leased snapshot cache. Prepare the Pi source bundles on the controller as described in [profile/README.md](profile/README.md), and provide them to the job with the pinned plugins archive.

When selecting source paths for `native-check`, stage both `--path tools/stand` and `--path defaults/frame/settings`. The latter contains the Settings specimen installed for typography scenarios; `stand.sh install` requires it for every scenario. The prepared Pi bundles and pinned plugins archive are separate inputs, not repository source paths.

```bash
export HERDR_STAND_BUNDLES_DIR=/path/to/prepared-bundles
export HERDR_STAND_APP_COMMIT=<full-app-commit>
export HERDR_STAND_CORE_COMMIT=<full-core-commit>
# Optional: use the Stereo kit's real-size synthetic history for smoke.
export HERDR_STAND_SESSION_SIZE=large
bash tools/stand/stand.sh install
bash tools/stand/stand.sh plugins main <plugins-commit> /path/to/herdr-app-plugins
# Run one scenario per native-check job. Examples (choose one):
bash tools/stand/stand.sh run <run-id> smoke main
bash tools/stand/stand.sh run fonts-private-light-1 fonts main # Paper
bash tools/stand/stand.sh run fonts-private-ink-1 fonts main   # Ink
```

The job requests the App and Core CI artifacts from the runner's cache. Pi and extension versions are named by `snapshot.json` in the bundles; set `HERDR_STAND_SNAPSHOT` to select another snapshot file. Cache entries are shared and read-only; each run has its own App homes under `profile/home/app-<stage>`, Pi profiles, Core state, and Core session named for the run ID. Keeping each App home inside the private HOME lets mods read its data through the App's home-scoped file capabilities. Each prepared App home includes an empty `quota-profiles.json` (`{"profiles":[]}`) so quota profile selection starts with no profiles. The Windows worker joins the runner's desktop rather than creating another one.

A run ID is 6–32 lowercase letters, digits and dashes. `-light` selects the light theme. The result is `stand/result.json` under `PI_NATIVE_RESULT_DIR`, alongside screenshots and worker logs; the native runner can return these with `--results`. Check its `code`, not only the launch receipt. The result includes cache hit/miss and CI run records, snapshot identities, timings and screenshots. `requestedSnapshot` records the selected Pi and extension pins even if preparation fails; it is null if the snapshot file could not be read. App and Core commit fields also record the requested commits when a worker fails before reporting its artifact identities. Scenarios run on separate desktops.

## Offline validation and submission

Before a native submit, prepare a self-contained packet directory whose `spec.json` uses only paths relative to that directory. The selected App commit must contain `tools/stand` and `defaults/frame/settings`; the loader and fixture are extracted from that commit, not from uncommitted worktree edits. The packet also carries the plugins archive and pin, source bundles, optional snapshot override and the exact staged App and Windows/Linux Core build directories (`appDir`, `coreWindowsDir`, `coreLinuxDir`), plus `offline-deps/npm-cache` and a **complete prefilled `offline-deps/snapshot-cache`**; `submission.results` is required because the runner exports `PI_NATIVE_RESULT_DIR` only for `--results`. The snapshot cache must contain every required Pi and extension entry for the selected pins (Pi, the three curated packages, `pierdr-target`, `herdr-orchestration`); a missing entry is refused before npm, and the submit route never fills or fetches cache entries. Validation freezes both cache inputs as gzip tar artifacts, preserving executable bits and symlink targets, and the worker consumes those uploaded bytes rather than the runner's commit-keyed cache. Missing build directories are refused because the runner binary cache is not byte-bound. The validation loader passes the Windows offline npm cache explicitly to PowerShell children and refuses a missing offline cache path before npm. `--work` creates a unique scratch child under the given directory and removes only that child.

```json
{
  "scenario": "smoke",
  "runId": "smoke-123456",
  "source": "/path/to/herdr-app",
  "appRevision": "<full-app-commit>",
  "coreRevision": "<full-core-commit>",
  "appDir": "builds/app",
  "coreWindowsDir": "builds/core-windows",
  "coreLinuxDir": "builds/core-linux",
  "plugins": {"name": "main", "archive": "main.tar.gz", "pin": "main.archive.json"},
  "bundles": "bundles",
  "offlineDeps": {"npmCache": "offline-deps/npm-cache"},
  "submission": {
    "owner": "my-terminal",
    "task": "LPT-0000",
    "nativeCheck": "/path/to/native-runner/scripts/native-check.mjs",
    "results": "/path/to/new-results"
  }
}
```

Run `python3 tools/stand/submit.py validate --spec PACKET/spec.json`. This extracts the App commit's stand sources, freezes every selected input into `validation.json.packet`, verifies the frozen bytes against the input manifest, then runs the real `profile/snapshot.py` loader and fixture `Prepare-Home` in scratch from those frozen bytes with a private scratch cache and no network fetch. It writes `validation.json` and allocates no desktop and starts no App, Core or live profile. Refusals name the loader step and input, for example `pin: pi-stereo-view: snapshot does not match the prepared Stereo bundle`, `package-path: bundles/pi-agent-paste.bundle: package source bundle is missing`, `package-path: appDir: exact staged build directory is required; the runner binary cache is not byte-bound`, `fixture-marker: smoke-input.json: fixture marker does not match the selected inputs`, or `stereo-bundle: pi-stereo-view.bundle: bundle does not provide refs/heads/snapshot`. A `fixtureMarker` packet input is validated against the selected inputs and staged by `stand.sh run` for the fixture `Prepare-Home` check.

`python3 tools/stand/submit.py submit --spec PACKET/spec.json` refuses missing, failed or stale validation before invoking the native runner. It rechecks the original inputs and frozen packet bytes and constructs the single fixed `native-check.mjs` invocation from the validated spec: the App commit's `tools/stand` and `defaults/frame/settings`, frozen `inputs/...` artifacts, the selected scenario/run ID/plugins, the required results destination, a fixed worker script, and a `--preflight` hook that verifies the uploaded source tree, input manifest and every artifact against `validation.json` before admission. The fixed worker resolves `$PWD/inputs/...` in its job source root, copies the plugins and stages the fixture marker, unpacks the uploaded npm and snapshot caches under a permissive extraction umask, points `PI_SNAPSHOT_CACHE` at the uploaded offline cache tool, uses the exact staged App/Core build directories, and runs the selected scenario. No submit command or payload override is accepted, and the runner's commit-keyed App/Core/Pi/extension snapshot cache is not used. If a packet file changes after validation, both the frozen-payload check and the native preflight refuse it.

The separate supported `tools/release-check/release-check.py` path still invokes `native-check.mjs` directly with its verified `fetch-build`/release artifacts, prepared source bundles and plugin git commit; it does **not** yet consume this `submit.py` validation/packet guard. Migrating release-check to build and validate a packet through `submit.py` (or share this preflight manifest) is a separate approved-scope change; until then this guard covers `submit.py` packets only and release-check remains an explicit migration seam.

```sh
python3 tools/stand/submit.py validate --spec PACKET/spec.json
python3 tools/stand/submit.py submit --spec PACKET/spec.json
```

For App diagnostics, set `HERDR_APP_LOG=debug` in the environment of `stand.sh run` (or use a tracing filter such as `warn,herdr_app=debug`). It is passed into the fixture's isolated process environment; without it the App uses its normal default filter. The App's per-start `app-NNN.stdout.log` and `app-NNN.stderr.log`, Windows Core streams, WSL Core journal and available holder logs are collected under `stand/` in `PI_NATIVE_RESULT_DIR`, alongside the worker's stdout and stderr. Core has no equivalent log-level switch; the stand saves its existing diagnostic output. Evidence is raw and may contain credentials or other private data. Use synthetic sessions; keep all results in local evidence folders outside repositories and never commit or upload them.

## The driver library (`Stand.ps1`)

Dot-source it in the worker (`Initialize-Stand`), then:

| Function | What it does |
|---|---|
| `Start-StandApp [-Gate] [-Scale] [-ExtraEnv] [-Ready]` / `Stop-StandApp` | Starts the App on this run's desktop with the run environment and settings (and `HERDR_TEST_INPUT=1` with `-Gate`); `Stop-StandApp` quits it through `app.quit`. |
| `Invoke-App`, `Invoke-AppDo name json`, `Get-AppStatus` | `herdr-app` commands, parsed. |
| `Get-StandWindow`, `Assert-StandWindow` | The App's window as the machine runner sees it (`windows`), with the App's own client size and scale from `window.state`. |
| `Find-UiElements`, `Get-UiElement` | `ui.find` by `id`, `label`, `contains`, `role`, `nth`. |
| `Invoke-UiClick`, `Invoke-UiHover`, `Wait-UiElement` | `ui.click`, `ui.hover`, `ui.wait` on the element found. |
| `Move-StandPointer`, `Send-StandKeys`, `Set-StandScale` | `ui.pointer` move, `ui.key`, `app.test_scale`. |
| `Save-StandShot name` | The App's own `shot` plus a sidecar `<name>.json` (status, size, SHA-256). |
| `Invoke-StandPd`, `Start-StandProcess`, `Wait-StandFor` | The machine runner's commands; a process with the run's environment; a polling wait. |

A scenario file defines `Seed-Fixture` (agents), `Get-HomeShared` (the shared keys of the App home), `Get-SelectedTab` and `Invoke-Scenario`, and records its assertions with `Check`; a failed check fails the run after the frames are saved.

The `fonts` scenario needs an App build with the native typography consumer and the Fonts editor. Compare the `paper-100-*`, `paper-150-*`, `ink-100-*` and `ink-150-*` frames with the accepted From Settings design. `fonts-evidence.json` records cell pitch in both renderers and the driver's time from the size-step click to an enabled Apply. This timing includes the test driver's command and wait overhead; it is not display latency.

To use a different Stereo commit, set `STAND_STEREO_REVISION` before preparing sources as described in [profile/README.md](profile/README.md).

A scenario is a `scenarios/<name>.ps1` file with a matching `scenarios/<name>.provider.json`. Names contain lowercase letters, digits and hyphens, beginning with a letter or digit. The stand discovers and installs these pairs automatically.

The private WSL Core prepends its run's `bin/` directory to `PATH`. A scenario may put a fixture executable there before starting the App; the directory is per-run and does not modify shared snapshots.

## Comparing two stands

`compare-frames.py A1 A2 B1 B2` takes two runs of the reference stand and two of the stand under test. A pixel is noise when it differs between the two runs of one side (grown by 2 px); a frame is equal when the sides differ nowhere else. Differences that remain are printed with their bounding box and have to be explained by reading the frames. The ones met so far: a tooltip anchored to a pointer that sits 1 px elsewhere (an element's exact center, against a point measured from a frame), a notice card that has or has not timed out, and an agent's age label that has or has not rolled from `1m` to `2m`.

## What still needs the visible desktop and the lock

A stand cannot cover these; take the desktop lock (`desktop-lock.sh run`, for the step only) and run them on the visible desktop:

- the OS cursor: its shape and position, and anything that reads `GetCursorPos`;
- real drag capture outside the window (mouse capture that leaves the client area);
- IME and composition;
- real focus and foreground behaviour: `SetForegroundWindow`, activation, chords that go through the OS;
- the clipboard (shared per window station) and drag and drop with other programs;
- real DPI changes and moves between monitors (the stand switches the render scale in place with `app.test_scale`; the OS is not touched);
- frame timing and performance against the physical monitor;
- adopted native windows and other programs' windows;
- anything that needs another program's window to be on the visible desktop.

Everything else, such as starting an isolated App, clicking and hovering elements, keys and text, window size, render scale, screenshots, settings and persistence across a restart, runs on a private desktop without the lock.

## Not covered by the ports

The Pi extensions pages of LPT-2278 (baseline against candidate App, a Pi host, 24 frame pairs per theme) stay on their own stand: they compare two App builds and need a Pi install, not the test surface.
