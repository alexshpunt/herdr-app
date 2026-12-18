#!/usr/bin/env python3
"""Validate a stand packet offline and submit the exact validated bytes.

`validate` runs the production stand loader and fixture preparation in scratch
using the selected App commit's stand sources and the packet's offline
dependency input. `submit` requires that receipt, refuses missing, failed or
stale validation, verifies the frozen packet bytes, and builds one fixed native
runner submission from the validated spec. It never accepts a free-form submit
command or payload override.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shlex
import subprocess
import sys
from typing import Any

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / 'profile'))
import preflight  # pyright: ignore[reportImplicitRelativeImport]


def refuse(message: str, code: int = 65) -> int:
    print(f'stand submit refused: {message}', file=sys.stderr)
    return code


def receipt_for(spec: Path, explicit: Path | None) -> Path:
    return explicit.resolve() if explicit is not None else spec.resolve().parent / 'validation.json'


def validate(spec: Path, receipt_path: Path, work: Path | None) -> int:
    receipt = preflight.run_preflight(spec, receipt_path, work=work)
    if receipt.get('status') != 'passed':
        return refuse('validation failed: ' + preflight.refusal_line(receipt), 66)
    print(f"stand validation passed: {receipt['scenario']} ({receipt['inputDigest']})")
    return 0


def worker_script(spec: preflight.Spec) -> str:
    """Emit the fixed worker shell that consumes the sealed source and frozen inputs."""
    if spec.app_rel is None or spec.core_windows_rel is None or spec.core_linux_rel is None:
        raise preflight.Refusal('package-path', 'builds', 'exact staged build directories are required; the runner binary cache is not byte-bound')
    q = shlex.quote
    def input_path(relative: str) -> str:
        # Safe spec paths contain no quote or shell metacharacter. Keep $PWD outside single quotes
        # so the shell resolves it in the native job's uploaded source root.
        return f'"$PWD/inputs/{relative}"'
    lines = [
        'set -uo pipefail',
        'export PYTHONDONTWRITEBYTECODE=1',
        'unset STAND_STEREO_REVISION HERDR_STAND_SNAPSHOT HERDR_STAND_FIXTURE_MARKER HERDR_STAND_SESSION_SIZE',
        f'export HERDR_STAND_BUNDLES_DIR={input_path(spec.bundles_rel)}',
        f'export HERDR_STAND_APP_COMMIT={q(spec.app_revision)}',
        f'export HERDR_STAND_CORE_COMMIT={q(spec.core_revision)}',
        f'export HERDR_STAND_APP_DIR={input_path(spec.app_rel)}',
        f'export HERDR_STAND_CORE_WINDOWS_DIR={input_path(spec.core_windows_rel)}',
        f'export HERDR_STAND_CORE_LINUX_DIR={input_path(spec.core_linux_rel)}',
    ]
    if spec.snapshot_rel is not None:
        lines.append(f'export HERDR_STAND_SNAPSHOT={input_path(spec.snapshot_rel)}')
    lines += [
        'bash tools/stand/stand.sh install || exit $?',
        'mkdir -p -- "$PI_NATIVE_WINDOWS_TMP/s/plugins" "$PI_NATIVE_WINDOWS_TMP/s/npm-cache" '
        '"$PI_NATIVE_WSL_TMP/s/snapshot-cache" || exit $?',
        f'cp -- {input_path(spec.plugins_archive_rel)} "$PI_NATIVE_WINDOWS_TMP/s/plugins/{spec.plugins_name}.tar.gz" || exit $?',
        f'cp -- {input_path(spec.plugins_pin_rel)} "$PI_NATIVE_WINDOWS_TMP/s/plugins/{spec.plugins_name}.archive.json" || exit $?',
        'STAND_UMASK=$(umask)',
        'umask 022',
        f'tar -xzf {input_path(preflight.NPM_CACHE_ARCHIVE_REL)} -C "$PI_NATIVE_WINDOWS_TMP/s/npm-cache" || exit $?',
    ]
    if spec.offline_snapshot_cache is not None:
        lines.append(f'tar -xzf {input_path(preflight.SNAPSHOT_CACHE_ARCHIVE_REL)} '
                     '-C "$PI_NATIVE_WSL_TMP/s/snapshot-cache" || exit $?')
    lines += [
        'umask "$STAND_UMASK"',
        'export HERDR_STAND_OFFLINE_NPM_CACHE="$PI_NATIVE_WINDOWS_TMP/s/npm-cache"',
        'export HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS="$(wslpath -w "$HERDR_STAND_OFFLINE_NPM_CACHE")"',
        'export HERDR_STAND_OFFLINE_REQUIRED=1',
        'export HERDR_STAND_VALIDATION_CACHE="$PI_NATIVE_WSL_TMP/s/snapshot-cache"',
        'export PI_SNAPSHOT_CACHE="$PWD/tools/stand/profile/offline-cache.py"',
    ]
    if spec.fixture_marker_rel is not None:
        lines.append(f'export HERDR_STAND_FIXTURE_MARKER={input_path(spec.fixture_marker_rel)}')
    lines.append(f'bash tools/stand/stand.sh run {q(spec.run_id)} {q(spec.scenario)} {q(spec.plugins_name)}')
    return '\n'.join(lines)


def verify_worker_command(spec: preflight.Spec, packet: Path, receipt_path: Path) -> list[str]:
    """Construct the native runner argv solely from the validated spec and frozen packet."""
    lines = worker_script(spec)
    args = ['--owner', spec.submission.owner]
    if spec.submission.task is not None:
        args += ['--task', spec.submission.task]
    args += [
        '--machine', 'zinpc',
        '--source', str(spec.source),
        '--revision', spec.app_revision,
        '--path', 'tools/stand',
        '--path', 'defaults/frame/settings',
    ]
    receipt = json.loads(receipt_path.read_text(encoding='utf-8'))
    payload = receipt.get('payload')
    if not isinstance(payload, list) or not payload:
        raise preflight.Refusal('verification', 'payload', 'receipt has no frozen payload')
    payload_paths: set[str] = set()
    for item in payload:
        if not isinstance(item, dict):
            raise preflight.Refusal('verification', 'payload', 'invalid frozen payload entry')
        relative = preflight.safe_relative(item.get('path'), 'verification', 'payload path')
        payload_paths.add(relative)
        args += ['--artifact', f'{packet / relative}:inputs/{relative}']
    required_artifacts = [preflight.NPM_CACHE_ARCHIVE_REL]
    if spec.offline_snapshot_cache is not None:
        required_artifacts.append(preflight.SNAPSHOT_CACHE_ARCHIVE_REL)
    for required in required_artifacts:
        if required not in payload_paths:
            raise preflight.Refusal('verification', required, 'receipt frozen payload is missing a required worker artifact')
    recorded_inputs = receipt.get('inputs')
    if not isinstance(recorded_inputs, dict):
        raise preflight.Refusal('verification', 'validation.json', 'receipt has no input manifest')
    for archive_rel, label in ((preflight.NPM_CACHE_ARCHIVE_REL, 'offline-deps/npm-cache'),
                               (preflight.SNAPSHOT_CACHE_ARCHIVE_REL, 'offline-deps/snapshot-cache')):
        recorded = recorded_inputs.get(label)
        if recorded is None:
            continue
        archive = packet / archive_rel
        if archive_rel not in payload_paths or not archive.is_file():
            raise preflight.Refusal('verification', archive_rel, 'receipt frozen payload is missing a required worker artifact')
        if preflight.archive_tree_digest(archive, label) != recorded:
            raise preflight.Refusal('verification', archive_rel, 'frozen dependency archive does not match validated bytes')
    args += ['--artifact', f'{receipt_path}:inputs/validation.json']
    args += ['--results', str(spec.submission.results)]
    hook = 'python3 tools/stand/native-preflight.py --verify --spec inputs/spec.json --receipt inputs/validation.json'
    args += ['--preflight', hook, '--', 'bash', '-c', lines]
    return [str(spec.submission.native_check), *args]


def submit(spec_path: Path, receipt_path: Path) -> int:
    if not receipt_path.is_file():
        return refuse('validation missing', 65)
    try:
        receipt: dict[str, Any] = json.loads(receipt_path.read_text(encoding='utf-8'))
    except (OSError, ValueError):
        return refuse('validation unreadable', 66)
    if not isinstance(receipt, dict) or receipt.get('version') != 1:
        return refuse('validation malformed', 66)
    if receipt.get('status') != 'passed':
        error = receipt.get('error') or {}
        detail = f"{error.get('step', 'loader')}: {error.get('input', 'stand input')}: {error.get('reason', 'validation failed')}"
        return refuse('validation failed: ' + detail, 66)
    try:
        spec = preflight.parse_spec(spec_path)
    except preflight.Refusal as refusal:
        return refuse(f'validation stale: {refusal.step}: {refusal.input}: {refusal.reason}', 67)
    recorded = receipt.get('inputs')
    if not isinstance(recorded, dict) or preflight.sha256_file(spec.path) != recorded.get('spec.json'):
        return refuse('validation stale: spec.json changed after validation', 67)
    changed = preflight.verify_original_inputs(spec, receipt)
    if changed is not None:
        return refuse(f'validation stale: {changed} changed after validation', 67)
    packet = preflight.packet_dir_for(receipt_path)
    payload = receipt.get('payload')
    if not isinstance(payload, list) or not payload or not packet.is_dir():
        return refuse('validation stale: frozen payload is missing', 67)
    for item in payload:
        if not isinstance(item, dict) or not isinstance(item.get('path'), str) or not isinstance(item.get('sha256'), str):
            return refuse('validation stale: frozen payload entry is invalid', 67)
        try:
            relative = preflight.safe_relative(item['path'], 'verification', 'payload path')
        except preflight.Refusal:
            return refuse('validation stale: frozen payload path is invalid', 67)
        frozen = packet / relative
        if not frozen.is_file() or preflight.sha256_file(frozen) != item['sha256']:
            return refuse(f'validation stale: frozen payload {relative} changed after validation', 67)
    try:
        command = verify_worker_command(spec, packet, receipt_path)
    except preflight.Refusal as refusal:
        return refuse(f'validation stale: {refusal.step}: {refusal.input}: {refusal.reason}', 67)
    if not spec.submission.native_check.is_file():
        return refuse('native submit runner is missing', 64)
    try:
        result = subprocess.run(command)
    except OSError as error:
        return refuse('could not start native submit runner: ' + preflight.sanitize(str(error)), 70)
    return result.returncode


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='operation', required=True)
    for name in ('validate', 'submit'):
        command = sub.add_parser(name)
        command.add_argument('--spec', type=Path, required=True)
        command.add_argument('--receipt', type=Path)
        if name == 'validate':
            command.add_argument('--work', type=Path)
    args = parser.parse_args()
    receipt_path = receipt_for(args.spec, args.receipt)
    if args.operation == 'validate':
        return validate(args.spec, receipt_path, args.work.resolve() if args.work is not None else None)
    return submit(args.spec, receipt_path)


if __name__ == '__main__':
    raise SystemExit(main())
