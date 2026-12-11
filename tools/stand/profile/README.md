# Stand Pi snapshots and profiles

Prepare source bundles on the controller, using the App artifact's exact commit:

```text
python prepare-sources.py --pierdr <checkout> --packages <checkout-parent> --app-checkout <checkout> --app-revision <app-commit> --output <new-directory> [--snapshot <snapshot.json>]
```

The optional snapshot specifies exact revisions. Without it, the script selects the stand's default Pi, Pierdr and curated package pins. It writes the selected `snapshot.json`, a bundle per repository and the App orchestration source; no GitHub credentials travel with them. A custom file has this shape:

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

The native-runner cache leases immutable Pi and extension snapshots for the duration of the job. A cache entry contains separate Windows and Linux installations. The profile settings and extension entrypoints reference those snapshots; mutable home, agent, app data, temporary directory and synthetic session are private to each run. Stereo View's App mod is staged at `<run>/snapshots/app-mods`. `receipt.json` records pins, session, and absolute native `piEntrypoint` and `piBinDir` paths; the caller sets `PI_CODING_AGENT_DIR`, adds `piBinDir` to Core's PATH, and configures the fake provider. The App orchestration source must match the App artifact commit. The stand uses a dummy key for its loopback provider; it does not establish a network boundary.

Stereo's locked GUI dependencies are installed into its snapshot's root `node_modules` on both platforms. Its cache key includes the source commit (and thus the GUI manifest and lockfile) and a fill-layout version. Before profiles are assembled, the stand imports the Linux GUI broker using the selected Pi runtime's peers; an unresolved broker dependency fails preparation.

Set `STAND_STEREO_REVISION` to a full lowercase commit SHA before preparing sources to select a candidate Stereo revision for both profiles. Source preparation records the selected pin in `snapshot.json` and `stereo-revision.txt`. Profile creation checks any run-time override against the prepared and effective snapshot. Each profile receipt includes `stereoOverride` with `pierdrRevision` and `effectiveRevision`.

`create.py` remains the older per-run, per-platform installer and is not the shared-cache path.
