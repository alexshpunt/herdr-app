#!/usr/bin/env python3
"""Resolve prefetched snapshot cache entries for the validation submission route.

The supported submit route supplies a complete prefilled snapshot cache. A
missing entry is refused here, before any npm or registry work starts; this
tool never fills or fetches cache entries.
"""
from __future__ import annotations

import os
from pathlib import Path
import re
import sys


def main() -> None:
    args = sys.argv[1:]
    if len(args) < 2 or args[0] not in ('pi', 'ext'):
        raise SystemExit('offline-cache: only prefetched pi and ext snapshots are supported')
    kind, key = args[0], args[1]
    parts = key.split('/')
    if any(not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._+-]*', part) or part in ('.', '..') for part in parts):
        raise SystemExit('offline-cache: invalid key')
    if len(parts) != (2 if kind == 'ext' else 1):
        raise SystemExit('offline-cache: invalid key for kind')
    root_value = os.environ.get('HERDR_STAND_VALIDATION_CACHE')
    if not root_value:
        raise SystemExit('offline-cache: HERDR_STAND_VALIDATION_CACHE is required')
    target = Path(root_value) / kind / '/'.join(parts)
    if not target.is_dir() or not any(target.rglob('*')):
        raise SystemExit(f'offline-cache: required prefilled snapshot cache entry is missing: {kind}/{key}')
    print(target)


if __name__ == '__main__':
    main()
