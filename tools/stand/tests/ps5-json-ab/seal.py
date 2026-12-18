#!/usr/bin/env python3
"""Create a pinned, controller-only PowerShell A/B packet; does not launch a test."""
import argparse
import hashlib
import json
import subprocess
from pathlib import Path


ORIGINAL_COMMIT = 'a55763fd7438c24862fa340109d8be9033eedbc8'
FIXTURE_PATH = 'tools/stand/Fixture.ps1'


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path,
                        help='new packet directory, which must not exist')
    args = parser.parse_args()

    original = subprocess.check_output(['git', '-C', str(args.repo), 'show',
                                        f'{ORIGINAL_COMMIT}:{FIXTURE_PATH}'])
    candidate = (args.repo / FIXTURE_PATH).read_bytes()
    harness = (Path(__file__).parent / 'Invoke-Ab.ps1').read_bytes()
    files = {'original.ps1': original, 'candidate.ps1': candidate, 'Invoke-Ab.ps1': harness}
    manifest = {'protocol': 'stand-ps5-json-ab-v1', 'originalCommit': ORIGINAL_COMMIT,
                'files': {name: digest(data) for name, data in files.items()}}
    manifest_bytes = (json.dumps(manifest, sort_keys=True, separators=(',', ':')) + '\n').encode('utf-8')

    args.output.mkdir(mode=0o700)
    for name, data in files.items():
        (args.output / name).write_bytes(data)
    (args.output / 'manifest.json').write_bytes(manifest_bytes)
    print(json.dumps({'packet': str(args.output.resolve()), 'manifestSha256': digest(manifest_bytes),
                      'files': manifest['files']}, sort_keys=True))


if __name__ == '__main__':
    main()
