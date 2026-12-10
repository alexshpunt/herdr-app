#!/usr/bin/env python3
"""Prepare pinned Git bundles for transfer to the stand; no credentials are transferred."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

try:
    from .revisions import stereo_revision
except ImportError:
    from revisions import stereo_revision

PIERDR_REVISION = '4a246dc69fe9f513b5040c19a276a61d23d7c4ed'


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
    args = parser.parse_args()
    revision = stereo_revision()
    args.output.mkdir(parents=True, exist_ok=False)
    app_revision = git('-C', str(args.app_checkout), 'rev-parse', '--verify', f'{args.app_revision}^{{commit}}')
    with (args.output / 'app-orchestration.tar').open('wb') as archive:
        subprocess.run(['git', '-C', str(args.app_checkout), 'archive', '--format=tar', app_revision, 'integrations/orchestration'], stdout=archive, check=True)
    (args.output / 'app-revision.txt').write_text(app_revision + '\n', encoding='ascii')
    pins = json.loads(git('-C', str(args.pierdr), 'show', f'{PIERDR_REVISION}:scripts/curated-packages.json'))
    pins['pi-stereo-view']['revision'] = revision
    (args.output / 'stereo-revision.txt').write_text(revision + '\n', encoding='ascii')
    with tempfile.TemporaryDirectory() as temporary:
        work = Path(temporary)
        bundle(args.pierdr, PIERDR_REVISION, args.output / 'pierdr.bundle', work)
        for name, pin in pins.items():
            bundle(args.packages / name, pin['revision'], args.output / f'{name}.bundle', work)
    print(args.output.resolve())


if __name__ == '__main__':
    main()
