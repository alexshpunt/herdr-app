# Project verification

Install the Plannotator integration's dependencies in each checkout before checking or testing its changes:

```sh
npm ci --prefix integrations/plannotator
npm run check --prefix integrations/plannotator
npm test --prefix integrations/plannotator
```

Pi loads the integration into its own process. After changing it, reload Pi and verify the behavior in the running Herdr App. Check the installed app and the loaded integration, not only the files on disk.

Rust analysis in this repository can consume several GiB and saturate the interactive laptop. Use the build worker for Rust checks and stop a task-owned local rust-analyzer when it is not needed.

A Linux `cargo build` or `cargo test` needs the Rust and Zig versions that README's "Build from source" names and the packages that the "Linux build dependencies" step of `.github/workflows/ci.yml` installs. When `zig` on PATH is another version, point the `ZIG` variable at Zig 0.16.0.

The mod API (`gpui-kit.d.ts` and `defaults/herdr.d.ts`) is locked in `api/` and
`api/released/`. After adding to it, run `just api-update` so the new
declarations show up in the PR diff; a breaking change fails the TypeScript
compatibility check and needs Can's OK (`just api-bless`) before landing. Before
tagging a release, run `just api-bless` so shipped additions advance the
`api/released/` compatibility floor (`just pre-release` fails if `api/released/`
is behind `api/`).

Before a Linux Rust build or test, account for at least 13 GiB of additional target artifacts even in a previously built checkout, and leave at least 10 GiB free after that growth. Reclaim task-owned build output or use CI if there is not enough space.

# CI

Build and test on the Windows build worker (ZinPC) while you work, and verify there: it is faster than CI. Don't wait for CI jobs or use CI artifacts to test; merge once the build and the tests pass on the worker. CI and the fork release run on their own after the merge, and the user's app updates itself from the release. Only the Windows build matters: this fork ships for Windows alone. Do not rerun or fix the macOS and Linux jobs.

# Pull requests

Do not open Plannotator reviews or other approval gates for intermediate work. Complete self-review and verification, then merge and deliver; the user reviews the final result.

`defaults/AGENTS.md` is written into every user's `~/.config/herdr-app` on
every start: it's how their agents learn what the app can do. A change to
what users or agents can do (a command, a setting, a layout or mod
feature, a file) updates it in the same commit. `cargo test` checks that it
names every command and settings.json key; the rest is on you. Keep it a
map with rules and short examples: the `.d.ts` files are generated and are
the full API.

## What ships in the box

`defaults/` is built into the app: mods, `layouts/*.json`, `keys.json`
(Linux, Windows) and `keys.macos.json` (Mac). Shipped layouts and mods are
replaced on start; edited versions are moved to personal copies. Layout
clicks are kept separately. `keys.json` is installed when missing; files matching
an earlier shipped original byte-for-byte are upgraded to the current defaults.
Edited keys files are never replaced. Keep release originals in
`src/keys/shipped/` when changing defaults.

## Platform differences

Gate per OS only where the OS really behaves differently. A one-line
`cfg!(windows)` next to the quirk is fine, with a comment saying why; anything
bigger goes behind one small module per concern rather than `#[cfg]` spread
through shared code. Give the quirk a test on its platform and keep the other
platforms' behavior unchanged (and tested). Windows and macOS changes are
checked on those systems, not only by cross-compiling.

## Building and testing

`just build`, `just test` (what CI runs, on Linux), `just check` (the tests).
`just install` builds and installs the desktop app using the platform installer.
On Windows it updates `%LOCALAPPDATA%\Programs\herdr-app` and the Start menu;
quit and reopen Herdr to use the new build. Windows recipes use PowerShell by default;
`just --shell pwsh --shell-arg -Command <recipe>` uses pwsh.

Never run a bare `target/*/herdr-app` (no arguments) on a machine where you
also use the app without `HERDR_APP_HOME` pointing at a scratch home: it
opens a second window on your real setup. Subcommands and `--help` only
talk.

On Linux, test UI changes in the sandbox: `scripts/sandbox up`, then `do
<command> [json]`, `status`, `shot` (screenshot), `move|click|drag`
(pointer input, window px), `type`, `key <keysym> [Control_L ...]`, `hc
...`, `restart`, `down`. It has its own core, home and a headless display
(Weston + Xwayland) under `/var/tmp/herdr-app-sandbox`, so nothing pops up
on your screen. Never fake input on a real display. Run `scripts/sandbox
down` when done.

A new or changed command ships with its documentation in the same pull request: `the_guide_names_every_command` fails when `defaults/AGENTS.md` does not name a command, and `just docs-check` fails when `docs/commands.md` is out of date. Do not split them into a separate documentation PR.

## Contributing

Work on a branch and open a pull request to `master`. CI must pass and Can
approves; merges are squashed. Commit messages: lowercase conventional
commits, single line, no AI co-author lines. Only Can releases (a `v*` tag, after `just api-bless` and `just pre-release`).

CHANGELOG.md: every release gets a `## [x.y.z] - YYYY-MM-DD` section
(`### New` / `### Fixed`), written at release time from the commits since the
last tag; Herdr shows it as the update notes. One line per change, in user
words (what a person notices, not code), with the issue or PR number and
`thanks @name` for contributors. Leave out internal changes and fixes for bugs
that never shipped.

Add `<!-- spotlight -->` below a version heading to open What's New once
when users update to it (including skipped versions). Use `<!-- spotlight macos -->`
or a space-separated list such as `<!-- spotlight macos linux -->` to open it
only on those platforms: `macos`, `linux`, `windows`. Other platforms keep the
normal corner update note and can still read the full notes manually. Without
platforms, a spotlight applies everywhere. Keep the marker in CHANGELOG.md:
the release uploads the file unchanged to `releases.herdr.dev/app/<v>/changelog.md`,
and `scripts/notes-media.ts check <v>` checks images without rewriting notes.

Never stop, signal, or restart someone else's app or core. Use an isolated
app home and core session for testing.
