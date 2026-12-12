# Fork development

Merge work into `develop`, not `master`. Before promotion, run the **ZinPC check**: the pi-agent-skills runner (`native-check` with `fetch-build`) runs the check from `tools/stand` on the `windows-build` artifact of the exact `develop` commit. The project manager then uses the `alexshpunt-clanker` GitHub App to promote that SHA by fast-forward only: `git push origin <checked-develop-sha>:master`. Never squash, rebase or add a merge commit for promotion; nothing else moves `master`. This push publishes the release offered by App Update. Checking that the SHA is the one tested is procedural: the App's update-rule bypass does not enforce it.

Builds and checks of the App and the Core run on ZinPC first, in parallel while resources allow; GitHub CI is the fallback when ZinPC is busy, and the laptop only when CI is saturated and RAM is free (no stress tests, no real profiles). CI stays the final merge gate: push only after the failing checks pass on ZinPC. Builds installed for the user and the release check use the CI artifacts (`windows-build`, `linux-build`) through `fetch-build`.

An executor whose change turns `develop` CI red fixes it immediately while its task is still running. If the executor cannot do so, the manager files a bug at the front of its queue.

## Upstream sync: CI platforms

LPT-2342: the user decided on 2026-12-10 that this fork's CI runs Linux and Windows, not macOS. Preserve the marked platform matrix in `.github/workflows/ci.yml` during upstream sync; do not silently restore macOS jobs. The upstream `release.yml` is disabled in this fork and is not the fork release workflow.
