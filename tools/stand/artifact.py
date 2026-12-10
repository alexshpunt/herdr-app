#!/usr/bin/env python3
"""Verify a CI artifact and copy its verified bytes into a new private directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
from typing import cast


def stage(source: Path, destination: Path, repo: str, binary: str) -> None:
    manifest_path = source / 'manifest.json'
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError('Missing or unsafe artifact manifest')
    raw = manifest_path.read_bytes()
    parsed = cast(object, json.loads(raw))
    if not isinstance(parsed, dict):
        raise ValueError('Invalid artifact manifest')
    manifest = cast(dict[str, object], parsed)
    entries = manifest.get('files')
    if (manifest.get('repo') != repo or not re.fullmatch(r'[a-f0-9]{40}', str(manifest.get('commit', '')))
            or not isinstance(manifest.get('branch'), str) or not manifest['branch']
            or not re.fullmatch(r'[0-9]+', str(manifest.get('run_id', '')))
            or not isinstance(entries, dict) or binary not in entries):
        raise ValueError('Invalid artifact identity or missing executable')
    files = cast(dict[str, object], entries)
    for name, digest in files.items():
        parts = name.split('/')
        if (not name or any(part in ('', '.', '..') for part in parts)
                or '\\' in name or ':' in name or name == 'manifest.json'
                or not isinstance(digest, str) or not re.fullmatch(r'[a-f0-9]{64}', digest)):
            raise ValueError(f'Invalid artifact entry: {name}')
    actual: set[str] = set()
    for root, dirs, names in os.walk(source, followlinks=False):
        for name in dirs + names:
            path = Path(root) / name
            if path.is_symlink():
                raise ValueError(f'Artifact contains a symlink: {path}')
        for name in names:
            path = Path(root) / name
            if not path.is_file():
                raise ValueError(f'Artifact contains a non-file: {path}')
            actual.add(path.relative_to(source).as_posix())
    if actual != set(files) | {'manifest.json'}:
        raise ValueError('Artifact files do not match manifest')
    destination.mkdir(parents=True, exist_ok=False)
    try:
        for name, digest in files.items():
            target = destination.joinpath(*PurePosixPath(name).parts)
            target.parent.mkdir(parents=True, exist_ok=True)
            hasher = hashlib.sha256()
            with (source / name).open('rb') as src, target.open('xb') as dst:
                for block in iter(lambda: src.read(1024 * 1024), b''):
                    hasher.update(block)
                    _ = dst.write(block)
            if hasher.hexdigest() != digest:
                raise ValueError(f'Artifact hash mismatch: {name}')
        _ = (destination / 'manifest.json').write_bytes(raw)
    except BaseException:
        shutil.rmtree(destination)
        raise


def main() -> None:
    parser = argparse.ArgumentParser()
    _ = parser.add_argument('source', type=Path)
    _ = parser.add_argument('destination', type=Path)
    _ = parser.add_argument('repo')
    _ = parser.add_argument('binary')
    args = parser.parse_args()
    stage(cast(Path, args.source), cast(Path, args.destination), cast(str, args.repo), cast(str, args.binary))


if __name__ == '__main__':
    main()
