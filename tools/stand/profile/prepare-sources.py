#!/usr/bin/env python3
"""Prepare pinned Git bundles for transfer to the stand; no credentials are transferred."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from typing import TypedDict


class Snapshot(TypedDict):
    piVersion: str
    pierdrRevision: str
    extensions: dict[str, str]

try:
    from .revisions import stereo_revision
except ImportError:
    from revisions import stereo_revision  # pyright: ignore[reportImplicitRelativeImport]



def git(*args: str) -> str:
    return subprocess.check_output(['git', *args], text=True).strip()


def bundle(source: Path, revision: str, destination: Path, work: Path) -> None:
    checkout = work / destination.stem
    git('init', '--quiet', str(checkout))
    # A shallow bundle has missing prerequisites and cannot be cloned on the worker.
    git('-C', str(checkout), 'fetch', '--quiet', str(source.resolve()), revision)
    git('-C', str(checkout), 'update-ref', 'refs/heads/snapshot', 'FETCH_HEAD')
    git('-C', str(checkout), 'bundle', 'create', '--quiet', str(destination.resolve()), 'refs/heads/snapshot')


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--pierdr', type=Path, required=True)
    parser.add_argument('--packages', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--app-checkout', type=Path, required=True)
    parser.add_argument('--app-revision', required=True)
    parser.add_argument('--snapshot', type=Path, help='JSON pins; defaults to the stand pins')
    args = parser.parse_args()
    override = os.environ.get('STAND_STEREO_REVISION')
    if override is not None:
        stereo_revision(override)
    args.output.mkdir(parents=True, exist_ok=False)
    app_revision = git('-C', str(args.app_checkout), 'rev-parse', '--verify', f'{args.app_revision}^{{commit}}')
    with (args.output / 'app-orchestration.tar').open('wb') as archive:
        subprocess.run(['git', '-C', str(args.app_checkout), 'archive', '--format=tar', app_revision, 'integrations/orchestration'], stdout=archive, check=True)
    (args.output / 'app-revision.txt').write_text(app_revision + '\n', encoding='ascii')
    with tempfile.TemporaryDirectory() as temporary:
        work = Path(temporary)
        snapshot: Snapshot
        pierdr_source = args.pierdr
        if args.snapshot:
            snapshot = json.loads(args.snapshot.read_text(encoding='utf-8'))
        else:
            # Resolve the remote branch, not the checkout's possibly unrelated or stale HEAD.
            pierdr_source = work / 'pierdr-main'
            git('init', '--quiet', str(pierdr_source))
            remote = git('-C', str(args.pierdr), 'remote', 'get-url', 'origin')
            git('-C', str(pierdr_source), 'fetch', '--quiet', remote, 'refs/heads/main')
            revision = git('-C', str(pierdr_source), 'rev-parse', '--verify', 'FETCH_HEAD^{commit}')
            pins = json.loads(git('-C', str(pierdr_source), 'show', f'{revision}:scripts/curated-packages.json'))
            version = subprocess.check_output(['pi', '--version'], text=True).strip()
            snapshot = {'piVersion': version, 'pierdrRevision': revision,
                        'extensions': {name: pin['revision'] for name, pin in pins.items()}}
        if override is not None:
            snapshot['extensions']['pi-stereo-view'] = override
        selected_stereo = stereo_revision(snapshot['extensions']['pi-stereo-view'])
        (args.output / 'snapshot.json').write_text(json.dumps(snapshot, indent=2) + '\n', encoding='utf-8')
        (args.output / 'stereo-revision.txt').write_text(selected_stereo + '\n', encoding='ascii')
        bundle(pierdr_source, snapshot['pierdrRevision'], args.output / 'pierdr.bundle', work)
        for name, revision in snapshot['extensions'].items():
            bundle(args.packages / name, revision, args.output / f'{name}.bundle', work)
    print(args.output.resolve())


if __name__ == '__main__':
    main()
