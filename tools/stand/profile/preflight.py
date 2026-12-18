#!/usr/bin/env python3
"""Offline stand input validation using the production stand profile loader.

Validation extracts the selected App commit's `tools/stand` and Settings
specimen, prepares the selected source bundles, plugins archive, staged builds
and fixture inputs in scratch with the production loader, and writes a receipt
plus a frozen payload directory. The loader consumes a complete prefilled
snapshot cache and a supplied offline npm cache from private scratch copies;
missing inputs refuse before npm and no cache entries are filled or fetched.
No desktop, App, Core or live profile is opened.
"""
from __future__ import annotations

from dataclasses import dataclass, replace
import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
from typing import Any, cast


HERE = Path(__file__).resolve().parent
PACKAGES = ('pi-stereo-view', 'pi-agent-paste', 'pi-agent-ask')
REQUIRED_BUNDLES = ('snapshot.json', 'app-revision.txt', 'stereo-revision.txt',
                    'app-orchestration.tar', 'pierdr.bundle', *(f'{name}.bundle' for name in PACKAGES))
POWERSHELL = '/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe'
SAFE_RELATIVE = re.compile(r'^[A-Za-z0-9][A-Za-z0-9._/-]*$')
SOURCE_LABELS = ('scenario/', 'defaults/frame/settings/', 'defaults/frame/settings', 'tools/stand', 'tools/stand/')
NPM_CACHE_ARCHIVE_REL = 'offline-deps/npm-cache.tar.gz'
SNAPSHOT_CACHE_ARCHIVE_REL = 'offline-deps/snapshot-cache.tar.gz'


class Refusal(Exception):
    def __init__(self, step: str, input_name: str, reason: str) -> None:
        super().__init__(f'{step}: {input_name}: {reason}')
        self.step = step
        self.input = input_name
        self.reason = reason


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(block)
    return digest.hexdigest()


def canonical_json(value: object) -> str:
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True)


def add_file(manifest: dict[str, str], label: str, path: Path) -> None:
    manifest[label] = sha256_file(path)


def add_tree(manifest: dict[str, str], label: str, root: Path) -> None:
    if not root.is_dir():
        raise Refusal('package-path', label, 'input directory is missing')
    files = 0
    for folder, dirs, names in os.walk(root, followlinks=False):
        dirs.sort()
        names.sort()
        for name in names:
            path = Path(folder) / name
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                manifest[f'{label}/{relative}'] = 'symlink:' + os.readlink(path)
            elif path.is_file():
                add_file(manifest, f'{label}/{relative}', path)
                files += 1
            else:
                raise Refusal('package-path', f'{label}/{relative}', 'input is not a regular file')
            if len(manifest) > 20000:
                raise Refusal('package-path', label, 'input has too many files')
    if files == 0:
        raise Refusal('package-path', label, 'input directory is empty')


def add_tree_digest(manifest: dict[str, str], label: str, root: Path) -> None:
    if not root.is_dir():
        raise Refusal('offline-deps', label, 'offline dependency input is missing')
    entries: dict[str, str] = {}
    files = 0
    for folder, dirs, names in os.walk(root, followlinks=False):
        dirs.sort()
        names.sort()
        for name in names:
            path = Path(folder) / name
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                entries[relative] = 'symlink:' + os.readlink(path)
            elif path.is_file():
                mode = stat.S_IMODE(path.stat().st_mode) & 0o111
                entries[relative] = f'{mode:03o}:{sha256_file(path)}'
                files += 1
            else:
                raise Refusal('offline-deps', f'{label}/{relative}', 'input is not a regular file')
            if len(entries) > 200000:
                raise Refusal('offline-deps', label, 'offline dependency input has too many files')
    if files == 0:
        raise Refusal('offline-deps', label, 'offline dependency input is empty')
    manifest[label] = hashlib.sha256(canonical_json(entries).encode('ascii')).hexdigest()


def safe_symlink_target(relative: str, target: str) -> bool:
    if not target or target.startswith('/') or '\\' in target:
        return False
    resolved = os.path.normpath(os.path.join(Path(relative).parent.as_posix(), target))
    return resolved != '..' and not resolved.startswith('../') and not resolved.startswith('/')


def tree_digest(root: Path, label: str) -> str:
    if not root.is_dir():
        raise Refusal('offline-deps', label, 'offline dependency input is missing')
    entries: dict[str, str] = {}
    files = 0
    for folder, dirs, names in os.walk(root, followlinks=False):
        dirs.sort()
        names.sort()
        for name in names:
            path = Path(folder) / name
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                target = os.readlink(path)
                if not safe_symlink_target(relative, target):
                    raise Refusal('offline-deps', f'{label}/{relative}', 'input symlink leaves the tree')
                entries[relative] = 'symlink:' + target
            elif path.is_file():
                mode = stat.S_IMODE(path.stat().st_mode) & 0o111
                entries[relative] = f'{mode:03o}:{sha256_file(path)}'
                files += 1
            else:
                raise Refusal('offline-deps', f'{label}/{relative}', 'input is not a regular file')
            if len(entries) > 200000:
                raise Refusal('offline-deps', label, 'offline dependency input has too many files')
    if files == 0:
        raise Refusal('offline-deps', label, 'offline dependency input is empty')
    return hashlib.sha256(canonical_json(entries).encode('ascii')).hexdigest()


def archive_tree(root: Path, destination: Path, label: str) -> None:
    """Write a deterministic gzip tar of a file/symlink tree for sealed transfer."""
    if not root.is_dir():
        raise Refusal('offline-deps', label, 'offline dependency input is missing')
    if destination.exists():
        raise Refusal('package-path', destination.name, 'frozen payload path collides with an input')
    destination.parent.mkdir(parents=True, exist_ok=True)
    files: list[tuple[str, Path]] = []
    for folder, dirs, names in os.walk(root, followlinks=False):
        dirs.sort()
        names.sort()
        for name in names:
            path = Path(folder) / name
            relative = path.relative_to(root).as_posix()
            if path.is_symlink():
                target = os.readlink(path)
                if not safe_symlink_target(relative, target):
                    raise Refusal('offline-deps', f'{label}/{relative}', 'input symlink leaves the tree')
            elif not path.is_file():
                raise Refusal('offline-deps', f'{label}/{relative}', 'input is not a regular file')
            files.append((relative, path))
    if not files:
        raise Refusal('offline-deps', label, 'offline dependency input is empty')
    with destination.open('wb') as raw:
        with gzip.GzipFile(fileobj=raw, mode='wb', mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode='w') as archive:
                for relative, path in files:
                    info = tarfile.TarInfo(relative)
                    info.uid = info.gid = 0
                    info.uname = info.gname = ''
                    info.mtime = 0
                    if path.is_symlink():
                        info.type = tarfile.SYMTYPE
                        info.linkname = os.readlink(path)
                        info.mode = 0o777
                        archive.addfile(info)
                    else:
                        info.size = path.stat().st_size
                        info.mode = 0o755 if stat.S_IMODE(path.stat().st_mode) & 0o111 else 0o644
                        with path.open('rb') as stream:
                            archive.addfile(info, stream)


def extract_tree_archive(source: Path, destination: Path) -> None:
    if destination.exists():
        shutil.rmtree(destination)
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(source, 'r:gz') as archive:
        archive.extractall(destination, filter='data')


def archive_tree_digest(source: Path, label: str) -> str:
    """Compute the tree digest of a frozen gzip tar without extracting it."""
    entries: dict[str, str] = {}
    files = 0
    try:
        with tarfile.open(source, 'r:gz') as archive:
            for member in archive:
                relative = member.name
                parts = relative.split('/')
                if (not relative or relative.startswith('/') or '\\' in relative
                        or any(part in ('', '.', '..') for part in parts)):
                    raise Refusal('offline-deps', label, 'frozen dependency archive has an unsafe path')
                if member.isdir():
                    continue
                if member.issym():
                    target = member.linkname
                    if not safe_symlink_target(relative, target):
                        raise Refusal('offline-deps', label, 'frozen dependency archive has an unsafe symlink')
                    entries[relative] = 'symlink:' + target
                elif member.isreg():
                    stream = archive.extractfile(member)
                    if stream is None:
                        raise Refusal('offline-deps', label, 'frozen dependency archive entry is unreadable')
                    digest = hashlib.sha256()
                    for block in iter(lambda: stream.read(1024 * 1024), b''):
                        digest.update(block)
                    mode = member.mode & 0o111
                    entries[relative] = f'{mode:03o}:{digest.hexdigest()}'
                    files += 1
                else:
                    raise Refusal('offline-deps', label, 'frozen dependency archive entry is not a file')
                if len(entries) > 200000:
                    raise Refusal('offline-deps', label, 'offline dependency input has too many files')
    except (OSError, tarfile.TarError) as error:
        raise Refusal('offline-deps', label, 'frozen dependency archive is unreadable') from error
    if files == 0:
        raise Refusal('offline-deps', label, 'offline dependency input is empty')
    return hashlib.sha256(canonical_json(entries).encode('ascii')).hexdigest()


def safe_relative(value: object, step: str, label: str) -> str:
    if not isinstance(value, str) or not value or '//' in value or value.startswith('/') or '\\' in value:
        raise Refusal(step, label, 'path must be relative to the stand packet')
    parts = value.split('/')
    if any(part in ('', '.', '..') for part in parts) or not SAFE_RELATIVE.fullmatch(value):
        raise Refusal(step, label, 'path must be a safe relative path')
    return value


def resolve_input(base: Path, value: object, step: str, label: str) -> tuple[Path, str]:
    relative = safe_relative(value, step, label)
    return base / relative, relative


def resolve_source(base: Path, value: object) -> Path:
    if not isinstance(value, str) or not value:
        raise Refusal('source', 'source', 'source repository path is required')
    path = Path(value)
    return path if path.is_absolute() else (base / path).resolve()


def read_json_input(path: Path, step: str, label: str) -> dict[str, Any]:
    try:
        value = json.loads(path.read_text(encoding='utf-8'))
    except FileNotFoundError as error:
        raise Refusal(step, label, 'input file is missing') from error
    except (OSError, ValueError) as error:
        raise Refusal(step, label, 'input is not valid JSON') from error
    if not isinstance(value, dict):
        raise Refusal(step, label, 'input must be a JSON object')
    return cast(dict[str, Any], value)


@dataclass
class Submission:
    owner: str
    task: str | None
    native_check: Path
    results: Path


@dataclass
class Spec:
    path: Path
    raw: dict[str, Any]
    base: Path
    scenario: str
    run_id: str
    plugins_name: str
    plugins_archive: Path
    plugins_archive_rel: str
    plugins_pin_path: Path
    plugins_pin_rel: str
    plugins_pin: dict[str, Any]
    bundles: Path
    bundles_rel: str
    snapshot_override: Path | None
    snapshot_rel: str | None
    app_revision: str
    core_revision: str
    offline_npm_cache: Path
    offline_rel: str
    offline_snapshot_cache: Path | None
    app_dir: Path | None
    app_rel: str | None
    core_windows_dir: Path | None
    core_windows_rel: str | None
    core_linux_dir: Path | None
    core_linux_rel: str | None
    fixture_marker: Path | None
    fixture_marker_rel: str | None
    source: Path
    submission: Submission


def parse_spec(spec_path: Path) -> Spec:
    spec_path = spec_path.resolve()
    raw = read_json_input(spec_path, 'spec', 'spec.json')
    base = spec_path.parent
    scenario = raw.get('scenario')
    if not isinstance(scenario, str) or not re.fullmatch(r'[a-z0-9][a-z0-9-]{0,31}', scenario):
        raise Refusal('scenario', 'spec.json', 'invalid selected scenario')
    run_id = raw.get('runId', 'preflight')
    if not isinstance(run_id, str) or not re.fullmatch(r'[a-z0-9][a-z0-9-]{5,31}', run_id):
        raise Refusal('scenario', 'runId', 'invalid run ID')
    plugins = raw.get('plugins')
    if not isinstance(plugins, dict):
        raise Refusal('package-path', 'plugins', 'missing plugins selection')
    plugins_name = plugins.get('name')
    if not isinstance(plugins_name, str) or not re.fullmatch(r'[a-z0-9-]{1,32}', plugins_name):
        raise Refusal('package-path', 'plugins/name', 'invalid plugins name')
    plugins_archive, plugins_archive_rel = resolve_input(base, plugins.get('archive'), 'package-path', 'plugins archive')
    pin_value = plugins.get('pin')
    if pin_value is None:
        pin_value = plugins_archive_rel + '.json'
    plugins_pin_path, plugins_pin_rel = resolve_input(base, pin_value, 'package-path', 'plugins pin')
    pin = read_json_input(plugins_pin_path, 'pin', f'plugins/{plugins_name}.archive.json')
    app_revision = raw.get('appRevision')
    core_revision = raw.get('coreRevision')
    for value, label in ((app_revision, 'appRevision'), (core_revision, 'coreRevision')):
        if not isinstance(value, str) or not re.fullmatch(r'[0-9a-f]{40}', value):
            raise Refusal('pin', label, 'must be a full lowercase commit ID')
    app_revision = cast(str, app_revision)
    core_revision = cast(str, core_revision)
    bundles, bundles_rel = resolve_input(base, raw.get('bundles'), 'package-path', 'bundles')
    snapshot_override = None
    snapshot_rel = None
    if raw.get('snapshot') is not None:
        snapshot_override, snapshot_rel = resolve_input(base, raw.get('snapshot'), 'package-path', 'snapshot.json')
    offline = raw.get('offlineDeps')
    if isinstance(offline, dict):
        offline_value: object = offline.get('npmCache')
        snapshot_cache_value: object = offline.get('snapshotCache')
    else:
        offline_value = offline
        snapshot_cache_value = None
    offline_path, offline_rel = resolve_input(base, offline_value, 'offline-deps', 'npm-cache')
    if not (offline_path / '_cacache').is_dir() and (offline_path / 'npm-cache').is_dir():
        offline_path = offline_path / 'npm-cache'
        offline_rel = offline_rel + '/npm-cache'
    offline_snapshot_cache = None
    if snapshot_cache_value is not None:
        offline_snapshot_cache, _ = resolve_input(base, snapshot_cache_value, 'offline-deps', 'snapshot-cache')
    elif (base / 'offline-deps/snapshot-cache').is_dir():
        offline_snapshot_cache = base / 'offline-deps/snapshot-cache'
    def optional_dir(key: str) -> tuple[Path | None, str | None]:
        value = raw.get(key)
        if value is None:
            return None, None
        return resolve_input(base, value, 'package-path', key)
    app_dir, app_rel = optional_dir('appDir')
    core_windows_dir, core_windows_rel = optional_dir('coreWindowsDir')
    core_linux_dir, core_linux_rel = optional_dir('coreLinuxDir')
    fixture_marker = None
    fixture_marker_rel = None
    if raw.get('fixtureMarker') is not None:
        fixture_marker, fixture_marker_rel = resolve_input(base, raw.get('fixtureMarker'), 'fixture-marker', 'fixture marker')
    source = resolve_source(base, raw.get('source'))
    submission_raw = raw.get('submission')
    if not isinstance(submission_raw, dict):
        raise Refusal('submit', 'spec.json', 'submission configuration is required')
    owner = submission_raw.get('owner')
    if not isinstance(owner, str) or not re.fullmatch(r'[A-Za-z0-9_.-]{1,64}', owner):
        raise Refusal('submit', 'submission.owner', 'owner must be a simple label')
    task = submission_raw.get('task')
    if task is not None and (not isinstance(task, str) or not re.fullmatch(r'[A-Za-z0-9_.:-]{1,64}', task)):
        raise Refusal('submit', 'submission.task', 'task must be a simple label')
    native_raw = submission_raw.get('nativeCheck')
    if not isinstance(native_raw, str) or not native_raw:
        raise Refusal('submit', 'submission.nativeCheck', 'native submit runner path is required')
    native_path = Path(native_raw)
    if not native_path.is_absolute():
        native_path = (base / native_path).resolve()
    result_raw = submission_raw.get('results')
    if not isinstance(result_raw, str) or not result_raw:
        raise Refusal('submit', 'submission.results', 'results path is required')
    results = Path(result_raw)
    if not results.is_absolute():
        results = (base / results).resolve()
    submission = Submission(owner, cast(str | None, task), native_path, results)
    return Spec(spec_path, raw, base, scenario, run_id, plugins_name,
                plugins_archive, plugins_archive_rel, plugins_pin_path, plugins_pin_rel, pin,
                bundles, bundles_rel, snapshot_override, snapshot_rel,
                app_revision, core_revision, offline_path, offline_rel, offline_snapshot_cache,
                app_dir, app_rel, core_windows_dir, core_windows_rel,
                core_linux_dir, core_linux_rel, fixture_marker, fixture_marker_rel,
                source, submission)


def validate_revisions_and_inputs(spec: Spec, *, stand_dir: Path | None,
                                  source_root: Path | None,
                                  require_offline: bool = True) -> tuple[dict[str, Any], dict[str, str]]:
    """Check selected pins and paths without replacing the production loader."""
    pin = spec.plugins_pin
    commit, archive_sha = pin.get('commit'), pin.get('sha256')
    if not isinstance(commit, str) or not re.fullmatch(r'[0-9a-f]{40}', commit) or not isinstance(archive_sha, str) or not re.fullmatch(r'[0-9a-f]{64}', archive_sha):
        raise Refusal('pin', f'plugins/{spec.plugins_name}.archive.json', 'invalid archive pin')
    if stand_dir is not None:
        scenario_file = stand_dir / 'scenarios' / f'{spec.scenario}.ps1'
        provider_file = stand_dir / 'scenarios' / f'{spec.scenario}.provider.json'
        if not scenario_file.is_file():
            raise Refusal('scenario', f'scenario/{spec.scenario}.ps1', 'selected scenario is missing')
        if not provider_file.is_file():
            raise Refusal('scenario', f'scenario/{spec.scenario}.provider.json', 'selected scenario provider is missing')
    else:
        scenario_file = provider_file = None
    if not spec.plugins_archive.is_file():
        raise Refusal('package-path', f'plugins/{spec.plugins_name}.tar.gz', 'plugins archive is missing')
    actual_archive = sha256_file(spec.plugins_archive)
    if actual_archive != archive_sha:
        raise Refusal('pin', f'plugins/{spec.plugins_name}.tar.gz', 'plugins archive does not match its pinned SHA-256')
    if not spec.bundles.is_dir():
        raise Refusal('package-path', 'bundles', 'source bundle directory is missing')
    for name in REQUIRED_BUNDLES:
        if not (spec.bundles / name).is_file():
            raise Refusal('package-path', f'bundles/{name}', 'package source bundle is missing')
    snapshot_path = spec.snapshot_override if spec.snapshot_override is not None else spec.bundles / 'snapshot.json'
    snapshot = read_json_input(snapshot_path, 'package-path', 'snapshot.json')
    extensions = snapshot.get('extensions')
    if not isinstance(extensions, dict) or set(extensions) != set(PACKAGES):
        raise Refusal('pin', 'snapshot.json', 'snapshot must list the three curated packages')
    extensions = cast(dict[str, object], extensions)
    pi_version, pierdr_revision = snapshot.get('piVersion'), snapshot.get('pierdrRevision')
    if not isinstance(pi_version, str) or not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', pi_version):
        raise Refusal('pin', 'snapshot.json:piVersion', 'Pi version must be an exact version')
    if not isinstance(pierdr_revision, str) or not re.fullmatch(r'[0-9a-f]{40}', pierdr_revision):
        raise Refusal('pin', 'snapshot.json:pierdrRevision', 'Pierdr revision must be a full lowercase commit ID')
    revisions_by_package: dict[str, str] = {}
    for name in PACKAGES:
        revision = extensions.get(name)
        if not isinstance(revision, str) or not re.fullmatch(r'[0-9a-f]{40}', revision):
            raise Refusal('pin', f'snapshot.json:{name}', 'package revision must be a full lowercase commit ID')
        revisions_by_package[name] = revision
    if (spec.bundles / 'app-revision.txt').read_text(encoding='ascii').strip() != spec.app_revision:
        raise Refusal('pin', 'bundles/app-revision.txt', 'source bundles do not match the selected App commit')
    prepared_stereo = (spec.bundles / 'stereo-revision.txt').read_text(encoding='ascii').strip()
    if prepared_stereo != revisions_by_package['pi-stereo-view']:
        raise Refusal('pin', 'pi-stereo-view', 'snapshot does not match the prepared Stereo bundle')
    override = os.environ.get('STAND_STEREO_REVISION')
    if override is not None:
        if not re.fullmatch(r'[0-9a-f]{40}', override):
            raise Refusal('pin', 'STAND_STEREO_REVISION', 'must be a full lowercase commit ID')
        prepared_snapshot = read_json_input(spec.bundles / 'snapshot.json', 'pin', 'bundles/snapshot.json')
        prepared_ext = cast(dict[str, object], prepared_snapshot.get('extensions', {}))
        if prepared_ext.get('pi-stereo-view') != override or revisions_by_package['pi-stereo-view'] != override:
            raise Refusal('pin', 'STAND_STEREO_REVISION', 'does not match the prepared Stereo bundle')
    if require_offline and (not spec.offline_npm_cache.is_dir() or not (spec.offline_npm_cache / '_cacache').is_dir()):
        raise Refusal('offline-deps', 'npm-cache', 'offline dependency cache is missing')
    if require_offline and not any((spec.offline_npm_cache / '_cacache').rglob('*')):
        raise Refusal('offline-deps', 'npm-cache', 'offline dependency cache is empty')
    if require_offline:
        if spec.offline_snapshot_cache is None or not spec.offline_snapshot_cache.is_dir():
            raise Refusal('offline-deps', 'snapshot-cache', 'complete prefilled snapshot cache is required')
        required_entries = [
            f'pi/{pi_version}',
            f'ext/pi-stereo-view-gui-v2/{revisions_by_package["pi-stereo-view"]}',
            f'ext/pi-agent-paste/{revisions_by_package["pi-agent-paste"]}',
            f'ext/pi-agent-ask/{revisions_by_package["pi-agent-ask"]}',
            f'ext/pierdr-target/{pierdr_revision}',
            f'ext/herdr-orchestration/{spec.app_revision}',
        ]
        for relative in required_entries:
            entry = spec.offline_snapshot_cache / relative
            if not entry.is_dir() or not any(path.is_file() or path.is_symlink() for path in entry.rglob('*')):
                raise Refusal('offline-deps', f'snapshot-cache/{relative}',
                              'required prefilled snapshot cache entry is missing')

    builds: dict[str, tuple[Path, str]] = {}
    for key, value in (('appDir', spec.app_dir), ('coreWindowsDir', spec.core_windows_dir),
                       ('coreLinuxDir', spec.core_linux_dir)):
        if value is None:
            raise Refusal('package-path', key, 'exact staged build directory is required; the runner binary cache is not byte-bound')
    assert spec.app_dir is not None and spec.core_windows_dir is not None and spec.core_linux_dir is not None
    builds['app'] = (spec.app_dir, spec.app_revision)
    builds['core-windows'] = (spec.core_windows_dir, spec.core_revision)
    builds['core-linux'] = (spec.core_linux_dir, spec.core_revision)
    for label, (directory, expected) in builds.items():
        if not directory.is_dir():
            raise Refusal('package-path', label, 'staged build directory is missing')
        manifest = read_json_input(directory / 'manifest.json', 'package-path', f'{label}/manifest.json')
        if manifest.get('commit') != expected:
            raise Refusal('pin', f'{label}/manifest.json', 'build commit does not match the selected revision')

    manifest: dict[str, str] = {}
    add_file(manifest, 'spec.json', spec.path)
    if stand_dir is not None and scenario_file is not None and provider_file is not None:
        add_tree(manifest, 'tools/stand', stand_dir)
        add_file(manifest, f'scenario/{spec.scenario}.ps1', scenario_file)
        add_file(manifest, f'scenario/{spec.scenario}.provider.json', provider_file)
    if source_root is not None:
        add_tree(manifest, 'defaults/frame/settings', source_root / 'defaults/frame/settings')
    add_file(manifest, f'plugins/{spec.plugins_name}.tar.gz', spec.plugins_archive)
    add_file(manifest, f'plugins/{spec.plugins_name}.archive.json', spec.plugins_pin_path)
    add_tree(manifest, 'bundles', spec.bundles)
    if spec.snapshot_override is not None:
        add_file(manifest, f'snapshot/{spec.snapshot_override.name}', spec.snapshot_override)
    if spec.app_dir is not None:
        add_tree(manifest, 'app', spec.app_dir)
    if spec.core_windows_dir is not None:
        add_tree(manifest, 'core-windows', spec.core_windows_dir)
    if spec.core_linux_dir is not None:
        add_tree(manifest, 'core-linux', spec.core_linux_dir)
    if require_offline:
        add_tree_digest(manifest, 'offline-deps/npm-cache', spec.offline_npm_cache)
        add_tree_digest(manifest, 'offline-deps/snapshot-cache', cast(Path, spec.offline_snapshot_cache))
    if spec.fixture_marker is not None:
        if not spec.fixture_marker.is_file():
            raise Refusal('fixture-marker', spec.fixture_marker.name, 'fixture marker input is missing')
        prior = read_json_input(spec.fixture_marker, 'fixture-marker', spec.fixture_marker.name)
        if (prior.get('phase') != spec.scenario or prior.get('pluginsCommit') != commit
                or prior.get('archiveSha256') != actual_archive):
            raise Refusal('fixture-marker', f'{spec.scenario}-input.json',
                          'fixture marker does not match the selected inputs')
        add_file(manifest, 'fixture-marker', spec.fixture_marker)
    effective_stereo = override if override is not None else revisions_by_package['pi-stereo-view']
    revisions = {
        'scenario': spec.scenario,
        'runId': spec.run_id,
        'appRevision': spec.app_revision,
        'coreRevision': spec.core_revision,
        'plugins': {'name': spec.plugins_name, 'commit': commit, 'archiveSha256': actual_archive},
        'snapshot': {
            'piVersion': pi_version,
            'pierdrRevision': pierdr_revision,
            'extensions': revisions_by_package,
            'effectiveStereoRevision': effective_stereo,
        },
        'builds': {label: expected for label, (_, expected) in builds.items()},
    }
    return revisions, manifest


def manifest_digest(manifest: dict[str, str]) -> str:
    return hashlib.sha256(canonical_json(manifest).encode('ascii')).hexdigest()


def sanitize(text: str) -> str:
    """Keep a refusal readable without publishing raw environment data."""
    for key, value in os.environ.items():
        if len(value) >= 8 and re.search(r'(TOKEN|SECRET|PASSWORD|PASSWD|KEY|AUTH|CREDENTIAL)', key, re.I):
            text = text.replace(value, '<redacted>')
    text = re.sub(r'https?://[^\s\'"]+', '<url>', text)
    text = re.sub(r'(?:[A-Za-z]:\\|/)[^\s\'":,;)]+', lambda match: Path(match.group(0).replace('\\', '/')).name or '<path>', text)
    lines = [line.strip() for line in text.splitlines() if line.strip() and not line.strip().startswith('Traceback') and not line.strip().startswith('File "')]
    return ' | '.join(lines)[-240:] or 'loader failed'


def classify_loader_failure(stderr: str, stdout: str, spec: Spec) -> Refusal:
    text = stderr + '\n' + stdout
    lower = text.lower()
    marker = re.search(r'Stale fixture marker:\s*([^\s]+)', text)
    if marker or 'stale fixture marker' in lower:
        return Refusal('fixture-marker', marker.group(1) if marker else f'{spec.scenario}-input.json',
                       'fixture marker does not match the selected inputs')
    bundle_match = re.search(r'([A-Za-z0-9._-]+\.bundle)', text)
    bundle = bundle_match.group(1) if bundle_match else 'bundles'
    if 'refs/heads/snapshot' in text or "couldn't find remote ref" in lower:
        if bundle == 'pi-stereo-view.bundle':
            return Refusal('stereo-bundle', bundle, 'bundle does not provide refs/heads/snapshot')
        return Refusal('bundle', bundle, 'bundle does not provide refs/heads/snapshot')
    if any(token in lower for token in ('enotcached', 'e404', 'not in cache', 'cache miss', '--offline', 'offline mode', 'no cached')):
        package_match = re.search(r'(?:package|requested).*?(@[^\s\'"]+)', text, re.I)
        package = package_match.group(1).strip("'\"()") if package_match else 'npm-cache'
        return Refusal('offline-deps', package, 'offline dependency input lacks a required package')
    if any(token in lower for token in ('not a valid object name', 'bad object', 'unable to find', 'does not match the selected', 'does not match the prepared', 'must be a full lowercase commit', 'does not list the three curated packages', 'installed an unexpected revision', 'curated package receipt', 'unexpected revision', 'pi version differs')):
        package = next((name for name in (*PACKAGES, 'pierdr', 'app') if name in text), 'snapshot')
        return Refusal('pin', package, sanitize(text))
    missing_match = re.search(r'(?:FileNotFoundError|ENOENT)[^\n]*?([A-Za-z0-9._/-]+)', text)
    if missing_match or 'no such file' in lower or 'missing source directory' in lower or 'is missing' in lower or 'could not find' in lower:
        input_name = missing_match.group(1) if missing_match else 'package path'
        if bundle_match:
            input_name = bundle
        elif 'snapshots/app-mods' in text:
            input_name = 'snapshots/app-mods'
        elif 'settings' in lower:
            input_name = 'defaults/frame/settings'
        return Refusal('package-path', input_name, 'required package path is missing')
    if 'cannot combine root and gui' in lower or 'incomplete gui dependency graph' in lower or 'has runtime dependencies' in lower:
        package = next((name for name in PACKAGES if name in text), 'package')
        return Refusal('package-path', package, sanitize(text))
    return Refusal('loader', 'stand profile', sanitize(text))


def windows_path(path: Path) -> str:
    return subprocess.check_output(['wslpath', '-w', str(path)], text=True).strip()


def powershell_script(script: Path, parameters: dict[str, str], env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    script_win = windows_path(script)
    def quote(value: str) -> str:
        return "'" + value.replace("'", "''") + "'"
    command = '& ' + quote(script_win)
    for key, value in parameters.items():
        command += f' -{key} {quote(value)}'
    command += '; exit $LASTEXITCODE'
    encoded = base64.b64encode(command.encode('utf-16le')).decode('ascii')
    return subprocess.run([POWERSHELL, '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
                           '-EncodedCommand', encoded], env=env, text=True, capture_output=True, timeout=600)


def loader_environment(work_wsl: Path, win_tmp: Path, win_npm: Path, npm_wsl: Path) -> dict[str, str]:
    env = os.environ.copy()
    for key in list(env):
        if key.startswith('PI_NATIVE_DESKTOP') or key in {
            'HERDR_APP_HOME', 'PI_CODING_AGENT_DIR', 'HC_SOCKET', 'HC_SESSION', 'HC_BIN',
            'PI_SNAPSHOT_CACHE', 'PI_SNAPSHOT_LEASE', 'PI_SNAPSHOT_RESULT', 'PI_NATIVE_RESULT_DIR',
            'PI_NATIVE_RUN_ID', 'PI_SNAPSHOT_FILL_DIR', 'STAND_STEREO_REVISION',
            'HERDR_STAND_OFFLINE_NPM_CACHE', 'HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS',
        }:
            env.pop(key, None)
    home = work_wsl / 'home'
    tmp = work_wsl / 'tmp'
    for folder in (home, tmp, work_wsl / 'cache'):
        folder.mkdir(parents=True, exist_ok=True)
    env.update({
        'HOME': str(home), 'TMPDIR': str(tmp), 'TMP': str(tmp), 'TEMP': str(tmp),
        'XDG_CONFIG_HOME': str(work_wsl / 'config'), 'XDG_CACHE_HOME': str(work_wsl / 'cache'),
        'XDG_DATA_HOME': str(work_wsl / 'data'), 'XDG_STATE_HOME': str(work_wsl / 'state'),
        'PI_OFFLINE': '1', 'PI_NATIVE_WINDOWS_TMP': str(win_tmp),
        'PYTHONDONTWRITEBYTECODE': '1',
        'PATH': '/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin',
        'HERDR_STAND_OFFLINE_NPM_CACHE': str(npm_wsl),
        'HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS': windows_path(win_npm),
        'HERDR_STAND_OFFLINE_REQUIRED': '1',
        'HERDR_STAND_VALIDATION_CACHE': str(work_wsl / 'snapshot-cache'),
        'npm_config_offline': 'true', 'npm_config_prefer_offline': 'true',
        'npm_config_update_notifier': 'false', 'npm_config_audit': 'false', 'npm_config_fund': 'false',
        'GIT_ALLOW_PROTOCOL': 'file', 'GIT_TERMINAL_PROMPT': '0',
        'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_CONFIG_SYSTEM': '/dev/null',
        'HTTP_PROXY': 'http://127.0.0.1:9', 'HTTPS_PROXY': 'http://127.0.0.1:9',
        'ALL_PROXY': 'socks5h://127.0.0.1:9', 'NO_PROXY': '',
    })
    return env


def extract_commit(source: Path, revision: str, destination: Path) -> None:
    try:
        subprocess.run(['git', '-C', str(source), 'cat-file', '-e', f'{revision}^{{commit}}'],
                       check=True, capture_output=True, text=True, timeout=60)
    except (subprocess.CalledProcessError, OSError) as error:
        raise Refusal('pin', f'source:{revision}', 'selected App commit is not in the source repository') from error
    archive = subprocess.run(['git', '--no-replace-objects', '-C', str(source), 'archive', '--format=tar',
                              revision, 'tools/stand', 'defaults/frame/settings'],
                             check=False, capture_output=True, timeout=120)
    if archive.returncode != 0:
        raise Refusal('package-path', 'source tools/stand or defaults/frame/settings',
                      'selected App commit lacks staged stand sources')
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(archive.stdout), mode='r:') as tar:
        tar.extractall(destination, filter='data')


def local_work_dirs() -> tuple[Path, Path]:
    profile_raw = subprocess.check_output(
        ['/mnt/c/Windows/System32/cmd.exe', '/c', 'echo %USERPROFILE%'], cwd='/mnt/c', text=True, timeout=20).strip()
    profile = Path(subprocess.check_output(['wslpath', '-u', profile_raw], text=True, timeout=20).strip())
    base = profile / '.tmp' / ('herdr-stand-validate-' + os.urandom(6).hex())
    wsl = Path(tempfile.mkdtemp(prefix='herdr-stand-validate-wsl-', dir='/tmp'))
    base.mkdir(parents=True, mode=0o700)
    return base, wsl


def write_receipt(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + f'.{os.getpid()}.tmp')
    temporary.write_text(json.dumps(value, indent=2, sort_keys=True) + '\n', encoding='utf-8')
    os.replace(temporary, path)


def packet_dir_for(receipt_path: Path) -> Path:
    return receipt_path.resolve().with_name(receipt_path.name + '.packet')


def frost_payload(spec: Spec, packet: Path) -> list[dict[str, str]]:
    """Copy the exact worker-visible input files into the packet and return their manifest."""
    if packet.exists():
        shutil.rmtree(packet)
    packet.mkdir(parents=True, mode=0o700)
    entries: list[dict[str, str]] = []
    def copy_file(source: Path, relative: str, label: str) -> None:
        destination = packet / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, destination)
        entries.append({'path': relative, 'label': label, 'sha256': sha256_file(destination)})
    def copy_tree(source: Path, relative: str, label_prefix: str) -> None:
        if not source.is_dir():
            raise Refusal('package-path', relative, 'input directory is missing')
        destination = packet / relative
        destination.mkdir(parents=True, exist_ok=True)
        for folder, dirs, names in os.walk(source, followlinks=False):
            dirs.sort()
            names.sort()
            base_folder = Path(folder)
            for name in names:
                item = base_folder / name
                rel = item.relative_to(source).as_posix()
                if item.is_symlink() or not item.is_file():
                    raise Refusal('package-path', f'{relative}/{rel}', 'input is not a regular file')
                copy_file(item, f'{relative}/{rel}', f'{label_prefix}/{rel}')
    copy_file(spec.path, 'spec.json', 'spec.json')
    copy_file(spec.plugins_archive, spec.plugins_archive_rel, f'plugins/{spec.plugins_name}.tar.gz')
    copy_file(spec.plugins_pin_path, spec.plugins_pin_rel, f'plugins/{spec.plugins_name}.archive.json')
    copy_tree(spec.bundles, spec.bundles_rel, 'bundles')
    if spec.snapshot_override is not None and spec.snapshot_rel is not None:
        if not spec.snapshot_override.is_file():
            raise Refusal('package-path', spec.snapshot_rel, 'snapshot input is missing')
        copy_file(spec.snapshot_override, spec.snapshot_rel, f'snapshot/{spec.snapshot_override.name}')
    if spec.app_dir is not None and spec.app_rel is not None:
        copy_tree(spec.app_dir, spec.app_rel, 'app')
    if spec.core_windows_dir is not None and spec.core_windows_rel is not None:
        copy_tree(spec.core_windows_dir, spec.core_windows_rel, 'core-windows')
    if spec.core_linux_dir is not None and spec.core_linux_rel is not None:
        copy_tree(spec.core_linux_dir, spec.core_linux_rel, 'core-linux')
    if spec.fixture_marker is not None and spec.fixture_marker_rel is not None:
        if not spec.fixture_marker.is_file():
            raise Refusal('fixture-marker', spec.fixture_marker_rel, 'fixture marker input is missing')
        copy_file(spec.fixture_marker, spec.fixture_marker_rel, 'fixture-marker')
    npm_archive = packet / NPM_CACHE_ARCHIVE_REL
    if npm_archive.exists():
        raise Refusal('package-path', NPM_CACHE_ARCHIVE_REL, 'frozen payload path collides with an input')
    archive_tree(spec.offline_npm_cache, npm_archive, 'offline-deps/npm-cache')
    entries.append({'path': NPM_CACHE_ARCHIVE_REL, 'label': NPM_CACHE_ARCHIVE_REL,
                    'sha256': sha256_file(npm_archive)})
    if spec.offline_snapshot_cache is not None:
        snapshot_archive = packet / SNAPSHOT_CACHE_ARCHIVE_REL
        if snapshot_archive.exists():
            raise Refusal('package-path', SNAPSHOT_CACHE_ARCHIVE_REL, 'frozen payload path collides with an input')
        archive_tree(spec.offline_snapshot_cache, snapshot_archive, 'offline-deps/snapshot-cache')
        entries.append({'path': SNAPSHOT_CACHE_ARCHIVE_REL, 'label': SNAPSHOT_CACHE_ARCHIVE_REL,
                        'sha256': sha256_file(snapshot_archive)})
    entries.sort(key=lambda item: item['path'])
    return entries


def run_preflight(spec_path: Path, receipt_path: Path, *, work: Path | None = None,
                  keep: bool = False) -> dict[str, Any]:
    """Validate one stand selection and atomically write a receipt and frozen packet."""
    spec_path = spec_path.resolve()
    receipt_path = receipt_path.resolve()
    packet = packet_dir_for(receipt_path)
    try:
        spec = parse_spec(spec_path)
    except Refusal as refusal:
        receipt = {'version': 1, 'status': 'failed', 'error': {'step': refusal.step, 'input': refusal.input, 'reason': refusal.reason}}
        write_receipt(receipt_path, receipt)
        return receipt
    revisions: dict[str, Any] | None = None
    manifest: dict[str, str] | None = None
    payload: list[dict[str, str]] = []
    created_roots: list[Path] = []
    try:
        if work is not None:
            work = work.resolve()
            work.mkdir(parents=True, exist_ok=True, mode=0o700)
            scratch = Path(tempfile.mkdtemp(prefix='herdr-stand-work-', dir=work))
            created_roots.append(scratch)
            win_root = scratch / 'windows'
            wsl_root = scratch / 'wsl'
            win_root.mkdir(mode=0o700)
            wsl_root.mkdir(mode=0o700)
        elif os.environ.get('PI_NATIVE_WINDOWS_TMP') and os.environ.get('PI_NATIVE_WSL_TMP'):
            win_root = Path(os.environ['PI_NATIVE_WINDOWS_TMP']) / 'preflight'
            wsl_root = Path(os.environ['PI_NATIVE_WSL_TMP']) / 'preflight'
            if win_root.exists() or wsl_root.exists():
                raise Refusal('fixture-marker', 'preflight scratch', 'scratch already contains a fixture marker or state')
            win_root.mkdir(parents=True, mode=0o700)
            wsl_root.mkdir(parents=True, mode=0o700)
            created_roots = [win_root, wsl_root]
        else:
            base, wsl = local_work_dirs()
            win_root = base / 'preflight'
            wsl_root = wsl / 'preflight'
            win_root.mkdir(parents=True, mode=0o700)
            wsl_root.mkdir(parents=True, mode=0o700)
            created_roots = [base, wsl]
        source_root = wsl_root / 'source-commit'
        extract_commit(spec.source, spec.app_revision, source_root)
        stand_dir = source_root / 'tools/stand'
        if not (source_root / 'defaults/frame/settings').is_dir():
            raise Refusal('package-path', 'defaults/frame/settings', 'settings specimen is missing from the selected commit')
        revisions, manifest = validate_revisions_and_inputs(spec, stand_dir=stand_dir, source_root=source_root)
        payload = frost_payload(spec, packet)
        npm_wsl = wsl_root / 'npm-cache'
        npm_win = win_root / 'npm-cache'
        extract_tree_archive(packet / NPM_CACHE_ARCHIVE_REL, npm_wsl)
        extract_tree_archive(packet / NPM_CACHE_ARCHIVE_REL, npm_win)
        snapshot_cache = None
        if spec.offline_snapshot_cache is not None:
            snapshot_cache = wsl_root / 'snapshot-cache'
            extract_tree_archive(packet / SNAPSHOT_CACHE_ARCHIVE_REL, snapshot_cache)
        frozen = replace(
            spec,
            path=packet / 'spec.json',
            base=packet,
            plugins_archive=packet / spec.plugins_archive_rel,
            plugins_pin_path=packet / spec.plugins_pin_rel,
            bundles=packet / spec.bundles_rel,
            snapshot_override=packet / spec.snapshot_rel if spec.snapshot_rel is not None else None,
            offline_npm_cache=npm_wsl,
            offline_snapshot_cache=snapshot_cache,
            app_dir=packet / spec.app_rel if spec.app_rel is not None else None,
            core_windows_dir=packet / spec.core_windows_rel if spec.core_windows_rel is not None else None,
            core_linux_dir=packet / spec.core_linux_rel if spec.core_linux_rel is not None else None,
            fixture_marker=packet / spec.fixture_marker_rel if spec.fixture_marker_rel is not None else None,
        )
        frozen_revisions, frozen_manifest = validate_revisions_and_inputs(
            frozen, stand_dir=stand_dir, source_root=source_root)
        if frozen_manifest != manifest or frozen_revisions != revisions:
            raise Refusal('stale-input', 'frozen payload', 'selected inputs changed while freezing the validation packet')
        stand_home = win_root / 'stand'
        scripts = stand_home / 'scripts'
        shutil.copytree(stand_dir, scripts, dirs_exist_ok=True)
        plugins_dir = stand_home / 'plugins'
        plugins_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(frozen.plugins_archive, plugins_dir / f'{spec.plugins_name}.tar.gz')
        shutil.copy2(frozen.plugins_pin_path, plugins_dir / f'{spec.plugins_name}.archive.json')
        win_work_tmp = win_root / 'tmp'
        win_work_tmp.mkdir(parents=True, exist_ok=True)
        env = loader_environment(wsl_root, win_root, npm_win, npm_wsl)
        run_root_win = stand_home / 'runs' / f'run-{spec.run_id}'
        if frozen.fixture_marker is not None:
            run_root_win.mkdir(parents=True, exist_ok=True)
            shutil.copy2(frozen.fixture_marker, run_root_win / f'{spec.scenario}-input.json')
        run_root_wsl = wsl_root / 'runs' / f'run-{spec.run_id}'
        windows_profile = run_root_win / 'profile'
        linux_profile = run_root_wsl / 'profile'
        loader_args = [
            sys.executable, str(stand_dir / 'profile/snapshot.py'), 'create',
            '--bundles', str(frozen.bundles), '--cache-tool', str(stand_dir / 'profile/offline-cache.py'),
            '--windows-root', str(windows_profile), '--linux-root', str(linux_profile),
            '--app-revision', spec.app_revision,
        ]
        if frozen.snapshot_override is not None:
            loader_args += ['--snapshot', str(frozen.snapshot_override)]
        if spec.scenario == 'smoke':
            loader_args.append('--skip-stereo-broker')
        loader = subprocess.run(loader_args, env=env, text=True, capture_output=True, timeout=900)
        if loader.returncode != 0:
            raise classify_loader_failure(loader.stderr, loader.stdout, spec)
        assert frozen.core_windows_dir is not None
        core_placeholder = frozen.core_windows_dir / 'herdr-core.exe'
        fixture_result = powershell_script(scripts / 'preflight-fixture.ps1', {
            'Id': spec.run_id,
            'Root': windows_path(run_root_win),
            'WslRoot': str(run_root_wsl),
            'Workspace': windows_path(scripts),
            'StandHome': windows_path(stand_home),
            'Scenario': spec.scenario,
            'PluginsName': spec.plugins_name,
            'Core': windows_path(core_placeholder),
            'Appearance': 'light' if '-light' in spec.run_id else 'dark',
        }, env)
        if fixture_result.returncode != 0 or 'fixture-prepared' not in fixture_result.stdout:
            detail = fixture_result.stderr + '\n' + fixture_result.stdout
            if 'Stale fixture marker' in detail:
                raise Refusal('fixture-marker', f'{spec.scenario}-input.json', 'fixture marker does not match the selected inputs')
            missing = re.search(r'Could not find[^\n]*?([A-Za-z0-9._/-]+)|Cannot find[^\n]*?([A-Za-z0-9._/-]+)', detail)
            if missing or 'package path' in detail.lower():
                input_name = next((value for value in missing.groups() if value), 'package path') if missing else 'package path'
                raise Refusal('package-path', input_name, sanitize(detail))
            raise Refusal('fixture', 'fixture input', sanitize(detail))
        _, after_manifest = validate_revisions_and_inputs(spec, stand_dir=stand_dir, source_root=source_root)
        if after_manifest != manifest:
            changed_labels = sorted(
                key for key in set(manifest) | set(after_manifest)
                if manifest.get(key) != after_manifest.get(key))
            detail = ','.join(changed_labels[:3]) or 'stand inputs'
            raise Refusal('stale-input', detail, 'an input changed while validation was running')
        receipt = {
            'version': 1, 'status': 'passed',
            'scenario': spec.scenario, 'runId': spec.run_id,
            'revisions': revisions, 'inputs': manifest,
            'inputDigest': manifest_digest(manifest),
            'payload': payload, 'error': None,
        }
        write_receipt(receipt_path, receipt)
        return receipt
    except Refusal as refusal:
        receipt = {
            'version': 1, 'status': 'failed', 'scenario': spec.scenario, 'runId': spec.run_id,
            'revisions': revisions, 'inputs': manifest,
            'inputDigest': manifest_digest(manifest) if manifest is not None else None,
            'payload': payload,
            'error': {'step': refusal.step, 'input': refusal.input, 'reason': refusal.reason},
        }
        write_receipt(receipt_path, receipt)
        shutil.rmtree(packet, ignore_errors=True)
        return receipt
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        refusal = Refusal('loader', 'stand profile', sanitize(str(error)))
        receipt = {
            'version': 1, 'status': 'failed', 'scenario': spec.scenario, 'runId': spec.run_id,
            'revisions': revisions, 'inputs': manifest,
            'inputDigest': manifest_digest(manifest) if manifest is not None else None,
            'payload': payload,
            'error': {'step': refusal.step, 'input': refusal.input, 'reason': refusal.reason},
        }
        write_receipt(receipt_path, receipt)
        shutil.rmtree(packet, ignore_errors=True)
        return receipt
    finally:
        if not keep:
            for root in created_roots:
                shutil.rmtree(root, ignore_errors=True)


def verify_original_inputs(spec: Spec, receipt: dict[str, Any]) -> str | None:
    """Return a changed label if the original selected inputs no longer match the receipt."""
    try:
        _, current = validate_revisions_and_inputs(spec, stand_dir=None, source_root=None, require_offline=True)
    except Refusal as refusal:
        return f'{refusal.step}: {refusal.input}'
    except (OSError, ValueError):
        return 'stand inputs'
    recorded = receipt.get('inputs')
    if not isinstance(recorded, dict):
        return 'validation inputs'
    for label in sorted(set(current) | set(recorded)):
        if label.startswith(SOURCE_LABELS):
            continue
        if current.get(label) != recorded.get(label):
            return label
    return None


def verify_uploaded_packet(spec_path: Path, receipt_path: Path) -> dict[str, Any]:
    """Verify the native runner's sealed upload matches a passed local validation."""
    spec_path = spec_path.resolve()
    receipt_path = receipt_path.resolve()
    try:
        receipt = read_json_input(receipt_path, 'verification', 'validation.json')
        spec = parse_spec(spec_path)
    except Refusal as refusal:
        return {'status': 'failed', 'error': {'step': refusal.step, 'input': refusal.input, 'reason': refusal.reason}}
    if receipt.get('status') != 'passed' or receipt.get('version') != 1:
        error = receipt.get('error') or {}
        return {'status': 'failed', 'error': {'step': error.get('step', 'verification'),
                                              'input': error.get('input', 'validation.json'),
                                              'reason': error.get('reason', 'validation did not pass')}}
    source_root = Path.cwd()
    stand_dir = source_root / 'tools/stand'
    try:
        revisions, manifest = validate_revisions_and_inputs(
            spec, stand_dir=stand_dir, source_root=source_root, require_offline=False)
    except Refusal as refusal:
        return {'status': 'failed', 'error': {'step': refusal.step, 'input': refusal.input, 'reason': refusal.reason}}
    expected = receipt.get('inputs')
    if not isinstance(expected, dict):
        return {'status': 'failed', 'error': {'step': 'verification', 'input': 'validation.json', 'reason': 'receipt has no input manifest'}}
    expected_worker = {key: value for key, value in expected.items() if not key.startswith('offline-deps/')}
    if manifest != expected_worker:
        changed = next((key for key in sorted(set(manifest) | set(expected_worker))
                        if manifest.get(key) != expected_worker.get(key)), 'uploaded inputs')
        return {'status': 'failed', 'error': {'step': 'verification', 'input': changed,
                                              'reason': 'uploaded stand inputs do not match the validated bytes'}}
    if receipt.get('scenario') != spec.scenario or receipt.get('runId') != spec.run_id or receipt.get('revisions') != revisions:
        return {'status': 'failed', 'error': {'step': 'verification', 'input': 'selected scenario or revisions',
                                              'reason': 'uploaded scenario or revisions differ from validation'}}
    payload = receipt.get('payload')
    if not isinstance(payload, list) or not payload:
        return {'status': 'failed', 'error': {'step': 'verification', 'input': 'payload', 'reason': 'receipt has no frozen payload'}}
    for item in payload:
        if not isinstance(item, dict) or not isinstance(item.get('path'), str) or not isinstance(item.get('sha256'), str):
            return {'status': 'failed', 'error': {'step': 'verification', 'input': 'payload', 'reason': 'invalid frozen payload entry'}}
        relative = safe_relative(item['path'], 'verification', 'payload path')
        path = spec.base / relative
        if not path.is_file() or sha256_file(path) != item['sha256']:
            return {'status': 'failed', 'error': {'step': 'verification', 'input': relative,
                                                  'reason': 'uploaded file does not match the validated bytes'}}
    if receipt.get('inputDigest') != manifest_digest(expected):
        return {'status': 'failed', 'error': {'step': 'verification', 'input': 'validation.json',
                                              'reason': 'receipt input digest does not match its input manifest'}}
    for archive_rel, label in ((NPM_CACHE_ARCHIVE_REL, 'offline-deps/npm-cache'),
                               (SNAPSHOT_CACHE_ARCHIVE_REL, 'offline-deps/snapshot-cache')):
        archive = spec.base / archive_rel
        recorded = expected.get(label)
        if recorded is None:
            if archive.exists():
                return {'status': 'failed', 'error': {'step': 'verification', 'input': archive_rel,
                                                      'reason': 'unexpected uploaded dependency archive'}}
            continue
        if not archive.is_file():
            return {'status': 'failed', 'error': {'step': 'verification', 'input': archive_rel,
                                                  'reason': 'uploaded dependency archive is missing'}}
        try:
            actual = archive_tree_digest(archive, label)
        except Refusal as refusal:
            return {'status': 'failed', 'error': {'step': refusal.step, 'input': archive_rel,
                                                  'reason': refusal.reason}}
        if actual != recorded:
            return {'status': 'failed', 'error': {'step': 'verification', 'input': archive_rel,
                                                  'reason': 'uploaded dependency archive does not match validated bytes'}}
    return {'status': 'passed', 'scenario': spec.scenario, 'runId': spec.run_id,
            'inputDigest': receipt['inputDigest']}


def refusal_line(receipt: dict[str, Any]) -> str:
    error = receipt.get('error') or {}
    return f"{error.get('step', 'loader')}: {error.get('input', 'stand input')}: {error.get('reason', 'validation failed')}"
