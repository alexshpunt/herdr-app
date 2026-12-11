#!/usr/bin/env python3
"""Prepare an upstream merge, then land only the exact verified candidate."""
import argparse
import json
import os
import re
import shlex
import subprocess
import sys


def git(*args, check=True):
    result = subprocess.run(["git", *args], text=True, capture_output=True)
    if check and result.returncode:
        raise RuntimeError(result.stderr.strip() or result.stdout.strip())
    return result


def ancestor(older, newer):
    result = git("merge-base", "--is-ancestor", older, newer, check=False)
    if result.returncode not in (0, 1):
        raise RuntimeError(result.stderr.strip())
    return result.returncode == 0


def clean():
    if git("status", "--porcelain").stdout.strip():
        raise RuntimeError("Use a clean disposable checkout for fork synchronization")


def preserve_root_agent_guide():
    """Keep the fork's guide, not the upstream contributor guide."""
    path = ":(top,literal)AGENTS.md"
    if git("cat-file", "-e", "HEAD:AGENTS.md", check=False).returncode == 0:
        git("restore", "--source=HEAD", "--staged", "--worktree", "--", path)
    else:
        git("rm", "-f", "--ignore-unmatch", "--", path)


def resolve_conflicts(command, unmerged):
    """Let a command resolve the remaining conflicts and check the result."""
    print("Merge conflicts in: " + ", ".join(unmerged), file=sys.stderr)
    # stdout carries only this script's JSON result; the resolver's own report goes to the log.
    if subprocess.run(shlex.split(command), stdout=sys.stderr).returncode:
        raise RuntimeError("The conflict resolver failed on merge conflicts in: " + ", ".join(unmerged))
    git("add", "--", *unmerged)
    left = git("diff", "--name-only", "--diff-filter=U").stdout.split()
    markers = git("grep", "-n", "--cached", "-E", "^(<<<<<<<|>>>>>>>) ", "--", *unmerged, check=False).stdout.strip()
    if left or markers:
        raise RuntimeError("The conflict resolver left conflicts unresolved:\n" + (markers or "\n".join(left)))


def prepare(args):
    """Merge upstream into a local candidate branch. Needs no credentials: publish pushes it."""
    git("fetch", "--no-tags", args.upstream, args.base)
    upstream = git("rev-parse", "FETCH_HEAD").stdout.strip()
    if ancestor(upstream, "HEAD"):
        return {"changed": False}
    git("switch", "-c", args.branch)
    # Inspect the index before committing even when upstream merges cleanly.
    merged = git("merge", "--no-ff", "--no-commit", "--no-edit", upstream, check=False)
    if git("rev-parse", "--verify", "MERGE_HEAD", check=False).returncode:
        raise RuntimeError(merged.stderr.strip() or merged.stdout.strip())
    preserve_root_agent_guide()
    unmerged = git("diff", "--name-only", "--diff-filter=U").stdout.split()
    if unmerged:
        if not args.resolver:
            raise RuntimeError(merged.stderr.strip() or merged.stdout.strip())
        resolve_conflicts(args.resolver, unmerged)
        preserve_root_agent_guide()
    git("commit", "--no-edit")
    sha = git("rev-parse", "HEAD").stdout.strip()
    return {"changed": True, "branch": args.branch, "sha": sha}


def publish(args):
    """Push the prepared candidate, only if the local branch is still that exact commit."""
    if not re.fullmatch(r"[0-9a-f]{40,64}", args.sha):
        raise RuntimeError("The candidate must be a full commit SHA")
    if git("rev-parse", "refs/heads/" + args.branch).stdout.strip() != args.sha:
        raise RuntimeError("The candidate branch changed after preparation")
    git("push", "origin", f"{args.sha}:refs/heads/{args.branch}")
    return {"published": True, "branch": args.branch, "sha": args.sha}


def land(args):
    if not re.fullmatch(r"[0-9a-f]{40,64}", args.sha):
        raise RuntimeError("The verified candidate must be a full commit SHA")
    git("fetch", "--no-tags", "origin",
        f"refs/heads/{args.base}:refs/remotes/origin/{args.base}",
        f"refs/heads/{args.branch}:refs/remotes/origin/{args.branch}")
    candidate = git("rev-parse", "refs/remotes/origin/" + args.branch).stdout.strip()
    if candidate != args.sha:
        raise RuntimeError("The candidate changed after verification")
    base = "refs/remotes/origin/" + args.base
    if not ancestor(base, candidate):
        raise RuntimeError(f"{args.base} changed after preparation; prepare and verify a new candidate")
    git("switch", "--detach", base)
    git("merge", "--ff-only", candidate)
    git("push", "origin", "HEAD:refs/heads/" + args.base)
    cleanup = git("push", "origin", "--delete", args.branch, check=False)
    if cleanup.returncode:
        print("The merge landed, but candidate branch cleanup failed: " + cleanup.stderr.strip(), file=sys.stderr)
    return {"landed": True, "sha": candidate, "branchDeleted": cleanup.returncode == 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["prepare", "publish", "land"])
    parser.add_argument("--upstream", default="https://github.com/herdrdev/herdr-app.git")
    parser.add_argument("--base", default="master")
    parser.add_argument("--branch", required=True)
    parser.add_argument("--sha")
    parser.add_argument("--resolver", help="command that resolves merge conflicts in the working tree; its result is checked and committed")
    args = parser.parse_args()
    if not args.branch.startswith("automation/upstream-"):
        parser.error("Candidate branches must start with automation/upstream-")
    git("check-ref-format", "--branch", args.branch)
    git("check-ref-format", "--branch", args.base)
    if args.action != "prepare" and not args.sha:
        parser.error(args.action + " requires --sha")
    clean()
    print(json.dumps({"prepare": prepare, "publish": publish, "land": land}[args.action](args)))


def report(message):
    """Print a failure; in GitHub Actions as an error annotation, which the upstream sync alert quotes as the cause."""
    if os.environ.get("GITHUB_ACTIONS") == "true":
        message = "::error title=Upstream sync::" + message.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    print(message, file=sys.stderr)


if __name__ == "__main__":
    try:
        main()
    except RuntimeError as error:
        report(str(error))
        sys.exit(1)
