# Stand Pi snapshots and profiles

Prepare source bundles on the controller, using the App artifact's exact commit:

```text
python prepare-sources.py --pierdr <checkout> --packages <checkout-parent> --app-checkout <checkout> --app-revision <app-commit> --output <new-directory> [--snapshot <snapshot.json>]
```

The optional snapshot specifies exact revisions. Without it, the script fetches `refs/heads/main` from the supplied Pierdr checkout's `origin` into a temporary repository, takes that commit's curated package pins, and selects the controller's installed `pi --version`. It records the resolved commit, not a local checkout HEAD or stale remote-tracking ref. Source preparation requires network access to that remote; the pinned package commits must be present in their local checkouts. It writes the selected `snapshot.json`, a bundle per repository and the App orchestration source; no GitHub credentials travel with them. A custom file has this shape:

```json
{
  "piVersion": "1.8.0",
  "pierdrRevision": "<full-commit>",
  "extensions": {
    "pi-stereo-view": "<full-commit>",
    "pi-agent-paste": "<full-commit>",
    "pi-agent-ask": "<full-commit>"
  }
}
```

Inside a native-runner job, assemble both profiles in WSL:

```text
python3 snapshot.py create --bundles <source-directory> --cache-tool <snapshot-cache.py> --windows-root <run>/profile --linux-root <wsl-run>/profile --app-revision <app-commit> [--snapshot <snapshot.json>]
```

Paths supplied to this command are WSL paths. The optional snapshot overrides the file in the bundle directory. The necessary commits must be in the matching bundles or already cached; prepare the bundles with the same snapshot when requesting an uncached revision. `PI_NATIVE_WINDOWS_TMP` must name a Windows-volume scratch directory as a WSL path. Windows and WSL need Python 3.12+, Node, npm and Git. Windows installs happen in scratch, then are copied into the shared cache; this avoids running npm from a UNC working directory.

The native-runner cache leases immutable Pi and extension snapshots for the duration of the job, with separate Windows and Linux installations. The submit validation gate instead requires a complete prefilled snapshot cache plus offline npm cache, freezes them into the uploaded packet, sets `PI_SNAPSHOT_CACHE` to the commit's `tools/stand/profile/offline-cache.py`, and makes the worker unpack and consume those uploaded bytes; the runner's commit-keyed cache is never selected and a missing snapshot entry is refused before npm. Offline npm is required on both platforms: Windows PowerShell children receive the cache path and required flag explicitly, and a missing cache path is refused before npm. Cache archives preserve and bind executable modes as well as symlink targets; worker extraction restores the modes under a permissive umask before restoring the job umask. The selected Pierdr installer also runs separately in each disposable profile with `--pi-only` and local bundled package sources. Its temporary pin file reflects the effective snapshot, including explicit overrides; it installs managed package graphs and the target entrypoint under that profile and writes `<profile>/pierdr/install-receipt.json`. The profile's package registrations reference those managed graphs. Mutable home, agent, app data, temporary directory and synthetic session are private to each run. Stereo View and paste-composer App mods are staged at `<run>/snapshots/app-mods` from the selected package snapshots and installed into each private App home. `receipt.json` records pins, session, and absolute native `piEntrypoint` and `piBinDir` paths; the caller sets `PI_CODING_AGENT_DIR`, adds `piBinDir` to Core's PATH, and configures the fake provider. The App orchestration source must match the App artifact commit. The stand uses a dummy key for its loopback provider; it does not establish a network boundary.

Stereo's locked GUI dependencies are installed into its snapshot's root `node_modules` on both platforms. Its cache key includes the source commit (and thus the GUI manifest and lockfile) and a fill-layout version. Before profiles are assembled, the stand imports the Linux GUI broker using the selected Pi runtime's peers; an unresolved broker dependency fails preparation.

Set `STAND_STEREO_REVISION` to a full lowercase commit SHA before preparing sources to select a candidate Stereo revision for both profiles. Source preparation records the selected pin in `snapshot.json` and `stereo-revision.txt`. Profile creation checks any run-time override against the prepared and effective snapshot. Each profile receipt includes `stereoOverride` with `pierdrRevision` and `effectiveRevision`.

`create.py` remains the older per-run, per-platform installer and is not the shared-cache path.
