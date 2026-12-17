# Herdr

Herdr is a desktop app for terminals and coding agents. Keep work in spaces, see which agents need you, and leave terminals running when you close the window.

## Install

### Linux and macOS

```sh
curl -fsSL https://releases.herdr.dev/app/install.sh | sh
```

Linux needs a desktop session, a working Vulkan driver and WebKitGTK 4.1 (`libwebkit2gtk-4.1-0` on Debian/Ubuntu). macOS builds are available for Apple Silicon; Intel Mac users can [build from source](#build-from-source). Linux builds are x86-64 and ARM64.

The installer adds Herdr to your apps and puts the command in `~/.local/bin`.
Add that folder to your PATH if the installer asks.
On macOS the app lives in `~/Applications/Herdr.app`.
For drag-and-drop installation on Apple Silicon, download [Herdr.dmg](https://releases.herdr.dev/app/Herdr.dmg) and drag Herdr to Applications.

On macOS (Apple Silicon), you can also install with [Homebrew](https://brew.sh/):

```sh
brew install --cask herdr-app
```

### Windows

Run in PowerShell on x64 Windows with curl and tar installed (Windows 10 1803 or newer):

```powershell
irm https://releases.herdr.dev/app/install.ps1 | iex
```

Herdr appears in the Start menu. The installer adds `%LOCALAPPDATA%\Programs\herdr-app` to your user PATH. Open a new terminal to pick it up.

The shell and PowerShell installers download and run code. Read the [shell installer](distribution/install.sh) or [PowerShell installer](distribution/install.ps1) first if you prefer.
They also install [herdr-core](https://github.com/herdrdev/herdr-core) if it is missing.
The app can help install or update a core it cannot use.

On Windows, uninstall Herdr from **Settings → Apps → Installed apps**.
Your settings, mods, and herdr-core are kept (to remove herdr-core too, close your terminals and delete `%LOCALAPPDATA%\Programs\herdr-core`).

## Find your work

A **space** holds work on one machine, usually in one repo. Each space has **tabs**. Split a tab into **panes** to put terminals or mod panels beside each other.

An unnamed space follows its first terminal's folder. Name a space or tab when you want a label that stays.
New tabs start in the focused terminal's folder.

The agents sidebar brings agents from your spaces into one list, including workers started by another agent.
Agents that report status show as:

- **Working:** still busy.
- **Blocked:** waiting for you.
- **Done:** finished while you were looking elsewhere.
- **Idle:** not working, or a finished agent you have looked at.

Click an agent to see it. A worker without a pane opens in **peek**, over your tab. Keep it as a tab if you want it beside your other work.
Ctrl-click a live terminal address in terminal text to peek at it; use Cmd-click on macOS.
An address such as `t7` means a terminal on the same machine as the terminal showing it. `vps/t7` names one on another machine.
Ctrl-click (Cmd-click) a URL or a file path in terminal text to open it: in the system's browser or program, or in a Herdr tab when a mod shows links in tabs (one waiting in `nextLink()`). A file path counts when it exists on the terminal's machine; in a WSL or SSH terminal it is checked there when clicked. `:42` or `:42:7` after it names a line and column. Agents open links the same way with `herdr-app do link.open`, and a link in a browser tab that asks for a new window goes there too.

The window arranges terminals. The core runs them.
Closing the window leaves them running; closing a pane or tab ends its terminals.
After a reboot or core crash, kept panes come back in their last folders.
A program that tells the terminal how to resume it ([OSC 7577](https://www.superlogical.com/rex/docs/build/program-resume), pi does) starts again there; other panes get a fresh shell.

## Open websites

Choose **GitHub**, **Notion** or **Website…** from the **+** menu to open a site in a tab. GitHub opens the repository from the focused terminal's Git `origin`, or the space folder if no terminal is focused. If the remote is not a GitHub repository or cannot be read, it opens the GitHub home page. Notion opens the app directly. For another site, enter an HTTP or HTTPS URL.

Browser tabs share data that persists when Herdr restarts. Some sign-in providers, including Google, block sign-in in embedded browsers; use a supported alternative such as email or password when available. **Open externally** opens the current page in the system browser, which has its own sign-in state.

Choose **Linear** from the **+** menu to open it in a tab. Herdr looks for `.linear-project` in the focused terminal's folder, then at the Git root if the file is absent. For a remote space, it reads the file on that machine. The file contains the Linear workspace slug and project UUID:

```json
{"workspace":"my-workspace","project":"00000000-0000-0000-0000-000000000000"}
```

If the file is missing or invalid, the tab opens Linear without a project. Sign in with email and enter the code from Linear's email in the tab.

## Work on another machine

Add an SSH machine from Settings → Machines or the sidebar's Add machine action.
Pick a host from your SSH config or type how SSH reaches it.
Spaces on that machine run their terminals there, not on your computer.

Each machine keeps its spaces, tabs and splits in its core. Connected screens share that structure and the live terminals, but keep their own focus and zoom.
Remote work keeps running when your local window closes or your laptop sleeps, as long as the remote machine and core stay up.

### Paste images into a remote terminal

Ctrl+V sends clipboard images and copied raster image files to the focused remote terminal. If an image exceeds Core's 8 MiB limit, Herdr pastes only the path to a smaller PNG. Pi attaches that preview. The original's computer and path appear only in the App notification.

A copied file stays where it was. For a clipboard bitmap without a file, Herdr saves a private full-resolution copy when it reports a preview or an error. Click the notification to open the original on the computer running the App. Saved copies are owner-only on Unix; on Windows, their access list grants access only to the owner and SYSTEM.

Herdr does not delete retained originals automatically. Delete copies you no longer need from `%USERPROFILE%\.config\herdr-app\clipboard-images` on Windows or `~/.config/herdr-app/clipboard-images` on Unix. If you set `HERDR_APP_HOME` or `XDG_CONFIG_HOME`, use the `clipboard-images` folder inside the configured App home.

### Pi orchestration extension

Herdr carries its Pi orchestration extension in the app executable. When a machine connects, Herdr installs or updates the managed extension in `~/.pi/agent/extensions/herdr-orchestration/` on that machine, not on the viewing computer. It checks the installation again before launching Pi. Install Node.js and Pi on each machine first; Herdr does not install either runtime.

The installer leaves Pi settings and other extensions unchanged. It refuses to replace an unrelated directory at the managed path or discard personal files added there. Workflow settings show installation errors. If an installation lock has expired, Herdr reports its path and leaves it in place: verify that no Herdr installer is running on that machine, then remove only that lock file and retry. An already running Pi keeps its loaded extension until you reload Pi or start a new session. When the core supplies `PI_CODING_AGENT_DIR`, Herdr uses that directory instead of `~/.pi/agent`.

## Make it yours

Open the command palette to find an action by name, or open Settings to change fonts, colors, sounds and other preferences.
On Windows, Settings > Look shows terminal and interface font sizes in points (pt). The same point value gives the same logical text size before display scaling: 12 pt is 16 logical px at zoom 1. See [settings.json](defaults/AGENTS.md#the-person-settingsjson) for the interface default and migration from pixels.
Settings > Look also adjusts terminal line height, cell width and scroll speed. All default to 100%; layouts can override them with `terminal_line_height` (0.8–2), `terminal_cell_width` (0.8–2) and `terminal_scroll_speed` (0.1–5).
Click a number in Settings or reach it with Tab to type a replacement. Press Enter or click away to save, or Escape to cancel. Use a period or comma for decimals; an invalid or out-of-range entry leaves the saved value unchanged. The step buttons and Reset still act on the saved value. In Machines, type Sleep after in the unit shown beside the field (seconds when it is off).
The built-in layouts include Herdr, Terminals and Herdr 98.
A **layout** arranges the window. **Mods** are small JavaScript programs that draw its panels, menus and dialogs.

Duplicate a shipped layout or mod before changing its structure or code. Your copies stay yours; Herdr updates the shipped ones on start.
Save a personal layout, mod or key file and the window reloads it.
A broken edit keeps the last good version and reports the error.

Ctrl+Shift+P shows every command and its key (Cmd+Shift+P on macOS). Change any key in `keys.json`; see [the keys section](defaults/AGENTS.md#keys-keysjson) of the mod guide for the format, including JSON objects for named, typed command arguments.

On macOS, Cmd+A selects the terminal's whole screen and scrollback, ready for Cmd+C.
In vim and other alternate-screen apps, it selects only that screen.
Linux and Windows keep Ctrl+A for the shell; bind `terminal.select_all` in `keys.json` if desired.

[Layouts and mods](docs/mods.md) · [Commands](docs/commands.md)

## Updates and privacy

Settings → Updates lets you choose Automatic, Notify only, or Off. Automatic checks hourly, downloads updates, and applies them on quit or restart. Notify only checks hourly and lets you choose when to download and restart. Off checks only when you click Check now. Your terminals keep running through an update.
Package managers can set `HERDR_APP_NO_UPDATE=1` to disable in-app updates.
On macOS, Finder and Dock launches don’t inherit shell environment variables. Set `"updates": "off"` in `settings.json` to turn off automatic updates for GUI installs, including Homebrew casks.
What's New opens after select updates and is available from the command palette.
Builds from source do not update themselves.

Usage telemetry is on by default in releases. Turn it off in Settings → Privacy.
Mods are trusted code, not sandboxed extensions. Read [security and privacy](docs/security.md) before installing someone else's mod.

## For agents

```sh
herdr-app --skill
```

This prints the agent guide for driving the window. The herdr-core skill points agents here.
Use herdr-core for running and coordinating programs; use the app to change what you see.

```sh
herdr-app ls
herdr-app status
herdr-app commands
```

The first two inspect the open window. The command list also works without one.
See the [command reference](docs/commands.md) for arguments.

## Build from source

For bugs, mod API requests and code contributions, see [Contributing](CONTRIBUTING.md).

Clone this repo with its submodules. Use Rust 1.95.0 and Zig 0.16.0, the versions used in [CI](.github/workflows/ci.yml).
Linux needs the development packages listed in that workflow.

```sh
git clone --recurse-submodules https://github.com/herdrdev/herdr-app.git
cd herdr-app
just build
just test
just install
```

Install [just](https://github.com/casey/just) to use these recipes.
The platform installer builds a release and adds the app to your desktop.
On Linux it links to this checkout, so keep the checkout in place.
Quit and reopen Herdr to use the new build.

Documentation checks also need [Bun](https://bun.sh): `just docs-check` checks generated pages and CLI examples; `just docs-generate` refreshes the reference pages.

### Contributing to the fork

Build and check the App and Core on ZinPC first, in parallel while resources allow. Use GitHub CI when ZinPC is busy, and the laptop only when CI is saturated and RAM is free; do not run stress tests or use real profiles on the laptop. CI remains the final merge gate: push only after failing checks pass on ZinPC. Builds installed for the user and the release check use verified CI `windows-build` and `linux-build` artifacts fetched with `fetch-build`.

Merge work into `develop`, not `master`. The `windows build` workflow produces a `windows-build` artifact for each develop commit. Before a release, run the **ZinPC check**: the pi-agent-skills runner (`native-check` with `fetch-build`) runs the check from `tools/stand` on that exact commit's artifact. After it passes, the project manager, using the `alexshpunt-clanker` GitHub App, promotes that checked SHA by a fast-forward only: `git push origin <checked-develop-sha>:master`. Never squash, rebase or add a merge commit for promotion; nothing else moves `master`. The master push publishes the release offered by App Update. Checking that the SHA is the one tested is procedural: the App's update-rule bypass does not enforce it.

Stop any local Rust analyzer you started when no longer needed. For a Linux build or test, use the toolchain and CI dependencies above. If another Zig is on PATH, point `ZIG` at Zig 0.16.0. Budget at least 13 GiB of additional build artifacts even in an existing checkout, with at least 10 GiB still free afterward. If space is short, reclaim your own build output or use CI instead.

To verify a change to the Plannotator integration, install its dependencies in each checkout and run its checks:

```sh
npm ci --prefix integrations/plannotator
npm run check --prefix integrations/plannotator
npm test --prefix integrations/plannotator
```

Reload Pi after changing the integration and verify the loaded change in the installed, running Herdr App.

Complete self-review and verification before merging; do not open intermediate Plannotator or other approval reviews. Document new or changed commands in both [the shipped agent guide](defaults/AGENTS.md) and [the command reference](docs/commands.md) in the same PR. `the_guide_names_every_command` checks the guide, and `just docs-check` checks the reference.

### Benchmarks

To compare drawing changes on Windows, Linux or macOS, run the same fixed workloads against each build:

```sh
python scripts/bench.py --bin <app executable> --set spinners --seconds 20
```

The runner requires `hc` on PATH and uses the Python executable running the script. It prints a unique artifact folder with the run settings, counters and results, then stops its private app, terminals and core. Every set uses Python fixture programs; the default set’s TUI workload replaces historical `btop` measurements. `--only spinners` measures just the quiet native spinner scenario. `--set titles` runs eight agents whose titles spin after a prefix (`π ⠹ task`) on the main layout. Keep the window visible and the display awake, and compare the same window activity and display settings; inactive windows may draw at a lower rate. Windows records visibility, foreground activity and display Hz at each measurement boundary; other platforms mark these observations unavailable. Visibility does not establish occlusion. Draws are window render calls. Render-to-paint elapsed time stops before scene finalization, backend drawing, uploads and presentation; it is separate from OS process CPU time. Neither measures physical presentation or the FPS HUD’s derived MAX FPS.

`python scripts/bench_compare.py ghostty --root <artifact folder>` reuses a run’s fake agent for the macOS comparison. Benchmark checks: `python -m unittest discover -s scripts -p test_bench.py`.

### Performance recorder

`scripts/perf/recorder` runs on the laptop in WSL and writes the numbers that performance tasks compare before and after, one JSON line every 5 seconds, to `~/.local/state/herdr-perf/<start time>.jsonl`. It only reads (`/proc`, `hc ls --json` of both Cores, and one long-lived `powershell.exe` for Windows), never signals or reconfigures the App, Core or Pi, and keeps process kinds, never command lines. Each line holds live and working agents and live terminals per Core; Windows available memory and the `vmmemWSL` working set and commit; CPU (% of one core over the interval) and memory of the live and other-instance App and Core `serve` processes and the clipboard readers; each Pi, by its terminal where `hc events --terminal` names it (else `unattributed`), with its helpers by kind (`pi-clanker-broker`, `linear-axi`, `hc-connect`, `hc-events`, `lsp-host`, `powershell-interop`, `other`), the helpers no Pi owns, WSL load average and page cache; and the recorder's own CPU, memory and sampling time. `bench` holds the latest second of the App's `HERDR_APP_BENCH` counters (`src/bench.rs`) when the App writes them to the file given by `start --bench FILE` (or `$HERDR_APP_BENCH`; a Windows path works) and says `unset`, `missing`, `empty` or `stale` when it can't.

Record a "before" and an "after" under the same conditions (the same agents, the same task, the same length), then report the difference:

```sh
scripts/perf/recorder start [--bench C:\path\to\frames.jsonl]
scripts/perf/recorder mark "lagging now"   # any time; the note is optional
scripts/perf/recorder stop                 # prints the recording's path
# ... change something, then start and stop again for the "after" ...
scripts/perf/recorder summary before.jsonl --json > before.json   # median and p95 of every field; --from/--to (ISO UTC or epoch) pick a window
scripts/perf/recorder compare before.jsonl after.jsonl            # per-field delta (a recording or a saved summary each)
```

Paste the `compare` rows of the fields the task is about into its report, with the two recording paths. `status` shows whether it runs and where it writes. Checks: `python -m unittest discover -s scripts/perf -p test_recorder.py`.
