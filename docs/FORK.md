# Personal browser fork

This fork follows `herdrdev/herdr-app` and adds a native HTTP(S) browser component
for mods. Plannotator reviews open in their own tab in the requesting Pi terminal's space.
Pages have no Herdr command bridge. Existing layouts, terminal storage and core
protocols are unchanged.

## Build and install

Use the [build requirements](../README.md#build-from-source) and install the
[Linux runtime dependencies](../README.md#linux-and-macos) when running a Linux
binary. Windows needs the WebView2 runtime. The browser uses the system webview;
it does not bundle Chromium.

Build and install with `just install`. Quit and reopen the app yourself to use the
new binary. Installing a build must not stop the core or other people's agents.
On Linux, start the app on X11/XWayland (`env -u WAYLAND_DISPLAY herdr-app`).
Native Wayland embedding is not supported by this adapter.

Check the binary before configuring an agent:

```sh
herdr-app --browser-api
# {"module":"herdr-browser","version":1}
```

## Release gate

CI and the `smoke` scenario are the release checks for App and Core. The smoke
runs on a private Windows desktop against candidate CI builds, unchanged
published releases and plugins `main`. It starts the personal layout and mods,
checks for mod errors for 60 seconds, and runs a scripted Pi turn with the
installed extensions. GUI v2 checks are a separate scenario and do not gate
App or Core releases.

Use the release-check command described in the [stand guide](../tools/stand/README.md)
to check the recorded candidates, base releases and plugins SHA. Promotion moves
only selected candidates, Core first and App second, by fast-forward only. If
the second push fails, rerun promotion to finish the checked set; never roll
back the first push.

## Install a release

Every master push that changes the app builds a Windows x64 release on GitHub
(`.github/workflows/fork-release.yml`); nothing is signed. Each release includes
`herdr-app-windows-x86_64-pdb.tar.gz`, containing the PDB from the same build as
its executable. Retrieve it from that release's assets, not from a rebuild of
the same source revision. Install or update from PowerShell, without building:

```powershell
powershell -c "irm https://github.com/alexshpunt/herdr-app/releases/latest/download/install.ps1 | iex"
```

The installer verifies the app build's SHA-256 and stages the personal
herdr-core fork and its checksum from the same GitHub release before replacing
anything. It installs the core or updates the core the app uses, keeping running
terminals alive. It replaces `%LOCALAPPDATA%\Programs\herdr-app`; an open app
keeps running until it quits.

When you update from inside Herdr, `app.update` reports that it scheduled the
relaunch. Run `herdr-app status` to check that the App is responding. If a
Windows update cannot start, the relaunch helper retries and tries to restore
the previous installation. The log for the last update is
`update-relaunch.log` in the App home (`$HERDR_APP_HOME` if set). On rollback,
the failed installation remains beside the restored one in a
`herdr-app.failed-*` folder.

## Install a local fork build

Use this path for a verified change already merged to `master` when the fork
release has not finished. Build on the Windows worker. Do not use an ordinary
source build: it does not update itself.

1. Fetch `master` in the worker checkout and check out the merged commit. Check
   that it contains the change and initialize the `vendor/ghostty` submodule.
   Use the Rust, Zig and Windows build dependencies from the release workflow.
2. Read the installed app's version and the latest published fork version from
   `https://github.com/alexshpunt/herdr-app/releases/latest/download/manifest.json`.
   Choose a version with the crate version from `Cargo.toml` and the latest
   published release's run number, with an attempt number greater than both the
   published and installed attempts. For example, after `0.1.18-fork.97.1`,
   use `0.1.18-fork.97.2`. If the installed build uses a later run or a newer
   crate version than the release, stop and resolve that mismatch before
   installing. The next release run, `0.1.18-fork.98.1` in this example, sorts
   after the local build and can replace it. A rerun of the same release may
   also publish a higher attempt: check the release before installing.
3. From Git Bash on the worker, set the chosen version and run the same packager
   as the release workflow:

   ```sh
   export HERDR_FORK_VERSION=0.1.18-fork.97.2 # use the version chosen above
   export ZIG='C:/path/to/zig.exe'
   unset HERDR_APP_RELEASE CARGO_TARGET_DIR
   scripts/fork-package
   ```

   It sets `HERDR_FORK_RELEASE`, builds the release executable, checks the
   embedded version and creates `dist/herdr-app-windows-x86_64.tar.gz` with its
   `.sha256`. Copy both files to a private local folder on the target Windows
   machine. Check their hashes after transfer. The app archive is identical in
   shape to a published app release; herdr-core is a separate release asset.
4. In the target user's interactive Windows session, check that no other app
   installer or update is running and that `%LOCALAPPDATA%\Programs\herdr-app.old`
   is absent. Use the release installer from this checkout, pointing its app
   source at the local folder. The folder must contain both files, and the URI
   conversion preserves spaces in its path:

   ```powershell
   $archiveDir = 'C:\path\to\local-fork-build'
   $env:HERDR_FORK_RELEASE_URL = ([uri]($archiveDir + '\')).AbsoluteUri.TrimEnd('/')
   try { & 'C:\path\to\checkout\distribution\fork-install.ps1' }
   finally { Remove-Item Env:HERDR_FORK_RELEASE_URL -ErrorAction SilentlyContinue }
   ```

   The installer verifies the app archive, resolves the latest herdr-core fork
   to one immutable release and verifies its archive. It updates the existing
   core through `hc update`, preserving running terminals. `distribution/core-version`
   is the minimum supported core, not a pinned release. Do not stop the core.
5. Quit and reopen the app once after the installer succeeds. Check the running
   app's version and Settings → Updates, and confirm that terminals reconnect.
   The local version is newer than the release available at build time; the next
   fork release can update it through the normal updater.

## Updates

An installed fork build updates itself and its core from the fork's GitHub
releases, never from upstream's release server, which would replace the fork
with the upstream app. About every hour it reads `manifest.json` of the latest
herdr-app release, downloads a newer build, checks its SHA-256 and switches to
it when the app quits or you press Restart. The first start after that brings
herdr-core to the latest herdr-core fork release. When only a newer core release
appears, the app runs `hc update` by itself; terminals and agents keep running
and the app reconnects. Settings → Updates shows both versions and what is
waiting.

Each build reports its own version, the crate's version followed by the release
run, such as `0.1.16-fork.67.1`; fork builds order by those numbers and come
after the plain upstream version they build on. Builds older than this feature
cannot update themselves: run the installer once more. Source builds and local
`just install` builds do not update. `scripts/fork-package`, which the release
workflow runs, sets `HERDR_FORK_RELEASE` and `HERDR_FORK_VERSION`; it leaves
upstream's `HERDR_APP_RELEASE` unset, so telemetry and feedback stay off.

Upstream's `release.yml` publishes only for its maintainer and is disabled in
this fork (`gh workflow disable release.yml`). Do not re-enable it.

## Follow upstream

`sync-upstream.yml` merges `herdrdev/herdr-app` into master every day, runs the
Windows CI job on the merge (`ci.yml` with `windows_only`, since the fork ships
only Windows) and fast-forwards master; that push starts the fork release.

`scripts/fork-sync.py` removes upstream's root `AGENTS.md` before passing any
remaining conflicts to the resolver. The fork's contributor instructions live
in the [README](../README.md#contributing-to-the-fork); the shipped agent guide
at `defaults/AGENTS.md` is unaffected.

For remaining conflicts, `scripts/fork-resolve-conflicts` has a cheap model
(`opencode-go/deepseek-v4.1-flash` through pi, the `OPENCODE_API_KEY` repository
secret) edit the conflicted files. `scripts/fork-sync.py` rejects the result if
any conflict marker is left, and the candidate still has to pass the Windows CI
before master moves, so a wrong resolution fails instead of landing.

Pushes use the `FORK_SYNC_TOKEN` repository secret: a fine-grained personal
access token of the owner, limited to this repository and `alexshpunt/circus-herdr-core`
with Contents, Workflows and Actions write access and no expiration. The default
`GITHUB_TOKEN` cannot push upstream commits that change `.github/workflows`, and
upstream changes them about once a week. The model never runs in a job that holds
the token: the merge job hands the candidate to a fresh job as a git bundle.

When the resolver, CI or a push fails, the run fails, and the webhook receiver
of agent-infrastructure on pi-vps alerts the owner: an email, the Linear issue
"Upstream sync of alexshpunt/herdr-app is failing" (opened, or commented while it
is open) and a row in the GitHub Inbox of herdr-app-plugins. It matches the
workflow by the word "upstream" in its name, so keep that word when renaming it,
and it reads the cause from the failed steps' `::error::` annotations, which
`scripts/fork-sync.py` prints. The repository needs no secret for alerts.
Resolve such a failure by merging `upstream/master` into a branch by hand.
Keep the root `AGENTS.md` deleted, even if it merges cleanly. Land through a PR
(merge commit, not squash), then close the issue.

## Connect Pi and Plannotator

Install Plannotator and this checkout's integration into each Pi environment:

```sh
pi install npm:@plannotator/pi-extension
pi install /absolute/path/to/herdr-app/integrations/plannotator
```

For native Windows Pi, run these in PowerShell (not WSL), using the Windows
checkout path. The same commands update an existing installation:

```powershell
pi install npm:@plannotator/pi-extension
pi install "$HOME\dev\herdr-app\integrations\plannotator"
```

Run `/reload` in each running Windows Pi after updating the checkout. The
integration uses Windows named pipes and finds `hc.exe` in the core's standard
install directory even when it is absent from PATH. `HC_BIN` and
`HERDR_APP_BIN` can select nonstandard installations. Labels belong to the
terminal's root Pi or its foreground Pi, so an active child tool does not hide
the root Pi's annotation buttons.

Reload Pi after installing. An explicitly configured `PLANNOTATOR_BROWSER` keeps
its existing behavior. Otherwise the integration supplies a browser helper that
finds the native app and its requesting terminal. It uses the terminal's
`herdr.space` label, not the currently selected agent. An unavailable app, an
older app without the browser API, or an ambiguous origin opens the system
browser instead. Closing the review closes only the browser it created. If the
user has split the review tab, other panes are left alone. Each Pi runtime owns
a private local socket (a named pipe on Windows). The browser hook pairs with
Plannotator's review ID over that socket; a reused URL or port does not reuse a
closed review's lifetime. Cancelling a review while its tab is opening also
closes the browser once it appears. Archive and other unmatched
browser requests still open in the system browser.

The Windows app can show a review served by Pi in local WSL through localhost.
The helper resolves Windows PowerShell by absolute path when it is absent from
WSL's PATH. For arbitrary remote servers, configure an appropriate browser route
and tunnel separately; this integration does not expose a remote port publicly.

Herdr can also start a review in a Pi, as the person typing the command there
would. In a herdr-core terminal the integration labels the terminal
`herdr.plannotator` with its process ID, session, socket, token, Node binary,
`request.mjs` and the path of `hc`. `node request.mjs <terminal> review|last
[hc]`, run on that
machine, reads the label with `hc get`, checks that its Pi is still the
terminal's foreground process, and asks that Pi over its socket to run
`/plannotator-review` or `/plannotator-last`. Pi runs the command at once, even
while the agent works, and the submitted annotations reach that session as with
the typed command. A Pi without Plannotator answers with an error instead.

Environment overrides:

- `HERDR_APP_BIN`: the app executable to control, including a WSL path to the
  Windows executable.
- `HERDR_PLANNOTATOR_MODE=external`: always use the system browser.
- `HERDR_PLANNOTATOR_MODE=disabled`: leave Plannotator's browser settings alone.
- `HERDR_WINDOWS_POWERSHELL`: override the Windows PowerShell executable path.

Ask AI uses Plannotator's original in-process Pi bridge. The integration does not
send text through terminal keystrokes. WSL connected through SSH to its Windows
host keeps that bridge enabled when the native fork is available, unless the
user explicitly selected `PLANNOTATOR_REMOTE`. A review opened before Pi was
reloaded or replaced can have an expired bridge; open a new review from the
current session in that case.

## Folders reported by programs

A terminal's folder follows what its program reports with OSC 7
(`file://host/path`), OSC 9;9 or OSC 1337 CurrentDir. Pi's Teleport sends it when a
session starts and after every move, so an agent moved to another folder or worktree
appears there in the sidebar, the tab bar and the project context. Teleport identifies
its reporting process with a holder-issued token. Herdr asks the terminal's core to
verify the process instance and that it is in front, including through shell wrappers.
Herdr hides the report when the core cannot verify it and drops it when the confirmed
process leaves the foreground. Update the core on the terminal's machine and reopen
terminals with older holders; identified reports without verification are not shown.
Other programs' reports hold while the program in front when they arrived stays in front.
A report applies only when its host is empty, `localhost` or the terminal machine's
own hostname (asked once per machine with `hostname`); a shell inside `ssh` therefore
does not move a local terminal. In a terminal of this machine, the path must also be
in its system's form: a Unix path from WSL started in a Windows terminal is ignored.
Otherwise the folder of the process in front applies, as before. The core replays the
last report when the app reattaches, so it survives an app restart.

When Pi quits after a move, Teleport's last report carries `herdr-handoff=1`. Herdr
accepts it only from the process it already verified in that terminal; a replay after an
app restart has no verified process and moves nothing. The handoff ends the reported
folder and waits up to 30 seconds for the terminal's own shell (its root process) to be
in front with another PID. Herdr then claims the handoff in the `herdr-app-handoffs`
document of the terminal's core, so when several apps show the terminal only one types.
It sends one line through the core's `terminal.send`, which waits for the person's
unfinished input like any agent message: ` cd -- '<folder>'` for bash, zsh and other
POSIX shells (sh, dash, ksh, mksh, ash), ` cd '<folder>'` for fish (the leading space
keeps it out of history where the shell ignores such lines), and
`Set-Location -LiteralPath '<folder>'` for PowerShell. Nothing is typed for another
program in front, another shell, an ended terminal, a folder on another machine or a
path with control characters.

## Native view limits

The page keeps its state when its tab is inactive. Native pixels always draw
above Herdr's own, so on Windows the areas of open overlays (toasts, menus,
dialogs) and the parts outside the container's clip are cut out of the page,
which stays visible around them; a dialog's dimmed backdrop does not dim it.
Elsewhere the page hides while an overlay is open or its container is partly
clipped. It hides while a pane is dragged. Back, Reload and Open externally
stay in native chrome.
Downloads and new-window requests are blocked. Initial URLs and subsequent
navigation accept HTTP(S) without embedded credentials.

Headless Linux compositors without a working EGL/DRI path can need
`WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1` in the test launcher.
These are rendering options, not webview sandbox overrides. They are not applied
to ordinary installations automatically.

## Upstream synchronization

The `sync upstream` workflow runs daily at 04:23 UTC and can be started manually.
It merges upstream into a temporary `automation/upstream-*` branch, then runs the
Windows CI job against that exact commit. Master advances only after it passes;
Linux and macOS run on the master push that follows and don't hold the merge
back. A merge conflict, failed check, changed candidate or concurrent master
change leaves master untouched. The workflow never force-pushes.

Source builds do not install upstream's official app updates. Synchronization
updates this repository; install a checked fork build to update the app. CI keeps
a Windows test executable with its license notices as the `herdr-browser-windows`
artifact for seven days.
