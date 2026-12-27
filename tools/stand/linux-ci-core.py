#!/usr/bin/env python3
"""Fetch the latest successful develop Core artifact.

Download from GitHub first, falling back to the public mirror. Archive bytes
are checked against the GitHub-published digest in either case.
"""

import hashlib
import json
import os
from pathlib import Path
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile

REPO = "alexshpunt/circus-core"
# Builds from before a rename of the repository have its former name in their manifest.
FORMER_REPOS = ("alexshpunt/circus-herdr-core", "alexshpunt/herdr-core")
API = f"https://api.github.com/repos/{REPO}"


class SafeRedirectHandler(urllib.request.HTTPRedirectHandler):
    """Keep GitHub credentials off redirects to another origin."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        redirected = super().redirect_request(req, fp, code, msg, headers, newurl)
        old = urllib.parse.urlsplit(req.full_url)
        new = urllib.parse.urlsplit(newurl)
        if redirected and (old.scheme, old.netloc) != (new.scheme, new.netloc):
            redirected.remove_header("Authorization")
        return redirected


def log_rate_limit(headers) -> None:
    values = []
    for key in ("Limit", "Remaining", "Reset"):
        value = headers.get(f"X-RateLimit-{key}", "")
        if value.isascii() and value.isdigit():
            values.append(f"{key.lower()}={value}")
    if values:
        print("GitHub rate limit: " + " ".join(values), file=sys.stderr)


def get(url: str) -> bytes:
    github_api = url.startswith(API + "/")
    headers = {"Accept": "application/vnd.github+json", "User-Agent": "herdr-linux-ci-spike"}
    token = os.environ.get("GH_TOKEN")
    if github_api and token:
        headers["Authorization"] = f"Bearer {token}"
    request = urllib.request.Request(url, headers=headers)
    opener = urllib.request.build_opener(SafeRedirectHandler())
    try:
        with opener.open(request, timeout=60) as response:
            if github_api:
                log_rate_limit(response.headers)
            return response.read()
    except urllib.error.HTTPError as error:
        if github_api:
            log_rate_limit(error.headers)
        raise


def download_error(error: OSError) -> str:
    if isinstance(error, urllib.error.HTTPError):
        return f"HTTP {error.code}"
    return type(error).__name__


def download_archive(run_id: int, artifact_id: int) -> bytes:
    try:
        archive = get(f"{API}/actions/artifacts/{artifact_id}/zip")
    except OSError as api_error:
        api_failure = download_error(api_error)
        print(f"GitHub API artifact download failed: {api_failure}; trying nightly.link", file=sys.stderr)
        try:
            archive = get(f"https://nightly.link/{REPO}/actions/runs/{run_id}/linux-build.zip")
        except OSError as mirror_error:
            raise RuntimeError(
                f"Core artifact download failed: GitHub API: {api_failure}; "
                + f"nightly.link: {download_error(mirror_error)}"
            ) from mirror_error
        print("Core artifact fetched via nightly.link", file=sys.stderr)
    else:
        print("Core artifact fetched via GitHub API", file=sys.stderr)
    return archive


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
    archive = download_archive(run["id"], artifact["id"])
    if hashlib.sha256(archive).hexdigest() != digest.removeprefix("sha256:"):
        raise RuntimeError("Core archive differs from GitHub artifact digest")
    archive_path = root / "core.zip"
    archive_path.write_bytes(archive)
    with zipfile.ZipFile(archive_path) as zipped:
        manifest = json.loads(zipped.read("manifest.json"))
        binary = zipped.read("herdr-core")
    if (manifest["repo"] not in (REPO, *FORMER_REPOS) or manifest["branch"] != "develop"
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
