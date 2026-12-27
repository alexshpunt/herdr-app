#!/usr/bin/env python3
"""Check a pinned App/Core pair on the stand and optionally promote their masters."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import tarfile
from urllib.parse import quote
from urllib.request import urlopen
import zipfile

APP = 'alexshpunt/herdr-app'
CORE = 'alexshpunt/circus-herdr-core'
# Manifests of the Core keep the first name of its repository: older installed cores accept no other.
FORMER_NAMES = {CORE: 'alexshpunt/herdr-core'}
PLUGINS = 'alexshpunt/herdr-app-plugins'
ROOT = Path(__file__).resolve().parents[2]
HOME = Path.home()
RUNNER = Path(os.environ.get('HERDR_NATIVE_RUNNER', HOME / 'dev/native-runner/scripts'))
SHA = re.compile(r'^[0-9a-f]{40}$')
DEFECT = re.compile(r'^LPT-[0-9]+$')
# Machine-wide, outside any worktree: every agent on this laptop shares one ledger.
LEDGER = HOME / '.local/state/herdr-release-check/runs.jsonl'
CHECK = 'smoke'


def run(*command, cwd=None):
    p = subprocess.run([str(x) for x in command], cwd=cwd, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if p.returncode:
        raise RuntimeError(f'{command[0]} failed: {p.stderr.strip() or p.stdout.strip()}')
    return p.stdout.strip()


def gh(endpoint):
    return json.loads(run('gh', 'api', endpoint))


def commit(repo, ref):
    value = gh(f'repos/{repo}/commits/{ref}').get('sha', '')
    if not SHA.fullmatch(value):
        raise RuntimeError(f'{repo}: invalid commit for {ref}')
    return value


def ancestor(repo, old, new):
    if old == new:
        return True
    data = gh(f'repos/{repo}/compare/{old}...{new}')
    return data.get('status') == 'ahead'


def check_ci(repo, sha, accepted=None):
    if accepted is None:
        # A fresh selection is gated by the latest matching push run.
        data = gh(f'repos/{repo}/actions/workflows/ci.yml/runs?head_sha={sha}&per_page=100')
        runs = [r for r in data.get('workflow_runs', []) if r.get('head_sha') == sha and r.get('event') == 'push']
        if not runs:
            raise RuntimeError(f'{repo}: no push CI run for {sha}')
        selected = max(runs, key=lambda r: r['id'])
    else:
        if not isinstance(accepted, dict) or type(accepted.get('id')) is not int or accepted['id'] <= 0:
            raise RuntimeError(f'{repo}: invalid accepted CI run')
        selected = gh(f'repos/{repo}/actions/runs/{accepted["id"]}')
        workflow = gh(f'repos/{repo}/actions/workflows/ci.yml')
        if (selected.get('id') != accepted['id'] or selected.get('head_sha') != sha
                or selected.get('event') != 'push' or selected.get('workflow_id') != workflow.get('id')
                or workflow.get('id') is None or selected.get('html_url') != accepted.get('url')):
            raise RuntimeError(f'{repo}: accepted CI run does not match candidate or workflow')
    if selected.get('status') != 'completed' or selected.get('conclusion') != 'success':
        raise RuntimeError(f"{repo}: CI {selected.get('status')}/{selected.get('conclusion')} ({selected.get('html_url')})")
    return {'id': selected['id'], 'url': selected.get('html_url')}


def download(url):
    with urlopen(url, timeout=120) as response:
        return response.read()


def published_release(repo, targets):
    release = gh(f'repos/{repo}/releases/latest')
    tag = release.get('tag_name')
    if not isinstance(tag, str) or not tag or release.get('draft') or release.get('prerelease'):
        raise RuntimeError(f'{repo}: invalid latest published release')
    assets = {asset['name']: asset for asset in release.get('assets', []) if asset.get('state') == 'uploaded'}
    manifest_asset = assets.get('manifest.json')
    if not manifest_asset:
        raise RuntimeError(f'{repo}: release {tag} has no manifest')
    raw = download(manifest_asset['browser_download_url'])
    digest = manifest_asset.get('digest')
    if digest and digest != 'sha256:' + hashlib.sha256(raw).hexdigest():
        raise RuntimeError(f'{repo}: release manifest hash mismatch')
    manifest = json.loads(raw)
    hashes, urls = {}, {}
    for target in targets:
        item = manifest.get('targets', {}).get(target, {})
        url, digest = item.get('url', ''), item.get('sha256', '')
        if repo in FORMER_NAMES:
            url = url.replace(f'https://github.com/{FORMER_NAMES[repo]}/', f'https://github.com/{repo}/', 1)
        asset = next((a for a in assets.values() if a.get('browser_download_url') == url), None)
        if not asset or not re.fullmatch(r'[0-9a-f]{64}', digest):
            raise RuntimeError(f'{repo}: invalid {target} release asset')
        if asset.get('digest') and asset['digest'] != 'sha256:' + digest:
            raise RuntimeError(f'{repo}: {target} release hash disagrees with asset')
        hashes[target], urls[target] = digest, url
    version = manifest.get('version')
    if not isinstance(version, str) or not version:
        raise RuntimeError(f'{repo}: release version is missing')
    return {'sha': commit(repo, quote(tag, safe='')), 'source': {
        'kind': 'release', 'tag': tag, 'version': version, 'hashes': hashes}, 'urls': urls}


def resolve_pair(app, core, receipt=None):
    pair = {}
    for name, repo, ref, targets in [('app', APP, app, ('windows-x86_64',)),
                                      ('core', CORE, core, ('windows-x86_64', 'linux-x86_64'))]:
        if ref is None:
            pair[name] = published_release(repo, targets)
            continue
        if not SHA.fullmatch(ref):
            raise RuntimeError(f'{repo}: candidate must be a full lowercase SHA')
        sha = commit(repo, ref)
        if sha != ref:
            raise RuntimeError(f'{repo}: resolved candidate differs from requested SHA')
        develop = commit(repo, 'develop')
        master = commit(repo, 'master')
        if not ancestor(repo, sha, develop):
            raise RuntimeError(f'{repo}: {sha} is not on develop')
        if not ancestor(repo, master, sha):
            raise RuntimeError(f'{repo}: candidate is not a fast-forward from master')
        if receipt is not None:
            sources = receipt.get('sources') if isinstance(receipt, dict) else None
            source = sources.get(name) if isinstance(sources, dict) else None
            accepted = source.get('run') if isinstance(source, dict) and source.get('kind') == 'ci' else None
            if not isinstance(accepted, dict):
                raise RuntimeError(f'{repo}: receipt has no accepted CI run')
            ci = check_ci(repo, sha, accepted)
        else:
            ci = check_ci(repo, sha)
        pair[name] = {'sha': sha, 'master': master, 'source': {'kind': 'ci', 'run': ci}}
    return pair


def require_stand_of(app):
    """The stand checks what the App of its own revision does. An older published App can fail a newer stand."""
    if app['source']['kind'] != 'release':
        return
    if run('git', '-C', ROOT, 'diff', '--name-only', app['sha'], 'HEAD', '--', 'tools/stand'):
        raise RuntimeError(f'the stand of this checkout is not the one of the published App {app["source"]["tag"]}. '
                           f'Run the check from a worktree of that App with this version of the check: '
                           f'git worktree add --detach PATH {app["sha"]}, '
                           'then git -C PATH checkout develop -- tools/release-check')


def release_build(entry, target, binary, scratch):
    source = entry['source']
    raw = download(entry['urls'][target])
    if hashlib.sha256(raw).hexdigest() != source['hashes'][target]:
        raise RuntimeError(f'release {source["tag"]}: {target} archive hash mismatch')
    # Extract only the expected executable, never archive paths or links.
    if entry['urls'][target].endswith('.zip'):
        with zipfile.ZipFile(io.BytesIO(raw)) as archive:
            members = [m for m in archive.infolist() if Path(m.filename).name == binary and not m.is_dir()]
            if len(members) != 1:
                raise RuntimeError(f'release {source["tag"]}: expected one {binary}')
            executable = archive.read(members[0])
    else:
        with tarfile.open(fileobj=io.BytesIO(raw), mode='r:gz') as archive:
            members = [m for m in archive.getmembers() if Path(m.name).name == binary and m.isfile()]
            if len(members) != 1:
                raise RuntimeError(f'release {source["tag"]}: expected one {binary}')
            file = archive.extractfile(members[0])
            if file is None:
                raise RuntimeError(f'release {source["tag"]}: cannot read {binary}')
            executable = file.read()
    directory = Path(tempfile.mkdtemp(prefix='release-', dir=scratch))
    (directory / binary).write_bytes(executable)
    manifest = {'commit': entry['sha'], 'version': source['version'],
                'release': {'tag': source['tag'], 'hashes': source['hashes']}}
    (directory / 'manifest.json').write_text(json.dumps(manifest), encoding='utf-8')
    return directory


def staged_build(repo, entry, artifact, target, binary, scratch):
    if entry['source']['kind'] == 'release':
        return release_build(entry, target, binary, scratch)
    return fetch_build(repo, entry['sha'], artifact, scratch)


def fetch_build(repo, sha, artifact, scratch):
    # fetch-build uses TMPDIR for its returned directory; the caller owns scratch.
    result = run('env', f'TMPDIR={scratch}', 'node', RUNNER / 'fetch-build.mjs', repo, sha, '--artifact', artifact)
    path = Path(result.splitlines()[-1])
    if not path.is_dir() or not (path / 'manifest.json').is_file():
        raise RuntimeError(f'{repo}: fetch-build returned invalid directory: {result}')
    return path


def artifact_args(directory, destination):
    files = sorted(directory.rglob('*'))
    if not files:
        raise RuntimeError(f'empty artifact directory: {directory}')
    args = []
    for f in files:
        if f.is_symlink():
            raise RuntimeError(f'symlink in artifact: {f}')
        if f.is_file():
            args += ['--artifact', f'{f}:{destination}/{f.relative_to(directory).as_posix()}']
    return args


def smoke(pair, plugins_sha, source_revision, evidence, work, pierdr, packages, defect=None):
    if 'STAND_STEREO_REVISION' in os.environ:
        raise RuntimeError('STAND_STEREO_REVISION must not be set for release smoke')
    scratch = work / 'fetch-builds'
    scratch.mkdir()
    builds = [staged_build(APP, pair['app'], 'windows-build', 'windows-x86_64', 'herdr-app.exe', scratch),
              staged_build(CORE, pair['core'], 'windows-build', 'windows-x86_64', 'herdr-core.exe', scratch),
              staged_build(CORE, pair['core'], 'linux-build', 'linux-x86_64', 'herdr-core', scratch)]
    app_repo = work / 'app.git'
    run('git', 'init', '--bare', app_repo)
    run('git', '-C', app_repo, 'fetch', '--depth=1', f'https://github.com/{APP}.git', pair['app']['sha'])
    bundles = work / 'bundles'
    run('python3', ROOT / 'tools/stand/profile/prepare-sources.py', '--pierdr', pierdr,
        '--packages', packages, '--output', bundles, '--app-checkout', app_repo,
        '--app-revision', pair['app']['sha'])
    # Fetch the exact resolved remote commit, not a possibly stale checkout.
    plugin_repo = work / 'plugins.git'
    run('git', 'init', '--bare', plugin_repo)
    # Shallow bundles lack the parent objects needed when cloned by the worker.
    run('git', '-C', plugin_repo, 'fetch', f'https://github.com/{PLUGINS}.git', plugins_sha + ':refs/heads/snapshot')
    archive = work / 'plugins.bundle'
    run('git', '-C', plugin_repo, 'bundle', 'create', archive, 'refs/heads/snapshot')
    args = ['env', f'PI_WORKER_MEM={os.environ.get("PI_WORKER_MEM", "2G")}',
            f'PI_WORKER_WINDOWS_MEM={os.environ.get("PI_WORKER_WINDOWS_MEM", "3G")}',
            f'PI_WORKER_DISK={os.environ.get("PI_WORKER_DISK", "10G")}',
            f'PI_WORKER_THREADS={os.environ.get("PI_WORKER_THREADS", "4")}',
            'node', str(RUNNER / 'native-check.mjs'), '--owner', 'release-check', '--task', 'release-check',
            '--source', str(ROOT), '--revision', source_revision,
            '--path', 'tools/stand', '--path', 'defaults/frame/settings', '--results', str(evidence)]
    if defect:
        # native-check has the same gate and takes the same flag.
        args += ['--defect', defect]
    for source, dest in zip(builds, ['build/app', 'build/core-windows', 'build/core-linux']):
        args += artifact_args(source, dest)
    args += artifact_args(bundles, 'build/bundles')
    args += ['--artifact', f'{archive}:build/plugins.bundle']
    script = '''set -euo pipefail
export HERDR_STAND_APP_COMMIT="$1" HERDR_STAND_CORE_COMMIT="$2"
export HERDR_STAND_APP_DIR="$PWD/build/app" HERDR_STAND_CORE_WINDOWS_DIR="$PWD/build/core-windows" HERDR_STAND_CORE_LINUX_DIR="$PWD/build/core-linux" HERDR_STAND_BUNDLES_DIR="$PWD/build/bundles"
git clone -q build/plugins.bundle build/plugins
bash tools/stand/stand.sh install
bash tools/stand/stand.sh plugins main "$3" "$PWD/build/plugins"
bash tools/stand/stand.sh run release-smoke smoke main
'''
    args += ['--', 'bash', '-c', script, 'release-check', pair['app']['sha'], pair['core']['sha'], plugins_sha]
    print('Running one native smoke...', flush=True)
    try:
        run(*args)
    except RuntimeError as exc:
        # The stand retains detailed check names in its bounded console evidence.
        details = []
        worker = evidence / 'stand/release-smoke.worker.json'
        if worker.is_file():
            try:
                receipt = json.loads(worker.read_text(encoding='utf-8'))
                for name in ('error', 'cleanupError'):
                    if receipt.get(name):
                        details.append(f'worker {name}: {str(receipt[name])[:2000]}')
            except (OSError, ValueError, AttributeError):
                details.append(f'Could not read worker receipt: {worker}')
        for name in ('release-smoke.stderr.txt', 'stand.stderr.log', 'release-smoke.stdout.txt', 'stand.stdout.log'):
            log = evidence / 'stand' / name
            if log.is_file():
                lines = log.read_text(encoding='utf-8', errors='replace').splitlines()
                interesting = [line for line in lines if re.search(r'fail|error|exception|assert', line, re.I)]
                details.extend(f'{name}: {line[:500]}' for line in interesting[-8:])
        raise RuntimeError(f'{str(exc)[-4000:]}\n' + '\n'.join(details[:12]) + f'\nEvidence: {evidence}') from exc
    result = json.loads((evidence / 'stand/result.json').read_text())
    if result.get('code') != 0 or result.get('scenario') != 'smoke':
        raise RuntimeError(f'stand smoke failed: {result}')
    for name in ('app', 'core'):
        if result.get(name, {}).get('commit') != pair[name]['sha']:
            raise RuntimeError(f'stand returned the wrong {name} commit')
    check_served_core(result, builds[1] / 'herdr-core.exe', builds[2] / 'herdr-core')
    return result


def check_served_core(result, windows_exe, linux_exe):
    """The Cores left in place after the run must be the staged ones, byte for byte."""
    core = result.get('core') if isinstance(result.get('core'), dict) else {}
    for side, staged in (('windows', windows_exe), ('linux', linux_exe)):
        served = (core.get(side) or {}).get('sha256')
        expected = hashlib.sha256(Path(staged).read_bytes()).hexdigest()
        if served != expected:
            raise RuntimeError(f'the {side} Core that served the run is not the staged candidate: '
                               f'sha256 {served or "missing"}, expected {expected}')


def promote(pair, work, dry_run=False, reuse_receipt=False):
    repos = {name: repo for name, repo in [('core', CORE), ('app', APP)]
             if pair[name]['source']['kind'] == 'ci'}
    for name, repo, targets in [('app', APP, ('windows-x86_64',)),
                                ('core', CORE, ('windows-x86_64', 'linux-x86_64'))]:
        if pair[name]['source']['kind'] == 'release':
            current = published_release(repo, targets)
            if current['sha'] != pair[name]['sha'] or current['source'] != pair[name]['source']:
                raise RuntimeError(f'{repo}: published baseline changed during check; rerun')
    for name, repo in repos.items():
        accepted = pair[name]['source']['run']
        current_ci = check_ci(repo, pair[name]['sha'], accepted) if reuse_receipt else check_ci(repo, pair[name]['sha'])
        if current_ci != accepted:
            raise RuntimeError(f'{repo}: CI run changed during check; rerun')
        if commit(repo, 'master') != pair[name]['master']:
            raise RuntimeError(f'{repo}: master changed during check; rerun')
        if not ancestor(repo, pair[name]['master'], pair[name]['sha']):
            raise RuntimeError(f'{repo}: promotion is not fast-forward')
        if not ancestor(repo, pair[name]['sha'], commit(repo, 'develop')):
            raise RuntimeError(f'{repo}: candidate no longer on develop')
    if dry_run:
        for name, repo in repos.items():
            action = 'no-op' if pair[name]['sha'] == pair[name]['master'] else 'would promote'
            print(f'{action}: {repo} master -> {pair[name]["sha"]}')
        return
    released_core = False
    for name, repo in repos.items():
        if pair[name]['sha'] == pair[name]['master']:
            print(f'Already released {repo} master at {pair[name]["sha"]}', flush=True)
            continue
        try:
            url = f'https://github.com/{repo}.git'
            bare = work / f'{name}.git'
            run('git', 'init', '--bare', bare)
            run('git', '-C', bare, 'fetch', '--no-tags', url, pair[name]['sha'])
            if commit(repo, 'master') != pair[name]['master']:
                raise RuntimeError(f'{repo}: master changed during promotion')
            helper = str(HOME / 'dev/pi/pi-clanker/bin/git-credential-clanker')
            run('git', '-C', bare, '-c', 'credential.helper=', '-c', f'credential.helper={helper}',
                'push', url, f'{pair[name]["sha"]}:refs/heads/master')
        except (RuntimeError, OSError) as exc:
            if name == 'app' and released_core:
                raise RuntimeError(f'Core released at {pair["core"]["sha"]}; App promotion failed or has an unknown outcome. Check App master before rerunning --promote. {exc}') from exc
            raise RuntimeError(f'{repo}: promotion failed or has an unknown outcome; check master before rerunning. {exc}') from exc
        if name == 'core':
            released_core = True
        print(f'Promoted {repo} master to {pair[name]["sha"]}', flush=True)


def run_identity(pair, plugins):
    """What a run checked: a SHA per side, or the release tag and archive hashes for a published release."""
    def side(entry):
        source = entry['source']
        if source['kind'] == 'release':
            return {'tag': source['tag'], 'hashes': source['hashes']}
        return entry['sha']
    return {'app': side(pair['app']), 'core': side(pair['core']), 'plugins': plugins}


def read_ledger():
    try:
        lines = LEDGER.read_text(encoding='utf-8').splitlines()
    except FileNotFoundError:
        return []
    records = []
    for line in lines:
        try:
            record = json.loads(line)
        except ValueError:
            continue  # a torn line must not disable the gate
        if isinstance(record, dict):
            records.append(record)
    return records


def refuse_repeat_failure(identity, defect):
    """A failed check is diagnosed from its evidence, not rerun; only a named infrastructure defect repeats it."""
    failed = [r for r in read_ledger()
              if r.get('check') == CHECK and r.get('identity') == identity and r.get('result') == 'fail']
    if failed and not defect:
        last = failed[-1]
        raise RuntimeError(
            f'the same {CHECK} check on the same App, Core and plugins already failed ({last.get("time")}); '
            f'its evidence: {last.get("evidence")}\n'
            'Diagnose that evidence instead of rerunning. A code fix gives a new SHA and runs without a flag. '
            'If the cause is infrastructure, file an issue and rerun with --defect LPT-<number>.')


def record_run(identity, result, evidence, defect):
    LEDGER.parent.mkdir(parents=True, exist_ok=True)
    record = {'time': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()), 'check': CHECK, 'identity': identity,
              'result': result, 'exit_code': 0 if result == 'pass' else 1, 'evidence': str(evidence),
              'defect': defect}
    with LEDGER.open('a', encoding='utf-8') as ledger:
        ledger.write(json.dumps(record) + '\n')


def validate_receipt(receipt, pair, plugins):
    if not isinstance(receipt, dict):
        raise RuntimeError('missing or invalid passing receipt')
    for name in ('app', 'core'):
        if receipt.get(name) != pair[name]['sha']:
            raise RuntimeError(f'receipt {name} does not match candidate')
    if receipt.get('sources') != {name: pair[name]['source'] for name in ('app', 'core')}:
        raise RuntimeError('receipt sources do not match the selected pair')
    if receipt.get('plugins') != plugins:
        raise RuntimeError('receipt plugins do not match the checked set')
    result = receipt.get('smoke')
    if not isinstance(result, dict) or result.get('code') != 0 or result.get('scenario') != 'smoke':
        raise RuntimeError('receipt does not contain a passing smoke')
    for name in ('app', 'core'):
        if result.get(name, {}).get('commit') != pair[name]['sha']:
            raise RuntimeError(f'receipt smoke {name} does not match candidate')
    if not SHA.fullmatch(receipt.get('standSource', '')):
        raise RuntimeError('receipt stand revision is missing')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--app', help='App candidate full SHA (default: latest published release)')
    p.add_argument('--core', help='Core candidate full SHA (default: latest published release)')
    p.add_argument('--promote', action='store_true', help='promote the checked pair after the smoke')
    p.add_argument('--results', type=Path, help='new evidence directory outside a Git repository')
    p.add_argument('--receipt', type=Path, help='reuse an existing passing release-result.json with --promote')
    p.add_argument('--dry-run', action='store_true', help='check promotion eligibility without pushing (requires --promote)')
    p.add_argument('--defect', metavar='LPT-N', help='run although the same check on the same App, Core and plugins failed before: '
                   'the cause was found in its evidence and is an infrastructure defect tracked by this issue')
    p.add_argument('--pierdr', type=Path, default=HOME / 'dev/pierdr')
    p.add_argument('--packages', type=Path, default=HOME / 'dev/pi')
    args = p.parse_args()
    if args.app is None and args.core is None:
        p.error('at least one of --app or --core is required')
    if args.dry_run and not args.promote:
        p.error('--dry-run requires --promote')
    if args.receipt and not args.promote:
        p.error('--receipt requires --promote')
    if not args.receipt and not args.results:
        p.error('--results is required when running the smoke')
    if args.defect is not None and not DEFECT.fullmatch(args.defect):
        p.error('--defect must be an issue ID of the form LPT-<number>')
    if args.defect and args.receipt:
        p.error('--defect applies to a smoke run, not to --receipt')
    try:
        receipt = json.loads(args.receipt.read_text(encoding='utf-8')) if args.receipt else None
        if args.receipt and not isinstance(receipt, dict):
            raise RuntimeError('missing or invalid passing receipt')
        pair = resolve_pair(args.app, args.core, receipt)
        plugins = receipt.get('plugins') if receipt is not None else commit(PLUGINS, 'main')
        if not isinstance(plugins, str) or not SHA.fullmatch(plugins):
            raise RuntimeError('receipt plugins SHA is invalid')
        identity = run_identity(pair, plugins)
        if not args.receipt:
            # Both before any fetch or ZinPC job.
            require_stand_of(pair['app'])
            refuse_repeat_failure(identity, args.defect)
        source = run('git', '-C', ROOT, 'rev-parse', 'HEAD')
        with tempfile.TemporaryDirectory(prefix='herdr-release-check-') as tmp:
            work = Path(tmp)
            if not args.receipt:
                evidence = args.results.resolve()
                evidence.parent.mkdir(parents=True, exist_ok=True)
                try:
                    result = smoke(pair, plugins, source, evidence, work, args.pierdr, args.packages, args.defect)
                except (RuntimeError, OSError, ValueError, subprocess.SubprocessError):
                    try:
                        record_run(identity, 'fail', evidence, args.defect)
                    except OSError as exc:
                        print(f'release-check: could not record the failed run: {exc}', file=sys.stderr)
                    raise
                record_run(identity, 'pass', evidence, args.defect)
                receipt = {'app': pair['app']['sha'], 'core': pair['core']['sha'], 'plugins': plugins,
                           'standSource': source, 'sources': {k: v['source'] for k, v in pair.items()},
                           'smoke': result, 'timestamp': int(time.time())}
                validate_receipt(receipt, pair, plugins)
                (evidence / 'release-result.json').write_text(json.dumps(receipt, indent=2) + '\n')
                print(f'Passed: App {receipt["app"]}, Core {receipt["core"]}, plugins {plugins}; result {evidence / "release-result.json"}', flush=True)
            validate_receipt(receipt, pair, plugins)
            if args.promote:
                promote(pair, work, args.dry_run, reuse_receipt=bool(args.receipt))
    except (RuntimeError, OSError, ValueError, subprocess.SubprocessError) as e:
        print(f'release-check failed: {e}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
