#!/usr/bin/env python3
"""Create a disposable stand Pi profile; see README.md for the isolation contract."""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import uuid
from datetime import datetime, timezone

try:
    from .revisions import stereo_revision
except ImportError:
    from revisions import stereo_revision

PI_VERSION = '1.8.0'
PIERDR_REVISION = '4a246dc69fe9f513b5040c19a276a61d23d7c4ed'
PACKAGES = ('pi-stereo-view', 'pi-agent-paste', 'pi-agent-ask')


def run(args: list[str], *, env: dict[str, str], cwd: Path | None = None) -> None:
    subprocess.run(args, cwd=cwd, env=env, check=True, timeout=600)


def archive(checkout: Path, revision: str, destination: Path, env: dict[str, str], path: str | None = None) -> None:
    args = ['git', '--no-replace-objects', '-C', str(checkout), 'archive', '--format=tar', revision]
    if path:
        args.append(path)
    with tempfile.TemporaryFile(dir=destination) as stream:
        subprocess.run(args, stdout=stream, env=env, check=True, timeout=60)
        stream.seek(0)
        with tarfile.open(fileobj=stream) as tar:
            tar.extractall(destination, filter='data')


CORE_COMMANDS = ('hc', 'hc.exe', 'hc.cmd', 'hc.bat', 'herdr-core', 'herdr-core.exe')


def without_core_folders(path: str) -> str:
    """Drop PATH folders that hold an installed Core command, such as the user's hc."""
    kept = []
    for folder in path.split(os.pathsep):
        if folder and any(os.path.lexists(os.path.join(folder, name)) for name in CORE_COMMANDS):
            continue
        kept.append(folder)
    return os.pathsep.join(kept)


def clean_environment(root: Path) -> dict[str, str]:
    # No inherited credentials, profile, npm configuration, or Node options.
    env = {key: os.environ[key] for key in ('SystemRoot', 'WINDIR', 'COMSPEC', 'PATHEXT') if key in os.environ}
    # Nothing the installer runs may reach or start the user's Core: Pierdr's installer calls `hc ls` through
    # HC_BIN or PATH, and an implicit start would put a Core on the default pipe. It gets this run's session
    # and an HC_BIN that is not a program, so the call fails and the installer carries on.
    env['PATH'] = without_core_folders(os.environ.get('PATH', ''))
    env.update(HC_SESSION=root.parent.name, HC_BIN=str(root / 'no-core' / 'hc'))
    env.update(HOME=str(root / 'home'), USERPROFILE=str(root / 'home'),
               APPDATA=str(root / 'appdata'), LOCALAPPDATA=str(root / 'localappdata'),
               TMPDIR=str(root / 'tmp'), TEMP=str(root / 'tmp'), TMP=str(root / 'tmp'),
               PI_CODING_AGENT_DIR=str(root / 'agent'), PI_OFFLINE='1',
               GIT_CONFIG_COUNT='1', GIT_CONFIG_KEY_0='core.autocrlf', GIT_CONFIG_VALUE_0='false',
               npm_config_userconfig=str(root / 'user.npmrc'), npm_config_globalconfig=str(root / 'global.npmrc'),
               npm_config_cache=str(root / 'npm-cache'), npm_config_audit='false', npm_config_fund='false')
    offline_key = 'HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS' if os.name == 'nt' else 'HERDR_STAND_OFFLINE_NPM_CACHE'
    offline_cache = os.environ.get(offline_key)
    if os.environ.get('HERDR_STAND_OFFLINE_REQUIRED') == '1':
        # The validation gate requires an explicit offline cache on both platforms.
        # Refuse before npm starts if the Windows transport or cache path is absent.
        if not offline_cache:
            raise RuntimeError(f'{offline_key} is required for offline dependency loading')
        if not Path(offline_cache).is_dir():
            raise RuntimeError(f'{offline_key} directory is missing: {offline_cache}')
    if offline_cache:
        # The stand validation gate supplies a pre-populated dependency cache. Offline npm never fetches:
        # a missing package fails the loader before any network request.
        env.update(npm_config_cache=offline_cache, npm_config_offline='true', npm_config_prefer_offline='true',
                   npm_config_update_notifier='false', npm_config_audit='false', npm_config_fund='false',
                   npm_config_registry='http://127.0.0.1:9')
    return env


def make_session(root: Path, stereo: Path, runtime: Path, env: dict[str, str], size: str) -> dict[str, str]:
    session_id = str(uuid.uuid4())
    timestamp = datetime.now(timezone.utc).isoformat(timespec='milliseconds').replace('+00:00', 'Z')
    cwd = str((root / 'home' if os.name == 'nt' else root.parent / 'home') / 'Workbench')
    session = root / 'synthetic-session.jsonl'
    records = [
        {'type': 'session', 'version': 3, 'id': session_id, 'timestamp': timestamp, 'cwd': cwd},
        {'type': 'message', 'id': '00000001', 'parentId': None, 'timestamp': timestamp,
         'message': {'role': 'user', 'content': [{'type': 'text', 'text': 'This is a synthetic stand session.'}], 'timestamp': 0}},
        {'type': 'message', 'id': '00000002', 'parentId': '00000001', 'timestamp': timestamp,
         'message': {'role': 'assistant', 'content': [{'type': 'text', 'text': 'Saved history marker'}],
                     'api': 'openai-completions', 'provider': 'stand', 'model': 'stand',
                     'usage': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0,
                               'totalTokens': 0, 'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0, 'total': 0}},
                     'stopReason': 'stop', 'timestamp': 0}},
        {'type': 'session_info', 'id': '00000003', 'parentId': '00000002', 'timestamp': timestamp, 'name': 'Stand smoke'},
    ]
    if size != 'short':
        # Run the pinned generator under Pi's runtime so Node resolves its Pi dependency.
        # The cached Linux runtime is read-only. The legacy Windows installer owns its runtime
        # and cannot assume symlink privileges, so keep its generator inside that runtime.
        with tempfile.TemporaryDirectory(dir=runtime if os.name == 'nt' else root) as temporary:
            generator = Path(temporary)
            if os.name != 'nt':
                (generator / 'node_modules').symlink_to(runtime / 'node_modules', target_is_directory=True)
            (generator / 'scripts').mkdir()
            (generator / 'test/fixtures').mkdir(parents=True)
            shutil.copy(stereo / 'scripts/generate-session.ts', generator / 'scripts')
            shutil.copy(stereo / 'test/fixtures/big-session.ts', generator / 'test/fixtures')
            output = subprocess.check_output(['node', '--experimental-strip-types', str(generator / 'scripts/generate-session.ts'),
                                              size, str(root / 'generated'), cwd], env=env, text=True, timeout=600)
        generated = json.loads(output)
        source = Path(generated['file'])
        with source.open(encoding='utf-8') as stream:
            header = json.loads(next(stream))
            last = header
            for line in stream:
                last = json.loads(line)
        session_id = header['id']
        records[1]['parentId'] = last.get('id')
        shutil.move(str(source), session)
        with session.open('a', encoding='utf-8') as stream:
            stream.write(''.join(json.dumps(record) + '\n' for record in records[1:]))
    else:
        session.write_text(''.join(json.dumps(record) + '\n' for record in records), encoding='utf-8')
    return {'id': session_id, 'path': str(session), 'markerId': '00000002'}


def fetch_checkout(bundle: Path, revision: str, checkout: Path, env: dict[str, str]) -> None:
    checkout.mkdir(parents=True)
    run(['git', 'init', '--quiet', str(checkout)], env=env)
    # Bundles contain only the pinned commit and tree, not its history.
    (checkout / '.git/shallow').write_text(revision + '\n', encoding='ascii')
    run(['git', '-C', str(checkout), 'fetch', '--quiet', str(bundle), 'refs/heads/snapshot'], env=env)


def create(root: Path, app_source: Path, app_revision: str, bundles: Path, session_size: str, revision: str | None = None) -> None:
    revision = stereo_revision(revision)
    if not root.is_absolute() or root.name != 'profile' or not re.fullmatch(r'run-[a-z0-9][a-z0-9-]{5,31}', root.parent.name):
        raise ValueError('Profile must be an absolute run-<id>/profile path')
    if not re.fullmatch(r'[0-9a-f]{40}', app_revision):
        raise ValueError('App revision must be a full lowercase Git SHA')
    if root.exists():
        raise FileExistsError(root)
    started = time.monotonic()
    bundled_stereo = (bundles / 'stereo-revision.txt').read_text(encoding='ascii').strip()
    if bundled_stereo != revision:
        raise ValueError('Stereo source bundle does not match the selected revision')
    source_revision = (app_source / 'app-revision.txt').read_text(encoding='ascii').strip()
    if source_revision != app_revision:
        raise ValueError('App source commit does not match the App artifact')
    root.mkdir(mode=0o700)  # Existing or partially created profiles are never reused.
    for name in ('home', 'agent', 'appdata', 'localappdata', 'tmp'):
        (root / name).mkdir(mode=0o700)
    (root / 'user.npmrc').write_text('', encoding='utf-8')
    (root / 'global.npmrc').write_text('', encoding='utf-8')
    env = clean_environment(root)
    snapshots = root.parent / 'snapshots'
    work = snapshots / 'installer'
    (work / 'source').mkdir(parents=True)
    (work / 'orchestration').mkdir()
    env['npm_config_cache'] = str(work / 'npm-cache')
    runtime = snapshots / 'pi' / PI_VERSION
    npm = 'npm.cmd' if os.name == 'nt' else 'npm'
    run([npm, 'install', '--prefix', str(runtime), '--ignore-scripts', '--no-audit', '--no-fund',
         f'@earendil-works/pi-coding-agent@{PI_VERSION}'], env=env, cwd=root)
    pi_package = runtime / 'node_modules/@earendil-works/pi-coding-agent/package.json'
    if json.loads(pi_package.read_text(encoding='utf-8'))['version'] != PI_VERSION:
        raise ValueError('Installed Pi version differs from the pin')
    pierdr = work / 'checkouts/pierdr'
    fetch_checkout(bundles / 'pierdr.bundle', PIERDR_REVISION, pierdr, env)
    archive(pierdr, PIERDR_REVISION, work / 'source', env)
    pin_file = work / 'source/scripts/curated-packages.json'
    pins = json.loads(pin_file.read_text(encoding='utf-8'))
    pierdr_stereo_revision = pins['pi-stereo-view']['revision']
    pins['pi-stereo-view']['revision'] = revision
    pin_file.write_text(json.dumps(pins, indent=2) + '\n', encoding='utf-8')
    sources = work / 'checkouts/packages'
    for name in PACKAGES:
        fetch_checkout(bundles / f'{name}.bundle', pins[name]['revision'], sources / name, env)
    installer = work / 'source/scripts/install.py'
    run([sys.executable, str(installer), '--pi-only', '--root', str(work / 'pierdr'), '--sources', str(sources)], env=env, cwd=root)
    install_receipt = json.loads((work / 'pierdr/install-receipt.json').read_text(encoding='utf-8'))
    if set(pins) != set(PACKAGES) or any(install_receipt['packages'][name]['revision'] != pins[name]['revision'] for name in PACKAGES):
        raise ValueError('Curated package receipt does not match the pinned installer')
    registrations = []
    curated = {}
    for name in PACKAGES:
        destination = snapshots / 'ext' / name / pins[name]['revision']
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(root / 'agent/pierdr-packages' / name), destination)
        registrations.append(str(destination))
        manifest = json.loads((destination / 'package.json').read_text(encoding='utf-8'))
        curated[name] = {'revision': pins[name]['revision'], 'version': manifest.get('version')}
    stereo = snapshots / 'ext' / 'pi-stereo-view' / revision / 'revisions' / revision
    paste_revision = pins['pi-agent-paste']['revision']
    paste = snapshots / 'ext' / 'pi-agent-paste' / paste_revision / 'revisions' / paste_revision
    app_mods = snapshots / 'app-mods'
    app_mods.mkdir()
    run(['node', str(stereo / 'scripts/install-herdr-mod.mjs'), str(app_mods), '--paste', str(paste)], env=env, cwd=root)
    settings = {'packages': registrations, 'defaultProvider': 'stand', 'defaultModel': 'stand-model', 'defaultThinkingLevel': 'off'}
    (root / 'agent/settings.json').write_text(json.dumps(settings, indent=2) + '\n', encoding='utf-8')
    target_revisions = root / 'agent/pierdr-target-revisions'
    target_snapshot = snapshots / 'ext' / 'pierdr-target' / PIERDR_REVISION
    target_snapshot.parent.mkdir(parents=True, exist_ok=True)
    shutil.move(str(target_revisions), target_snapshot)
    target_entry = root / 'agent/extensions/pierdr-target/index.ts'
    target_code = target_entry.read_text(encoding='utf-8')
    target_entry.write_text(target_code.replace('../../pierdr-target-revisions/', target_snapshot.as_uri() + '/'), encoding='utf-8')
    with tarfile.open(app_source / 'app-orchestration.tar') as source_archive:
        source_archive.extractall(work / 'orchestration', filter='data')
    revision_dir = snapshots / 'ext' / 'herdr-orchestration' / app_revision
    revision_dir.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(work / 'orchestration/integrations/orchestration', revision_dir)
    entry = root / 'agent/extensions/herdr-orchestration'
    entry.mkdir(parents=True)
    (entry / 'index.ts').write_text(f'export {{ default }} from {json.dumps((revision_dir / "index.ts").as_uri())};\n', encoding='utf-8')
    (entry / '.herdr-managed.json').write_text(json.dumps({'owner': 'herdr-app', 'files': ['index.ts']}), encoding='utf-8')
    receipt = {'version': 1, 'installSeconds': time.monotonic() - started, 'piVersion': PI_VERSION, 'pierdrRevision': PIERDR_REVISION,
               'orchestrationRevision': app_revision, 'curated': curated,
               'stereoOverride': {'pierdrRevision': pierdr_stereo_revision, 'effectiveRevision': revision},
               'session': make_session(root, stereo, runtime, env, session_size), 'agentDir': str(root / 'agent'),
               'piEntrypoint': str(runtime / 'node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js')}
    (root / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(receipt))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('root', 'app-source', 'bundles'):
        parser.add_argument('--' + arg, type=Path, required=True)
    parser.add_argument('--app-revision', required=True)
    parser.add_argument('--session-size', choices=('short', 'small', 'large', 'huge'), default='short')
    parser.add_argument('--stereo-revision', help='Full SHA; defaults to STAND_STEREO_REVISION or the built-in pin')
    args = parser.parse_args()
    create(args.root, args.app_source.resolve(), args.app_revision, args.bundles.resolve(), args.session_size, args.stereo_revision)


if __name__ == '__main__':
    main()
