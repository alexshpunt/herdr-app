#!/usr/bin/env python3
"""Fill leased Pi snapshots and assemble Windows and WSL stand profiles."""
from __future__ import annotations

import argparse
import base64
import json
import os
from pathlib import Path, PureWindowsPath
from typing import Any
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

sys.dont_write_bytecode = True
from create import archive, clean_environment, fetch_checkout, make_session  # pyright: ignore[reportImplicitRelativeImport]

HERE = Path(__file__).resolve()
PACKAGES = {'pi-stereo-view', 'pi-agent-paste', 'pi-agent-ask'}


def command(args: list[str], *, cwd: Path | None = None, env: dict[str, str] | None = None) -> None:
    subprocess.run(args, check=True, cwd=cwd, env=env)


def windows_path(path: Path) -> str:
    return subprocess.check_output(['wslpath', '-w', str(path)], text=True).strip()


def powershell_env_prefix() -> str:
    """Transport the offline dependency contract explicitly to Windows children."""
    keys = ('HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS', 'HERDR_STAND_OFFLINE_NPM_CACHE',
            'HERDR_STAND_OFFLINE_REQUIRED', 'PI_OFFLINE', 'npm_config_offline',
            'npm_config_prefer_offline')
    prefix = []
    for key in keys:
        value = os.environ.get(key)
        if value is not None:
            prefix.append(f"$env:{key} = '{value.replace(chr(39), chr(39) * 2)}'; ")
    return ''.join(prefix)


def install(kind: str, version: str, source: Path | None, output: Path) -> None:
    output.mkdir(parents=True, exist_ok=True)
    npm = 'npm.cmd' if os.name == 'nt' else 'npm'
    env = clean_environment(output.parent / 'environment')
    for key in ('HOME', 'APPDATA', 'LOCALAPPDATA', 'TMPDIR'):
        Path(env[key]).mkdir(parents=True, exist_ok=True)
    env['TEMP'] = env['TMP'] = env['TMPDIR']
    if kind == 'pi':
        command([npm, 'install', '--prefix', str(output), '--ignore-scripts',
                 '--no-audit', '--no-fund', f'@earendil-works/pi-coding-agent@{version}'], env=env)
    else:
        assert source is not None
        shutil.copytree(source, output, dirs_exist_ok=True)
        manifest = json.loads((output / 'package.json').read_text(encoding='utf-8'))
        gui = output / 'gui-dependencies'
        has_gui = gui.exists()
        has_runtime = any(manifest.get(key) for key in ('dependencies', 'optionalDependencies'))
        if has_gui and has_runtime:
            raise ValueError(f'{manifest["name"]} cannot combine root and GUI dependency graphs')
        if has_gui:
            if not gui.is_dir() or not (gui / 'package.json').is_file() or not (gui / 'package-lock.json').is_file():
                raise ValueError(f'{manifest["name"]} has an incomplete GUI dependency graph')
            with tempfile.TemporaryDirectory(dir=output.parent, prefix='gui-dependencies-') as directory:
                workspace = Path(directory)
                shutil.copy2(gui / 'package.json', workspace / 'package.json')
                shutil.copy2(gui / 'package-lock.json', workspace / 'package-lock.json')
                command([npm, 'ci', '--global=false', '--omit=dev', '--omit=peer', '--include=optional',
                         '--ignore-scripts', '--no-bin-links', '--no-audit', '--no-fund'], cwd=workspace, env=env)
                if (workspace / 'node_modules').exists():
                    (workspace / 'node_modules').rename(output / 'node_modules')
        elif has_runtime:
            command([npm, 'ci', '--global=false', '--omit=dev', '--omit=peer', '--include=optional',
                     '--ignore-scripts', '--no-bin-links', '--no-audit', '--no-fund'], cwd=output, env=env)


def windows_install(kind: str, version: str, source: Path | None, destination: Path) -> None:
    # Windows npm cannot use a UNC working directory. Install on the job's Windows scratch volume,
    # then copy the relocatable tree into the cache fill. No generated registration points to scratch.
    with tempfile.TemporaryDirectory(dir=os.environ['PI_NATIVE_WINDOWS_TMP'], prefix='pi-fill-') as temp:
        work = Path(temp)
        script = windows_path(HERE)
        args = ['py', '-3', script, '_install', kind, version, windows_path(work / 'output')]
        if source is not None:
            shutil.copytree(source, work / 'source')
            args.append(windows_path(work / 'source'))
        quoted = ' '.join("'" + arg.replace("'", "''") + "'" for arg in args[1:])
        ps = f"{powershell_env_prefix()}& {args[0]} {quoted}; exit $LASTEXITCODE"
        encoded = base64.b64encode(ps.encode('utf-16le')).decode('ascii')
        command(['/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe',
                 '-NoProfile', '-NonInteractive', '-EncodedCommand', encoded])
        shutil.copytree(work / 'output', destination)


def extract_bundle(bundle: Path, revision: str, dest: Path, subdir: str | None = None) -> None:
    with tempfile.TemporaryDirectory() as temp:
        checkout = Path(temp) / 'checkout'
        env = os.environ.copy()
        fetch_checkout(bundle, revision, checkout, env)
        archive(checkout, revision, dest, env, subdir)


def fill(kind: str, name: str, revision: str, bundles: Path) -> None:
    output = Path(os.environ['PI_SNAPSHOT_FILL_DIR'])
    if kind == 'pi':
        install('pi', revision, None, output / 'linux')
        windows_install('pi', revision, None, output / 'windows')
        return
    with tempfile.TemporaryDirectory() as temp:
        source = Path(temp) / 'source'
        source.mkdir()
        if name == 'herdr-orchestration':
            with tarfile.open(bundles / 'app-orchestration.tar') as tar:
                tar.extractall(source, filter='data')
            source = source / 'integrations/orchestration'
        elif name == 'pierdr-target':
            extract_bundle(bundles / 'pierdr.bundle', revision, source, 'extensions/pierdr-target')
            source = source / 'extensions/pierdr-target'
        else:
            extract_bundle(bundles / f'{name}.bundle', revision, source)
        if name in PACKAGES:
            install('ext', revision, source, output / 'linux')
            windows_install('ext', revision, source, output / 'windows')
        else:
            for platform in ('linux', 'windows'):
                shutil.copytree(source, output / platform)


def cache(cache_tool: Path, kind: str, name: str, revision: str, bundles: Path) -> Path:
    # The commit identifies both GUI manifest and lockfile. Version the Stereo
    # fill layout so old entries without its GUI graph cannot be reused.
    key = revision if kind == 'pi' else f'{name}/{revision}'
    if name == 'pi-stereo-view':
        key = f'{name}-gui-v2/{revision}'
    result = subprocess.check_output([sys.executable, str(cache_tool), kind, key, '--',
                                      sys.executable, str(HERE), '_fill', kind, name, revision, str(bundles)], text=True)
    return Path(result.strip()).resolve()


def assemble(root: Path, platform: str, runtime: Path, extensions: dict[str, Path], snapshot: dict[str, Any], app_revision: str, session_size: str = 'short') -> None:
    root.mkdir(parents=True, exist_ok=False)
    for folder in ('home', 'agent', 'appdata', 'localappdata', 'tmp'):
        (root / folder).mkdir()
    def path(p: Path) -> str:
        return windows_path(p) if platform == 'windows' else str(p)
    def uri(p: Path) -> str:
        return PureWindowsPath(path(p)).as_uri() if platform == 'windows' else p.as_uri()
    agent = root / 'agent'
    settings = {'packages': [path(agent / 'pierdr-packages' / name) for name in sorted(PACKAGES)],
                'defaultProvider': 'stand', 'defaultModel': 'stand-model', 'defaultThinkingLevel': 'off'}
    (agent / 'settings.json').write_text(json.dumps(settings, indent=2) + '\n', encoding='utf-8')
    entry = agent / 'extensions' / 'herdr-orchestration'
    entry.mkdir(parents=True)
    (entry / 'index.ts').write_text(f'export {{ default }} from {json.dumps(uri(extensions["herdr-orchestration"] / platform / "index.ts"))};\n', encoding='utf-8')
    orchestration = agent / 'extensions' / 'herdr-orchestration'
    (orchestration / '.herdr-managed.json').write_text(json.dumps({'owner': 'herdr-app', 'files': ['index.ts']}), encoding='utf-8')
    session = make_session(root, extensions['pi-stereo-view'] / 'linux', runtime / 'linux',
                           clean_environment(root), session_size)
    session_file = root / 'synthetic-session.jsonl'
    if platform == 'windows':
        records = [json.loads(line) for line in session_file.read_text(encoding='utf-8').splitlines()]
        records[0]['cwd'] = path(root / 'home' / 'Workbench')
        session_file.write_text(''.join(json.dumps(record) + '\n' for record in records), encoding='utf-8')
    session['path'] = path(session_file)
    curated = {name: {'revision': snapshot['extensions'][name], 'version': json.loads((extensions[name] / platform / 'package.json').read_text()).get('version')} for name in PACKAGES}
    receipt = {'version': 1, 'piVersion': snapshot['piVersion'], 'pierdrRevision': snapshot['pierdrRevision'],
               'orchestrationRevision': app_revision, 'curated': curated, 'session': session,
               'stereoOverride': {'pierdrRevision': snapshot['pierdrStereoRevision'],
                                  'effectiveRevision': snapshot['extensions']['pi-stereo-view']},
               'agentDir': path(agent), 'piBinDir': path(runtime / platform / 'node_modules/.bin'),
               'piEntrypoint': path(runtime / platform / 'node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js')}
    (root / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n', encoding='utf-8')


def installer_environment(root: Path, bin_dir: Path, pi_name: str) -> dict[str, str]:
    env = clean_environment(root)
    env['PATH'] = str(bin_dir) + os.pathsep + env.get('PATH', '')
    env['PI_BIN'] = str(bin_dir / pi_name)
    return env


def effective_curated_pins(pins: dict[str, dict[str, str]], revisions: dict[str, str]) -> dict[str, dict[str, str]]:
    if set(pins) != PACKAGES or set(revisions) != PACKAGES:
        raise ValueError('Pierdr curated packages do not match the stand snapshot')
    return {name: {**pin, 'revision': revisions[name]} for name, pin in pins.items()}


def install_pierdr(root: Path, bundles: Path, snapshot: dict[str, Any], bin_dir: Path) -> None:
    """Run the selected Pierdr installer against this platform's disposable profile."""
    pi_name = 'pi.cmd' if os.name == 'nt' else 'pi'
    if not (bin_dir / pi_name).is_file():
        raise FileNotFoundError(f'Selected Pi executable is missing: {bin_dir / pi_name}')
    env = installer_environment(root, bin_dir, pi_name)
    with tempfile.TemporaryDirectory(prefix='pierdr-source-', dir=root / 'tmp') as temporary:
        work = Path(temporary)
        checkout = work / 'pierdr-checkout'
        fetch_checkout(bundles / 'pierdr.bundle', snapshot['pierdrRevision'], checkout, env)
        source = work / 'pierdr'
        source.mkdir()
        archive(checkout, snapshot['pierdrRevision'], source, env)
        pin_file = source / 'scripts/curated-packages.json'
        pins = effective_curated_pins(json.loads(pin_file.read_text(encoding='utf-8')), snapshot['extensions'])
        for name, revision in snapshot['extensions'].items():
            fetch_checkout(bundles / f'{name}.bundle', revision, work / 'packages' / name, env)
        pin_file.write_text(json.dumps(pins, indent=2) + '\n', encoding='utf-8')
        command([sys.executable, str(source / 'scripts/install.py'), '--pi-only',
                 '--root', str(root / 'pierdr'), '--sources', str(work / 'packages')], cwd=root, env=env)
        receipt = json.loads((root / 'pierdr/install-receipt.json').read_text(encoding='utf-8'))
        for name, revision in snapshot['extensions'].items():
            if receipt['packages'][name]['revision'] != revision:
                raise ValueError(f'Pierdr installed an unexpected revision for {name}')


def windows_pierdr(root: Path, bundles: Path, snapshot: dict[str, Any], bin_dir: Path) -> None:
    snapshot_file = root / 'installer-snapshot.json'
    snapshot_file.write_text(json.dumps(snapshot), encoding='utf-8')
    args = ['-3', windows_path(HERE), '_pierdr', windows_path(root), windows_path(bundles),
            windows_path(snapshot_file), windows_path(bin_dir)]
    quoted = ' '.join("'" + arg.replace("'", "''") + "'" for arg in args)
    ps = (f"{powershell_env_prefix()}Set-Location -LiteralPath "
          f"'{windows_path(root).replace(chr(39), chr(39) * 2)}'; & py {quoted}; exit $LASTEXITCODE")
    encoded = base64.b64encode(ps.encode('utf-16le')).decode('ascii')
    command(['/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe',
             '-NoProfile', '-NonInteractive', '-EncodedCommand', encoded])
    snapshot_file.unlink()


def stage_app_mods(mods: Path, stereo: Path, paste: Path) -> None:
    mods.mkdir(parents=True)
    command(['node', str(stereo / 'scripts/install-herdr-mod.mjs'), str(mods), '--paste', str(paste)])
    shutil.copytree(paste / 'herdr/mods/paste-composer', mods / 'mods/paste-composer')


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='operation', required=True)
    create = sub.add_parser('create')
    for name in ('bundles', 'cache-tool', 'windows-root', 'linux-root'):
        create.add_argument('--' + name, type=Path, required=True)
    create.add_argument('--app-revision', required=True)
    create.add_argument('--snapshot', type=Path, help='Override the snapshot.json bundled with the sources')
    create.add_argument('--session-size', default='short', choices=('short', 'small', 'large', 'huge'))
    create.add_argument('--timing-file', type=Path)
    create.add_argument('--skip-stereo-broker', action='store_true', help='Do not check the GUI v2 broker for release smoke')
    f = sub.add_parser('_fill')
    for name in ('kind', 'name', 'revision', 'bundles'):
        f.add_argument(name)
    i = sub.add_parser('_install')
    for name in ('kind', 'version', 'output'):
        i.add_argument(name)
    i.add_argument('source', nargs='?')
    p = sub.add_parser('_pierdr')
    for name in ('root', 'bundles', 'snapshot', 'bin_dir'):
        p.add_argument(name, type=Path)
    args = parser.parse_args()
    if args.operation == '_pierdr':
        install_pierdr(args.root, args.bundles, json.loads(args.snapshot.read_text(encoding='utf-8')), args.bin_dir)
        return
    if args.operation == '_install':
        install(args.kind, args.version, Path(args.source) if args.source else None, Path(args.output))
        return
    if args.operation == '_fill':
        fill(args.kind, args.name, args.revision, Path(args.bundles))
        return
    started = time.monotonic()
    bundles = args.bundles.resolve()
    snapshot_path = args.snapshot if args.snapshot else bundles / 'snapshot.json'
    snapshot = json.loads(snapshot_path.read_text(encoding='utf-8'))
    stereo_revision = os.environ.get('STAND_STEREO_REVISION')
    if stereo_revision is not None:
        if not re.fullmatch(r'[0-9a-f]{40}', stereo_revision):
            raise ValueError('STAND_STEREO_REVISION must be a full lowercase commit ID')
        prepared = json.loads((bundles / 'snapshot.json').read_text(encoding='utf-8'))
        if snapshot['extensions']['pi-stereo-view'] != stereo_revision or prepared['extensions']['pi-stereo-view'] != stereo_revision:
            raise ValueError('STAND_STEREO_REVISION does not match the prepared Stereo bundle')
    if set(snapshot['extensions']) != PACKAGES:
        raise ValueError('Snapshot must list the three curated packages')
    for revision in [args.app_revision, snapshot['pierdrRevision'], *snapshot['extensions'].values()]:
        if not re.fullmatch(r'[0-9a-f]{40}', revision):
            raise ValueError('Revisions must be full lowercase commit IDs')
    if not re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', snapshot['piVersion']):
        raise ValueError('Pi version must be an exact version')
    if (bundles / 'app-revision.txt').read_text().strip() != args.app_revision:
        raise ValueError('Orchestration source does not match App commit')
    with tempfile.TemporaryDirectory() as temp:
        pin_source = Path(temp)
        extract_bundle(bundles / 'pierdr.bundle', snapshot['pierdrRevision'], pin_source, 'scripts/curated-packages.json')
        pins = json.loads((pin_source / 'scripts/curated-packages.json').read_text(encoding='utf-8'))
        snapshot['pierdrStereoRevision'] = pins['pi-stereo-view']['revision']
    cache_started = time.monotonic()
    runtime = cache(args.cache_tool, 'pi', 'pi', snapshot['piVersion'], bundles)
    revisions = {**snapshot['extensions'], 'pierdr-target': snapshot['pierdrRevision'], 'herdr-orchestration': args.app_revision}
    extensions = {name: cache(args.cache_tool, 'ext', name, revision, bundles) for name, revision in revisions.items()}
    cache_seconds = time.monotonic() - cache_started
    if not args.skip_stereo_broker:
        command(['node', str(HERE.parent / 'check-stereo-broker.mjs'),
                 str(extensions['pi-stereo-view'] / 'linux'),
                 str(runtime / 'linux/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js')])
    args.linux_root = args.linux_root.resolve()
    args.windows_root = args.windows_root.resolve()
    assemble(args.linux_root, 'linux', runtime, extensions, snapshot, args.app_revision, args.session_size)
    install_pierdr(args.linux_root, bundles, snapshot, runtime / 'linux/node_modules/.bin')
    assemble(args.windows_root, 'windows', runtime, extensions, snapshot, args.app_revision, args.session_size)
    windows_pierdr(args.windows_root, bundles, snapshot, runtime / 'windows/node_modules/.bin')
    stage_app_mods(args.windows_root.parent / 'snapshots/app-mods',
                   extensions['pi-stereo-view'] / 'linux', extensions['pi-agent-paste'] / 'linux')
    if args.timing_file:
        args.timing_file.write_text(json.dumps({'cacheSeconds': cache_seconds}), encoding='utf-8')
    print(json.dumps({'windows': str(args.windows_root / 'receipt.json'), 'linux': str(args.linux_root / 'receipt.json'), 'seconds': time.monotonic() - started}))


if __name__ == '__main__':
    main()
