# Herdr App stand

A stand runs a throwaway Herdr App on a **private Windows desktop** of ZinPC and drives it only through its test surface (`herdr-app do`, `status`, `shot`; see [docs/test-surface.md](../../docs/test-surface.md)). It takes no desktop lock, so several stands run at the same time next to the user's own session. LPT-2304.

What it replaces: the per-task `PrivateDesktop.cs`, the scheduled task and `launch.vbs`, the OCR landmark mapper (`landmarks.py`) with its request/reply mailbox, and `points.json` measured from frames. The desktop, the job and the cleanup come from the machine runner `windows-desktops/scripts/private-desktop.sh` (LPT-2292); elements are found by id, label and role with `ui.find` and clicked where they are with `ui.click`.

## Layout

| File | Role |
|---|---|
| `stand.sh` | WSL entry: `install`, `release`, `plugins`, `run`, `stop`. Starts the WSL Core, then `private-desktop.sh run` with the worker, and cleans up. |
| `worker.ps1` | Runs on the private desktop: loads the library, builds the fixture, runs the scenario, writes `<run>.worker.json`. |
| `Stand.ps1` | The driver library (below). |
| `Fixture.ps1` | One isolated world per run: private Windows Core, private WSL Core `fixture-wsl`, inert Pi agents, an App home from a pinned plugins archive, preflight proofs of isolation. |
| `scenarios/states.ps1` | LPT-2273: the sidebar's Collection / Hierarchy switch states (hover, tooltip, focus ring) at widths 300/260/200/170 and render scales 100/150/175: 84 frames. |
| `scenarios/settings.ps1` | LPT-2278: the Sidebar page a mod declares in App Settings: three choices and a switch, each flipped by its label at four scales, persistence across an App restart. |
| `scenarios/typography.ps1` | LPT-2416: applied and draft native font specimens, raw settings and status parity, Apply/Undo, zoom and layout precedence. Run once in Paper (`-light` in the run ID) and once in Ink. |
| `compare-frames.py` | Pixel comparison of two stands' frames that allows for animation noise (Pillow). |
| `fixture-wsl.sh`, `probe-*.ps1`, `probe-wsl.py`, `pi-stub.*`, `inert-*` | The WSL Core and the inert Pi agents, and the checks that they are isolated and credential-free. |

## Running

On ZinPC, in WSL, from a checkout of this folder:

```bash
bash tools/stand/stand.sh install                      # copies the scripts to the stand home (both sides)
bash tools/stand/stand.sh release /path/build/app      # CI windows-build directory with manifest.json
# Alternatively: bash tools/stand/stand.sh release /path/herdr-app.exe
export HERDR_STAND_CORE_WINDOWS_DIR=/path/build/core-windows
export HERDR_STAND_CORE_LINUX_DIR=/path/build/core-linux
bash tools/stand/stand.sh plugins main COMMIT          # a herdr-app-plugins commit as plugins/main.tar.gz + pin
bash tools/stand/stand.sh run stand-dark-states-1 states main
bash tools/stand/stand.sh run stand-dark-set-1 settings main
```

`run RUN_ID SCENARIO PLUGINS`: the run ID is 6-32 characters of lowercase letters, digits and dashes (it names the private desktop `pd-RUN_ID`), and `-light` in it picks the light theme. `run` refuses to start when an installed script differs from the checkout, so a stale copy cannot be tested by mistake. Start every run as an admission job (`PI_WORKER_MEM=512M PI_WORKER_WINDOWS_MEM=2G`, see the remote-machines skill) and read the result from `runs\<RUN_ID>.result.json` (`code` 0 = every check passed), not from the job's exit code. Frames, sidecar JSON, `checks.json` and `<run>.worker.json` (the stage and the error of a failed run) are under `C:\Users\user\.tmp\herdr-stand\runs\run-<RUN_ID>`. Delete a run folder when you are done with it.

The stand home is `C:\Users\user\.tmp\herdr-stand` (`/mnt/c/Users/user/.tmp/herdr-stand` in WSL) and `/home/user/.tmp/herdr-stand`. Fetch the App `windows-build` and Core `windows-build` and `linux-build` artifacts with the remote-machines `fetch-build.mjs` script; the native-check runner can deliver them under `build/app`, `build/core-windows` and `build/core-linux`. Each directory must retain its CI `manifest.json`. Every listed file is checked before either Core starts and copied into the run's private folder. Use a Core build with `HC_NO_REGISTRY_ENV` support: the stand sets it to prevent the Windows registry from replacing private environment paths.

`HERDR_STAND_CORE_WINDOWS_DIR` is required; the old Windows fixture no longer exists. If `HERDR_STAND_CORE_LINUX_DIR` is unset, the stand retains the pinned `/home/user/herdr-fixture-core/herdr-core` fallback. The result records each Core's commit, run ID, binary SHA-256 and version; it records the same App identity when the release came from a manifest. A bare executable remains supported without App CI identity.

Set `HERDR_STAND_INSTANCE` to a task-specific label for **each** command when testing a candidate beside another stand. It suffixes both stand homes with that label, including the scripts and release binary. Run IDs still need to be unique across all stand instances. Inside native-check, the stand uses the job's `PI_NATIVE_WINDOWS_TMP` and `PI_NATIVE_WSL_TMP` scratch roots instead; the runner removes them after the job.

A run takes about three minutes. Two scenarios (or four) run at once on separate desktops.

## The driver library (`Stand.ps1`)

Dot-source it in the worker (`Initialize-Stand`), then:

| Function | What it does |
|---|---|
| `Start-StandApp [-Gate] [-Scale] [-ExtraEnv] [-Ready]` / `Stop-StandApp` | Starts the App on this run's desktop with the run's environment map only (and `HERDR_TEST_INPUT=1` with `-Gate`); `Stop-StandApp` quits it through `app.quit`. |
| `Invoke-App`, `Invoke-AppDo name json`, `Get-AppStatus` | `herdr-app` commands, parsed. |
| `Get-StandWindow`, `Assert-StandWindow` | The App's window as the machine runner sees it (`windows`), with the App's own client size and scale from `window.state`. |
| `Find-UiElements`, `Get-UiElement` | `ui.find` by `id`, `label`, `contains`, `role`, `nth`. |
| `Invoke-UiClick`, `Invoke-UiHover`, `Wait-UiElement` | `ui.click`, `ui.hover`, `ui.wait` on the element found. |
| `Move-StandPointer`, `Send-StandKeys`, `Set-StandScale` | `ui.pointer` move, `ui.key`, `app.test_scale`. |
| `Save-StandShot name` | The App's own `shot` plus a sidecar `<name>.json` (status, size, SHA-256). |
| `Invoke-StandPd`, `Start-StandProcess`, `Wait-StandFor` | The machine runner's commands; a process with exactly the run's environment; a polling wait. |

A scenario file defines `Seed-Fixture` (agents), `Get-HomeShared` (the shared keys of the App home), `Get-SelectedTab` and `Invoke-Scenario`, and records its assertions with `Check`; a failed check fails the run after the frames are saved.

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
