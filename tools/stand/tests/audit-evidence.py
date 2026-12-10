#!/usr/bin/env python3
"""Check a real stand export against the routing tokens observed in its scratch."""
import argparse
from pathlib import Path


TEXT_SUFFIXES = {'.json', '.txt', '.log'}


class Arguments(argparse.Namespace):
    secrets: Path = Path()
    export: Path = Path()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    _ = parser.add_argument('secrets', type=Path)
    _ = parser.add_argument('export', type=Path)
    args = parser.parse_args(namespace=Arguments())
    secrets = [line for line in args.secrets.read_text(encoding='utf-8').splitlines() if len(line) >= 8]
    if not secrets:
        raise ValueError('The fixture observed no routing token; the audit would prove nothing')
    paths = [path for path in args.export.iterdir() if path.is_file() and path.suffix in TEXT_SUFFIXES]
    if not paths:
        raise ValueError('No text evidence was exported')
    if (args.export / '.stand-routing-secrets').exists():
        raise ValueError('The private token registry was exported')
    for path in paths:
        text = path.read_text(encoding='utf-8')
        if any(secret in text for secret in secrets):
            raise ValueError(f'Observed routing credential present in {path.name}')
    print(f'Evidence redaction: PASS ({len(secrets)} observed tokens, {len(paths)} text artifacts)')


if __name__ == '__main__':
    main()
