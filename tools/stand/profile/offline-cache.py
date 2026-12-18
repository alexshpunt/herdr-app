#!/usr/bin/env python3
"""Scratch-local snapshot cache for offline stand validation.

The production loader invokes the cache tool for `pi` and `ext` snapshots. This
tool runs the same loader fill command in a scratch cache and never retrieves
CI artifacts or contacts a registry. Missing offline dependencies fail inside
npm's `--offline` mode instead of being fetched.
"""
from __future__ import annotations

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile


def main() -> None:
    args = sys.argv[1:]
    if len(args) < 2 or args[0] not in ('pi', 'ext'):
        raise SystemExit('offline-cache: only pi and ext snapshots can be prepared offline')
    kind, key = args[0], args[1]
    fill = args[2:]
    if fill[:1] == ['--']:
        fill = fill[1:]
    if not fill:
        raise SystemExit('offline-cache: missing fill command')
    parts = key.split('/')
    if any(not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._+-]*', part) or part in ('.', '..') for part in parts):
        raise SystemExit('offline-cache: invalid key')
    if len(parts) != (2 if kind == 'ext' else 1):
        raise SystemExit('offline-cache: invalid key for kind')
    root_value = os.environ.get('HERDR_STAND_VALIDATION_CACHE')
    if not root_value:
        raise SystemExit('offline-cache: HERDR_STAND_VALIDATION_CACHE is required')
    root = Path(root_value)
    target = root / kind / '/'.join(parts)
    if target.is_dir():
        print(target)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    fills = root / '.fills'
    fills.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='fill-', dir=fills) as temporary:
        output = Path(temporary) / 'snapshot'
        output.mkdir()
        env = {**os.environ, 'PI_SNAPSHOT_FILL_DIR': str(output)}
        subprocess.run(fill, env=env, check=True)
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.exists():
            shutil.rmtree(output)
        else:
            os.replace(output, target)
    print(target)


if __name__ == '__main__':
    main()
