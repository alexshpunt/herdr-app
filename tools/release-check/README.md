# Release check

`release-check.py` checks a candidate of the App with the published Core on the stand. Circus Core has [its own release check](https://github.com/alexshpunt/circus-core/blob/develop/docs/FORK.md#promotion). `--app` takes a full, lowercase commit SHA. The candidate must be on `develop`, fast-forward from `master`, and have successful exact-SHA push CI. The smoke uses its verified `fetch-build` CI artifact. The Core comes from its latest published GitHub release, not from `master` or a CI artifact. The release manifest supplies the hashes of the Windows and Linux archives, which are verified before staging. The receipt records the release tag, version, commit and hashes, and the stand receives normalized scratch manifests with release identity rather than a fictitious CI run.

The smoke uses plugins `main`. The stand's App cannot update itself or replace the staged Core: its release server is unreachable. After the run, the Windows and Linux Core files left in place must match the SHA-256 of the staged release, or the check fails. The stand implementation comes from the current checkout's committed `HEAD`. The orchestration sources come from the selected App commit. The controller needs `gh`, the native runner, the pinned Pi/package checkouts, and the clanker credential helper. No credentials are sent to the worker.

Run a check (results must be a new directory outside a Git checkout):

```sh
python3 tools/release-check/release-check.py --app APP_SHA --results /tmp/herdr-release-evidence
```

A successful check writes `release-result.json` and the stand evidence. Promotion may be checked without modifying `master`:

```sh
python3 tools/release-check/release-check.py --app APP_SHA --receipt /tmp/herdr-release-evidence/release-result.json --promote --dry-run
```

Remove `--dry-run` to promote the App. The command rechecks `master`, ancestry and CI of the App and the identity of the published Core. It refuses a missing, failing or mismatched receipt. A receipt keeps the plugins SHA checked by the smoke even if plugins `main` has since advanced. The push is an ordinary fast-forward. Alternatively, use `--results` instead of `--receipt` with `--promote` to run a fresh smoke before promotion. `--dry-run` validates eligibility but does not check whether the credential can push.

Builds downloaded by the command and temporary repositories are removed on exit; the requested results directory is retained for diagnosis. Failed smoke output includes relevant error lines and the evidence path. A receipt is local evidence, not a cryptographic attestation; protect it from modification.

## A failed check is not rerun

A failed check is diagnosed from its evidence, never rerun to see whether it passes. Every smoke run appends one JSON line to the machine-wide ledger `~/.local/state/herdr-release-check/runs.jsonl` (outside any worktree, so every agent on this laptop shares it): `time`, `check` (`smoke`), `identity` (`app` and `plugins`: a commit SHA, `core`: `{tag, hashes}` of its release), `result` (`pass` or `fail`), `exit_code`, `evidence` (the results directory) and `defect`. The fields follow native-check's ledger.

A run whose identity equals a recorded failed run refuses to start, before any download or stand job, and prints that run's evidence path. Infrastructure failures (a fetch error, runner admission) count as failures too. A code fix gives a new SHA, so the run after a fix starts without a flag. When the cause found in the evidence is an infrastructure defect, file an issue for it and rerun with `--defect LPT-<number>`: the flag takes only an issue ID, is stored in the record and is passed on to native-check, which has the same gate. `--promote` with `--receipt` is unaffected: it still needs a passing receipt for the exact set.

