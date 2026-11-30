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

A new or changed command ships with its documentation in the same pull request: `the_guide_names_every_command` fails when `defaults/AGENTS.md` does not name a command, and `just docs-check` fails when `docs/commands.md` is out of date. Do not split them into a separate documentation PR.

Only Can releases (a `v*` tag, after `just api-bless` and `just pre-release`).
