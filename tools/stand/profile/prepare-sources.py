#!/usr/bin/env python3
"""Prepare pinned Git bundles for transfer to the stand; no credentials are transferred."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile
from typing import TypedDict


class Snapshot(TypedDict):
    piVersion: str
    pierdrRevision: str
    extensions: dict[str, str]

PIERDR_REVISION = '4a246dc69fe9f513b5040c19a276a61d23d7c4ed'
STEREO_REVISION = '6a64c37cbb2b25b273d6e7f6f35c708a838c4f02'


def git(*args: str) -> str:
    return subprocess.check_output(['git', *args], text=True).strip()


def bundle(source: Path, revision: str, destination: Path, work: Path) -> None:
    checkout = work / destination.stem
    git('init', '--quiet', str(checkout))
    git('-C', str(checkout), 'fetch', '--quiet', '--depth=1', str(source.resolve()), revision)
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
    args.output.mkdir(parents=True, exist_ok=False)
    app_revision = git('-C', str(args.app_checkout), 'rev-parse', '--verify', f'{args.app_revision}^{{commit}}')
    with (args.output / 'app-orchestration.tar').open('wb') as archive:
        subprocess.run(['git', '-C', str(args.app_checkout), 'archive', '--format=tar', app_revision, 'integrations/orchestration'], stdout=archive, check=True)
    (args.output / 'app-revision.txt').write_text(app_revision + '\n', encoding='ascii')
    snapshot: Snapshot
    if args.snapshot:
        snapshot = json.loads(args.snapshot.read_text(encoding='utf-8'))
    else:
        pins = json.loads(git('-C', str(args.pierdr), 'show', f'{PIERDR_REVISION}:scripts/curated-packages.json'))
        pins['pi-stereo-view']['revision'] = STEREO_REVISION
        snapshot = {'piVersion': '1.8.0', 'pierdrRevision': PIERDR_REVISION,
                    'extensions': {name: pin['revision'] for name, pin in pins.items()}}
    (args.output / 'snapshot.json').write_text(json.dumps(snapshot, indent=2) + '\n', encoding='utf-8')
    with tempfile.TemporaryDirectory() as temporary:
        work = Path(temporary)
        bundle(args.pierdr, snapshot['pierdrRevision'], args.output / 'pierdr.bundle', work)
        for name, revision in snapshot['extensions'].items():
            bundle(args.packages / name, revision, args.output / f'{name}.bundle', work)
    print(args.output.resolve())


if __name__ == '__main__':
    main()
