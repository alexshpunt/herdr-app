#!/usr/bin/env python3
"""Add requested snapshot identities to a completed or failed stand result."""
import argparse
import json
from pathlib import Path


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('result', type=Path)
    parser.add_argument('snapshot', type=Path)
    parser.add_argument('app_commit')
    parser.add_argument('core_commit')
    args = parser.parse_args()

    result = json.loads(args.result.read_text(encoding='utf-8'))
    try:
        snapshot = json.loads(args.snapshot.read_text(encoding='utf-8'))
    except (OSError, ValueError):
        snapshot = None
    result['requestedSnapshot'] = snapshot
    for name, commit in (('app', args.app_commit), ('core', args.core_commit)):
        result[name] = {'commit': commit, **(result.get(name) or {})}
    args.result.write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
