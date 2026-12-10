#!/usr/bin/env python3
"""Fetch the latest successful develop Core artifact without credentials.

GitHub's artifact download endpoint requires authentication even for public
repositories. The public mirror supplies bytes only; GitHub's API supplies
and authenticates the expected archive digest over HTTPS.
"""

import hashlib
import json
import os
from pathlib import Path
import urllib.request
import zipfile

REPO = "alexshpunt/herdr-core"
API = f"https://api.github.com/repos/{REPO}"


def get(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "herdr-linux-ci-spike"})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def main() -> None:
    root = Path(os.environ["CORE_DIR"])
    evidence = Path(os.environ["EVIDENCE"])
    root.mkdir(parents=True, exist_ok=True)
    evidence.mkdir(parents=True, exist_ok=True)
    runs = json.loads(get(f"{API}/actions/workflows/windows-build.yml/runs?branch=develop&status=success&per_page=20"))["workflow_runs"]
    for run in runs:
        artifacts = json.loads(get(f"{API}/actions/runs/{run['id']}/artifacts"))["artifacts"]
        matches = [a for a in artifacts if a["name"] == "linux-build" and not a["expired"]]
        if matches:
            artifact = matches[0]
            break
    else:
        raise RuntimeError("No unexpired successful develop linux-build artifact")

    digest = artifact.get("digest", "")
    if not digest.startswith("sha256:") or len(digest) != 71:
        raise RuntimeError("GitHub did not publish an artifact SHA-256")
    archive = get(f"https://nightly.link/{REPO}/actions/runs/{run['id']}/linux-build.zip")
    if hashlib.sha256(archive).hexdigest() != digest.removeprefix("sha256:"):
        raise RuntimeError("Core archive differs from GitHub artifact digest")
    archive_path = root / "core.zip"
    archive_path.write_bytes(archive)
    with zipfile.ZipFile(archive_path) as zipped:
        manifest = json.loads(zipped.read("manifest.json"))
        binary = zipped.read("herdr-core")
    if (manifest["repo"] != REPO or manifest["branch"] != "develop"
            or manifest["commit"] != run["head_sha"] or str(manifest["run_id"]) != str(run["id"])
            or hashlib.sha256(binary).hexdigest() != manifest["files"]["herdr-core"]):
        raise RuntimeError("Core manifest identity or binary digest mismatch")
    binary_path = root / "herdr-core"
    binary_path.write_bytes(binary)
    binary_path.chmod(0o755)
    (evidence / "core-identity.json").write_text(json.dumps({
        "repository": REPO, "commit": run["head_sha"], "run_id": run["id"],
        "artifact_id": artifact["id"], "artifact_digest": digest,
        "binary_sha256": manifest["files"]["herdr-core"],
    }, indent=2) + "\n")


if __name__ == "__main__":
    main()
