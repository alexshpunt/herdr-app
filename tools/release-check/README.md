# Release check

`release-check.py` checks an App/Core pair on the stand. At least one of `--app` and `--core` must specify a full, lowercase commit SHA. An explicit SHA is a candidate: it must be on `develop`, fast-forward from `master`, and have successful exact-SHA push CI; the smoke uses verified `fetch-build` CI artifacts. An omitted option means the latest published GitHub release, not `master` or its CI artifact. The release manifest supplies archive hashes, which are verified before staging. Core needs both Windows and Linux release archives; App needs Windows. The receipt records the release tag, version, commit and hashes, and the stand receives normalized scratch manifests with release identity rather than a fictitious CI run.

The smoke uses plugins `main`. The stand's App cannot update itself or replace the staged Core: its release server is unreachable. After the run, the Windows and Linux Core files left in place must match the staged candidate's SHA-256, or the check fails. The stand implementation comes from the current checkout's committed `HEAD`; orchestration sources come from the selected App commit. The controller needs `gh`, the native runner, the pinned Pi/package checkouts, and the clanker credential helper. No credentials are sent to the worker.

Run a check (results must be a new directory outside a Git checkout):

```sh
python3 tools/release-check/release-check.py --app APP_SHA --results /tmp/herdr-release-evidence
```

This checks the App candidate against the published Core. Use `--core CORE_SHA` to check a Core candidate against the published App, or specify both candidates. A successful check writes `release-result.json` and the stand evidence. Promotion may be checked without modifying either branch:

```sh
python3 tools/release-check/release-check.py --app APP_SHA --receipt /tmp/herdr-release-evidence/release-result.json --promote --dry-run
```

Remove `--dry-run` to promote only explicit candidates; omitted repositories are never moved. The command rechecks candidate masters, ancestry and CI and the published baseline identity; it refuses a missing, failing or mismatched receipt. A receipt keeps the plugins SHA checked by the smoke even if plugins `main` has since advanced, so a partial release can be completed. It pushes Core first and then App, using ordinary fast-forward pushes. If App fails after Core was pushed, it reports the partial result. Rerun the same promotion command with the same explicit SHAs and receipt: Core is then a no-op. Alternatively, use `--results` instead of `--receipt` with `--promote` to run a fresh smoke before promotion. `--dry-run` validates eligibility but does not check whether the credential can push.

Builds downloaded by the command and temporary repositories are removed on exit; the requested results directory is retained for diagnosis. Failed smoke output includes relevant error lines and the evidence path. A receipt is local evidence, not a cryptographic attestation; protect it from modification.
