# Stand Pi snapshot and profile

`create.py` installs Pi 1.8.0 and the curated packages from the pinned Pierdr commit for one run. It reads the exact Git commits from local bundles and installs locked runtime dependencies. Stereo View is pinned separately at 6a64c37cbb2b25b273d6e7f6f35c708a838c4f02 because the older Pierdr pin does not support the App's GUI v2 handoff contract. It runs once on Windows and once in WSL. Node, npm, Git and Python 3.12 or later must be available on each side.

```text
python create.py --root <run>/profile --app-source <source-directory> --app-revision <app-commit> --bundles <source-directory>
```

Prepare the source inputs on the controller with `python prepare-sources.py --pierdr <checkout> --packages <checkout-parent> --app-checkout <checkout> --app-revision <app-artifact-commit> --output <new-directory>` and transfer them to the stand; no GitHub credentials travel with them. This exports the orchestration source at the App artifact's commit, and the installer refuses a source commit that does not match the artifact. The script creates `snapshots/pi/<version>` and `snapshots/ext/<name>/<commit>` next to the profile, then stages the matching Stereo View App mod with its embedded Paste Composer and writes package paths and a synthetic session to the profile. It does not read a real Pi profile or session. `receipt.json` records the Pi version, extension commits, install time and session and entry-point paths. The caller supplies `PI_CODING_AGENT_DIR` to the Core and configures the fake provider before launching Pi. `stand.sh run` performs these steps.

Set `STAND_STEREO_REVISION` to a full lowercase commit SHA before preparing sources to select a candidate Stereo revision. The bundles include `stereo-revision.txt`; `stand.sh` passes that pin explicitly to both profile creations and records it in `receipt.json`. A run-time override that disagrees with the bundle is rejected. For direct `create.py` calls, supply the matching `--stereo-revision` or set the same environment variable.

These snapshots belong to one run. They are not yet a shared cache. The stand uses a dummy key for its loopback provider; it does not establish a network boundary.
