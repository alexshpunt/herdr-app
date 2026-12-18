#!/usr/bin/env python3
"""Validate or verify selected stand inputs before a native submit."""
from __future__ import annotations

import argparse
import os
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE / 'profile'))
import preflight  # pyright: ignore[reportImplicitRelativeImport]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--dry-run', action='store_true', help='accepted for native-check preflight usage')
    parser.add_argument('--verify', action='store_true', help='verify the sealed native-check upload against a passed receipt')
    parser.add_argument('--spec', type=Path)
    parser.add_argument('--receipt', type=Path)
    parser.add_argument('--work', type=Path, help='scratch work directory on a Windows volume')
    parser.add_argument('--keep', action='store_true', help='keep scratch work for inspection')
    parser.add_argument('spec_path', nargs='?', type=Path)
    args = parser.parse_args()
    spec = args.spec or args.spec_path
    if args.verify:
        spec = spec or Path('inputs/spec.json')
        receipt_path = args.receipt or Path('inputs/validation.json')
        result = preflight.verify_uploaded_packet(spec, receipt_path)
        if result.get('status') != 'passed':
            print('stand preflight refused: verification: ' + preflight.refusal_line(result), file=sys.stderr)
            return 1
        print(f"stand preflight verified: {result['scenario']} ({result['inputDigest']})")
        return 0
    if spec is None:
        parser.error('spec file required')
    if args.receipt is not None:
        receipt_path = args.receipt
    elif os.environ.get('PI_NATIVE_WINDOWS_TMP'):
        receipt_path = Path(os.environ['PI_NATIVE_WINDOWS_TMP']) / 'stand-validation.json'
    else:
        receipt_path = spec.resolve().parent / 'validation.json'
    work = args.work.resolve() if args.work is not None else None
    receipt = preflight.run_preflight(spec, receipt_path, work=work, keep=args.keep)
    if receipt.get('status') != 'passed':
        print('stand preflight refused: ' + preflight.refusal_line(receipt), file=sys.stderr)
        return 1
    print(f"stand preflight passed: {receipt['scenario']} ({receipt['inputDigest']})")
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
