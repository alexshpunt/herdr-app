import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
STAND = HERE.parent
sys.path.insert(0, str(HERE))
import preflight  # pyright: ignore[reportImplicitRelativeImport]

spec = importlib.util.spec_from_file_location('stand_submit', STAND / 'submit.py')
assert spec and spec.loader
submit_module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(submit_module)


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class SubmitBindingTest(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.source = self.root / 'source'
        self.source.mkdir()
        (self.source / 'tools/stand/scenarios').mkdir(parents=True)
        (self.source / 'tools/stand/scenarios/smoke.ps1').write_text('# scenario\n', encoding='utf-8')
        (self.source / 'tools/stand/scenarios/smoke.provider.json').write_text('{}\n', encoding='utf-8')
        (self.source / 'defaults/frame/settings').mkdir(parents=True)
        (self.source / 'defaults/frame/settings/main.js').write_text('// settings\n', encoding='utf-8')
        env = {**os.environ, 'GIT_AUTHOR_NAME': 'stand', 'GIT_AUTHOR_EMAIL': 'stand@example.invalid',
               'GIT_COMMITTER_NAME': 'stand', 'GIT_COMMITTER_EMAIL': 'stand@example.invalid'}
        subprocess.run(['git', 'init', '-q'], cwd=self.source, check=True, env=env)
        subprocess.run(['git', 'add', '.'], cwd=self.source, check=True, env=env)
        subprocess.run(['git', 'commit', '-qm', 'source'], cwd=self.source, check=True, env=env)
        self.revision = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=self.source, text=True).strip()
        self.packet = self.root / 'packet'
        self.packet.mkdir()
        (self.packet / 'bundles').mkdir()
        (self.packet / 'offline-deps/npm-cache/_cacache').mkdir(parents=True)
        (self.packet / 'offline-deps/npm-cache/_cacache/content').write_text('dependency', encoding='utf-8')
        snapshot = {
            'piVersion': '1.10.0',
            'pierdrRevision': 'b' * 40,
            'extensions': {name: 'a' * 40 for name in preflight.PACKAGES},
        }
        self.snapshot_cache = self.packet / 'offline-deps/snapshot-cache'
        for relative in (
            'pi/1.10.0',
            'ext/pi-stereo-view-gui-v2/' + 'a' * 40,
            'ext/pi-agent-paste/' + 'a' * 40,
            'ext/pi-agent-ask/' + 'a' * 40,
            'ext/pierdr-target/' + 'b' * 40,
            'ext/herdr-orchestration/' + self.revision,
        ):
            entry = self.snapshot_cache / relative
            entry.mkdir(parents=True)
            (entry / 'payload.txt').write_text(relative, encoding='utf-8')
        for name, commit, binary in (
            ('app', self.revision, 'herdr-app.exe'),
            ('core-windows', 'd' * 40, 'herdr-core.exe'),
            ('core-linux', 'd' * 40, 'herdr-core'),
        ):
            build = self.packet / name
            build.mkdir()
            (build / 'manifest.json').write_text(json.dumps({'commit': commit}), encoding='utf-8')
            (build / binary).write_bytes(name.encode() + b' binary')
        (self.packet / 'bundles/snapshot.json').write_text(json.dumps(snapshot), encoding='utf-8')
        (self.packet / 'bundles/app-revision.txt').write_text(self.revision + '\n', encoding='ascii')
        (self.packet / 'bundles/stereo-revision.txt').write_text('a' * 40 + '\n', encoding='ascii')
        for name in (*preflight.REQUIRED_BUNDLES,):
            path = self.packet / 'bundles' / name
            if not path.exists():
                path.write_bytes(name.encode())
        archive = self.packet / 'main.tar.gz'
        archive.write_bytes(b'plugins archive bytes')
        (self.packet / 'main.archive.json').write_text(json.dumps({
            'commit': 'c' * 40, 'sha256': digest(archive),
        }), encoding='utf-8')
        self.sentinel = self.packet / 'sentinel.sh'
        self.sentinel.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$0.out"\n', encoding='utf-8')
        self.sentinel.chmod(0o755)
        self.spec_path = self.packet / 'spec.json'
        self.write_spec()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write_spec(self, **overrides: object) -> None:
        value: dict[str, object] = {
            'scenario': 'smoke',
            'runId': 'lpt2973-smoke',
            'plugins': {'name': 'main', 'archive': 'main.tar.gz', 'pin': 'main.archive.json'},
            'bundles': 'bundles',
            'appRevision': self.revision,
            'coreRevision': 'd' * 40,
            'appDir': 'app',
            'coreWindowsDir': 'core-windows',
            'coreLinuxDir': 'core-linux',
            'offlineDeps': {'npmCache': 'offline-deps/npm-cache'},
            'source': str(self.source),
            'submission': {
                'owner': 'lpt2973-test', 'task': 'LPT-2973',
                'nativeCheck': './sentinel.sh', 'results': str(self.root / 'results'),
            },
        }
        value.update(overrides)
        self.spec_path.write_text(json.dumps(value, indent=2) + '\n', encoding='utf-8')

    def refresh_packet(self) -> dict[str, object]:
        parsed = preflight.parse_spec(self.spec_path)
        extracted = self.root / 'extracted'
        preflight.extract_commit(parsed.source, parsed.app_revision, extracted)
        revisions, manifest = preflight.validate_revisions_and_inputs(
            parsed, stand_dir=extracted / 'tools/stand', source_root=extracted)
        receipt_path = self.packet / 'validation.json'
        parsed = preflight.parse_spec(self.spec_path)
        payload = preflight.frost_payload(parsed, preflight.packet_dir_for(receipt_path))
        receipt: dict[str, object] = {
            'version': 1, 'status': 'passed', 'scenario': parsed.scenario, 'runId': parsed.run_id,
            'revisions': revisions, 'inputs': manifest, 'inputDigest': preflight.manifest_digest(manifest),
            'payload': payload, 'error': None,
        }
        preflight.write_receipt(receipt_path, receipt)
        return receipt

    def test_missing_failed_and_stale_validation_never_run_sentinel(self) -> None:
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 65)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())
        preflight.write_receipt(self.packet / 'validation.json', {
            'version': 1, 'status': 'failed',
            'error': {'step': 'pin', 'input': 'pi-stereo-view', 'reason': 'wrong pin'},
        })
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 66)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())

    def test_valid_submit_uses_only_bound_frozen_packet(self) -> None:
        self.refresh_packet()
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 0)
        out = (self.packet / 'sentinel.sh.out').read_text(encoding='utf-8').splitlines()
        self.assertIn('--preflight', out)
        self.assertTrue(any(item.endswith(':inputs/validation.json') for item in out))
        self.assertTrue(any(item.endswith(':inputs/bundles/snapshot.json') for item in out))
        self.assertIn('stand.sh run lpt2973-smoke smoke main', '\n'.join(out))
        self.assertIn(self.revision, '\n'.join(out))
        # Changing an original input after validation refuses before the sentinel runs.
        (self.packet / 'sentinel.sh.out').unlink()
        (self.packet / 'main.tar.gz').write_bytes(b'changed plugin bytes')
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 67)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())

    def test_changed_snapshot_cache_input_refuses_before_sentinel(self) -> None:
        self.refresh_packet()
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 0)
        (self.packet / 'sentinel.sh.out').unlink()
        entry = self.snapshot_cache / 'ext/pi-stereo-view-gui-v2' / ('a' * 40) / 'payload.txt'
        entry.write_text('tampered snapshot cache entry', encoding='utf-8')
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 67)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())

    def test_changing_spec_or_frozen_payload_refuses(self) -> None:
        self.refresh_packet()
        (self.packet / 'validation.json.packet/bundles/pi-agent-ask.bundle').write_bytes(b'substituted')
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 67)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())
        # Recreate a clean receipt, then change scenario in the spec.
        self.refresh_packet()
        self.write_spec(scenario='states')
        self.assertEqual(submit_module.submit(self.spec_path, self.packet / 'validation.json'), 67)
        self.assertFalse((self.packet / 'sentinel.sh.out').exists())

    def test_uploaded_packet_verification_rejects_substituted_bytes(self) -> None:
        import shutil
        self.refresh_packet()
        packet_dir = self.packet / 'validation.json.packet'
        native = self.root / 'native'
        native.mkdir()
        shutil.copytree(self.source / 'tools', native / 'tools')
        shutil.copytree(self.source / 'defaults', native / 'defaults')
        shutil.copytree(packet_dir, native / 'inputs')
        shutil.copy2(self.packet / 'validation.json', native / 'inputs/validation.json')
        old = os.getcwd()
        try:
            os.chdir(native)
            self.assertEqual(preflight.verify_uploaded_packet(Path('inputs/spec.json'), Path('inputs/validation.json'))['status'], 'passed')
            (native / 'inputs/bundles/pi-agent-ask.bundle').write_bytes(b'substituted')
            result = preflight.verify_uploaded_packet(Path('inputs/spec.json'), Path('inputs/validation.json'))
            self.assertEqual(result['status'], 'failed')
            self.assertIn('not match the validated bytes', result['error']['reason'])
            (native / 'inputs/bundles/pi-agent-ask.bundle').write_bytes(b'pi-agent-ask.bundle')
            (native / 'tools/stand/Stand.ps1').write_text('# substituted loader\n', encoding='utf-8')
            result = preflight.verify_uploaded_packet(Path('inputs/spec.json'), Path('inputs/validation.json'))
            self.assertEqual(result['status'], 'failed')
            self.assertIn('uploaded stand inputs do not match the validated bytes', result['error']['reason'])
            (native / 'tools/stand/Stand.ps1').unlink()
            archive = native / 'inputs/offline-deps/npm-cache.tar.gz'
            saved_npm = archive.read_bytes()
            archive.write_bytes(saved_npm + b'tampered')
            result = preflight.verify_uploaded_packet(Path('inputs/spec.json'), Path('inputs/validation.json'))
            self.assertEqual(result['status'], 'failed')
            self.assertEqual(result['error']['input'], 'offline-deps/npm-cache.tar.gz')
            archive.write_bytes(saved_npm)
            snapshot_archive = native / 'inputs/offline-deps/snapshot-cache.tar.gz'
            snapshot_archive.write_bytes(snapshot_archive.read_bytes() + b'tampered')
            result = preflight.verify_uploaded_packet(Path('inputs/spec.json'), Path('inputs/validation.json'))
            self.assertEqual(result['status'], 'failed')
            self.assertEqual(result['error']['input'], 'offline-deps/snapshot-cache.tar.gz')
        finally:
            os.chdir(old)

    def test_worker_shell_resolves_and_consumes_frozen_bytes(self) -> None:
        self.refresh_packet()
        parsed = preflight.parse_spec(self.spec_path)
        work = self.root / 'worker'
        (work / 'tools/stand/profile').mkdir(parents=True)
        (work / 'tools/stand/profile/offline-cache.py').write_text('# cache tool\n', encoding='utf-8')
        (work / 'tools/stand/stand.sh').write_text(
            '#!/bin/bash\nset -euo pipefail\n'
            'echo "$1 $*" >> "$TEST_LOG"\n'
            'if [ "$1" = install ]; then\n'
            '  echo "bundles=$(sha256sum "$HERDR_STAND_BUNDLES_DIR/snapshot.json" | cut -d" " -f1)" >> "$TEST_LOG"\n'
            'else\n'
            '  for name in HERDR_STAND_BUNDLES_DIR HERDR_STAND_APP_DIR HERDR_STAND_CORE_WINDOWS_DIR '
            'HERDR_STAND_CORE_LINUX_DIR HERDR_STAND_OFFLINE_NPM_CACHE HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS '
            'HERDR_STAND_VALIDATION_CACHE PI_SNAPSHOT_CACHE; do printf "%s=%s\\n" "$name" "${!name}" >> "$TEST_LOG"; done\n'
            '  echo "plugin=$(sha256sum "$PI_NATIVE_WINDOWS_TMP/s/plugins/main.tar.gz" | cut -d" " -f1)" >> "$TEST_LOG"\n'
            '  echo "pin=$(sha256sum "$PI_NATIVE_WINDOWS_TMP/s/plugins/main.archive.json" | cut -d" " -f1)" >> "$TEST_LOG"\n'
            '  echo "npm=$(sha256sum "$HERDR_STAND_OFFLINE_NPM_CACHE/_cacache/content" | cut -d" " -f1)" >> "$TEST_LOG"\n'
            '  echo "snapshot=$(sha256sum "$HERDR_STAND_VALIDATION_CACHE/ext/herdr-orchestration/' + self.revision + '/payload.txt" | cut -d" " -f1)" >> "$TEST_LOG"\n'
            'fi\n', encoding='utf-8')
        (work / 'tools/stand/stand.sh').chmod(0o755)
        shutil.copytree(self.packet / 'validation.json.packet', work / 'inputs')
        fake_bin = work / 'bin'
        fake_bin.mkdir()
        (fake_bin / 'wslpath').write_text("#!/bin/sh\nprintf '%s\\n' 'C:/fake'\n", encoding='utf-8')
        (fake_bin / 'wslpath').chmod(0o755)
        env = {
            **os.environ,
            'PATH': str(fake_bin) + os.pathsep + os.environ['PATH'],
            'TEST_LOG': str(work / 'log.txt'),
            'PI_NATIVE_WINDOWS_TMP': str(self.root / 'win'),
            'PI_NATIVE_WSL_TMP': str(self.root / 'wsl'),
        }
        (self.root / 'win').mkdir()
        (self.root / 'wsl').mkdir()
        script = submit_module.worker_script(parsed)
        self.assertNotIn("'$PWD", script)
        subprocess.run(['bash', '-c', script], cwd=work, env=env, check=True)
        log = (work / 'log.txt').read_text(encoding='utf-8')
        self.assertIn('install', log)
        self.assertIn('run lpt2973-smoke smoke main', log)
        frozen = self.packet / 'validation.json.packet'
        self.assertIn('bundles=' + digest(frozen / 'bundles/snapshot.json'), log)
        self.assertIn('plugin=' + digest(frozen / 'main.tar.gz'), log)
        self.assertIn('pin=' + digest(frozen / 'main.archive.json'), log)
        self.assertIn('npm=' + digest(self.packet / 'offline-deps/npm-cache/_cacache/content'), log)
        self.assertIn('snapshot=' + digest(self.snapshot_cache / 'ext/herdr-orchestration' / self.revision / 'payload.txt'), log)
        self.assertIn('HERDR_STAND_BUNDLES_DIR=' + str(work / 'inputs/bundles'), log)
        self.assertIn('HERDR_STAND_APP_DIR=' + str(work / 'inputs/app'), log)
        self.assertIn('HERDR_STAND_OFFLINE_NPM_CACHE=' + str(self.root / 'win/s/npm-cache'), log)
        self.assertIn('HERDR_STAND_VALIDATION_CACHE=' + str(self.root / 'wsl/s/snapshot-cache'), log)
        self.assertIn('PI_SNAPSHOT_CACHE=' + str(work / 'tools/stand/profile/offline-cache.py'), log)
        self.assertIn('HERDR_STAND_OFFLINE_NPM_CACHE_WINDOWS=C:/fake', log)
        self.assertNotIn('$PWD', log)

    def test_missing_or_incomplete_snapshot_cache_refuses(self) -> None:
        def validate() -> None:
            parsed = preflight.parse_spec(self.spec_path)
            extracted = self.root / 'extracted-check'
            preflight.extract_commit(parsed.source, parsed.app_revision, extracted)
            preflight.validate_revisions_and_inputs(
                parsed, stand_dir=extracted / 'tools/stand', source_root=extracted)

        target_entry = self.snapshot_cache / 'ext/pierdr-target' / ('b' * 40)
        saved = (target_entry / 'payload.txt').read_text(encoding='utf-8')
        shutil.rmtree(target_entry)
        with self.assertRaises(preflight.Refusal) as raised:
            validate()
        self.assertEqual((raised.exception.step, raised.exception.input),
                         ('offline-deps', 'snapshot-cache/ext/pierdr-target/' + 'b' * 40))
        target_entry.mkdir()
        with self.assertRaises(preflight.Refusal) as raised:
            validate()
        self.assertEqual((raised.exception.step, raised.exception.input),
                         ('offline-deps', 'snapshot-cache/ext/pierdr-target/' + 'b' * 40))
        (target_entry / 'payload.txt').write_text(saved, encoding='utf-8')
        validate()
        saved_cache = self.root / 'snapshot-cache-saved'
        self.snapshot_cache.rename(saved_cache)
        try:
            with self.assertRaises(preflight.Refusal) as raised:
                validate()
            self.assertEqual((raised.exception.step, raised.exception.input), ('offline-deps', 'snapshot-cache'))
        finally:
            saved_cache.rename(self.snapshot_cache)

    def test_offline_cache_tool_only_resolves_prefilled_entries(self) -> None:
        tool = HERE / 'offline-cache.py'
        cache_root = self.root / 'cache-root'
        marker = self.root / 'fill-ran'
        fill_args = ['--', sys.executable, '-c', f"open({str(marker)!r}, 'w').write('filled')"]
        env = {**os.environ, 'HERDR_STAND_VALIDATION_CACHE': str(cache_root)}
        missing_root = subprocess.run([sys.executable, str(tool), 'pi', '1.10.0', *fill_args],
                                      env=env, text=True, capture_output=True)
        self.assertNotEqual(missing_root.returncode, 0)
        self.assertEqual(missing_root.stdout, '')
        self.assertFalse(marker.exists())
        cache_root.mkdir()
        empty_entry = cache_root / 'pi/1.10.0'
        empty_entry.mkdir(parents=True)
        empty = subprocess.run([sys.executable, str(tool), 'pi', '1.10.0', *fill_args],
                               env=env, text=True, capture_output=True)
        self.assertNotEqual(empty.returncode, 0)
        self.assertEqual(empty.stdout, '')
        self.assertFalse(marker.exists())
        (empty_entry / 'installed.txt').write_text('prefetched', encoding='utf-8')
        hit = subprocess.run([sys.executable, str(tool), 'pi', '1.10.0', *fill_args],
                             env=env, text=True, capture_output=True)
        self.assertEqual(hit.returncode, 0)
        self.assertEqual(hit.stdout.strip(), str(empty_entry))
        self.assertFalse(marker.exists())
        invalid_key = subprocess.run([sys.executable, str(tool), 'pi', '../escape', *fill_args],
                                     env=env, text=True, capture_output=True)
        self.assertNotEqual(invalid_key.returncode, 0)
        self.assertFalse(marker.exists())

    def test_missing_builds_missing_path_wrong_pin_and_stale_marker(self) -> None:
        def failure(**overrides: object) -> dict[str, object]:
            self.write_spec(**overrides)
            receipt_path = self.root / f'failure-{len(list(self.root.glob("failure-*.json")))}.json'
            receipt = preflight.run_preflight(self.spec_path, receipt_path)
            self.assertEqual(receipt['status'], 'failed')
            return receipt['error']

        error = failure(appDir=None)
        self.assertEqual((error['step'], error['input']), ('package-path', 'appDir'))
        self.assertIn('runner binary cache is not byte-bound', error['reason'])

        self.setUp_packet_restore = None
        saved = (self.packet / 'bundles/pi-agent-paste.bundle').read_bytes()
        (self.packet / 'bundles/pi-agent-paste.bundle').unlink()
        try:
            error = failure()
            self.assertEqual((error['step'], error['input']), ('package-path', 'bundles/pi-agent-paste.bundle'))
            self.assertEqual(error['reason'], 'package source bundle is missing')
        finally:
            (self.packet / 'bundles/pi-agent-paste.bundle').write_bytes(saved)

        stereo = self.packet / 'bundles/stereo-revision.txt'
        original_stereo = stereo.read_text(encoding='ascii')
        stereo.write_text('e' * 40 + '\n', encoding='ascii')
        try:
            error = failure()
            self.assertEqual((error['step'], error['input']), ('pin', 'pi-stereo-view'))
            self.assertIn('snapshot does not match the prepared Stereo bundle', error['reason'])
        finally:
            stereo.write_text(original_stereo, encoding='ascii')

        marker = self.packet / 'marker.json'
        marker.write_text(json.dumps({'phase': 'smoke', 'pluginsCommit': '0' * 40,
                                      'archiveSha256': '0' * 64}), encoding='utf-8')
        error = failure(fixtureMarker='marker.json')
        self.assertEqual((error['step'], error['input']), ('fixture-marker', 'smoke-input.json'))
        self.assertIn('fixture marker does not match the selected inputs', error['reason'])

    def test_worker_fixture_marker_is_frozen_and_staged(self) -> None:
        marker = self.packet / 'marker.json'
        marker.write_text(json.dumps({
            'phase': 'smoke', 'pluginsCommit': 'c' * 40,
            'archiveSha256': digest(self.packet / 'main.tar.gz'),
        }), encoding='utf-8')
        self.write_spec(fixtureMarker='marker.json')
        self.refresh_packet()
        parsed = preflight.parse_spec(self.spec_path)
        script = submit_module.worker_script(parsed)
        self.assertIn('export HERDR_STAND_FIXTURE_MARKER="$PWD/inputs/marker.json"', script)
        staged = self.root / 'stage'
        (staged / 'runs/run-lpt2973-smoke').mkdir(parents=True)
        env = {
            **os.environ,
            'HERDR_STAND_FIXTURE_MARKER': str(self.packet / 'validation.json.packet/marker.json'),
            'RUNS': str(staged / 'runs'),
        }
        subprocess.run(['bash', '-c', (
            "die() { echo \"$*\" >&2; exit 64; }\n"
            f"source {HERE / 'fixture-marker.sh'}\n"
            'runs=$RUNS; run=lpt2973-smoke; scenario=smoke; stage_fixture_marker\n'
        )], env=env, check=True)
        self.assertEqual((staged / 'runs/run-lpt2973-smoke/smoke-input.json').read_bytes(),
                         (self.packet / 'validation.json.packet/marker.json').read_bytes())

    def test_results_path_is_required(self) -> None:
        self.write_spec()
        value = json.loads(self.spec_path.read_text(encoding='utf-8'))
        del value['submission']['results']
        self.spec_path.write_text(json.dumps(value, indent=2) + '\n', encoding='utf-8')
        with self.assertRaises(preflight.Refusal) as raised:
            preflight.parse_spec(self.spec_path)
        self.assertEqual((raised.exception.step, raised.exception.input), ('submit', 'submission.results'))

    def test_work_uses_unique_scratch_and_keeps_preexisting_children(self) -> None:
        work = self.root / 'work'
        (work / 'windows').mkdir(parents=True)
        (work / 'wsl').mkdir()
        marker = work / 'windows' / 'keep.txt'
        marker.write_text('keep', encoding='utf-8')
        self.write_spec(appDir=None)
        receipt = preflight.run_preflight(self.spec_path, self.root / 'work-receipt.json', work=work)
        self.assertEqual(receipt['status'], 'failed')
        self.assertEqual(receipt['error']['input'], 'appDir')
        self.assertEqual(marker.read_text(encoding='utf-8'), 'keep')
        self.assertEqual(sorted(path.name for path in work.iterdir()), ['windows', 'wsl'])

    def test_archive_preserves_executable_and_symlink_modes(self) -> None:
        source = self.root / 'cache'
        (source / 'lib').mkdir(parents=True)
        tool = source / 'lib/tool.js'
        tool.write_bytes(b'#!/usr/bin/env node\n')
        tool.chmod(0o755)
        (source / 'bin').mkdir()
        os.symlink('../lib/tool.js', source / 'bin/tool.js')
        before = preflight.tree_digest(source, 'offline-deps/test')
        archive = self.root / 'cache.tar.gz'
        preflight.archive_tree(source, archive, 'offline-deps/test')
        self.assertEqual(preflight.archive_tree_digest(archive, 'offline-deps/test'), before)
        python_out = self.root / 'python-out'
        preflight.extract_tree_archive(archive, python_out)
        self.assertEqual(os.readlink(python_out / 'bin/tool.js'), '../lib/tool.js')
        self.assertEqual(stat.S_IMODE((python_out / 'lib/tool.js').stat().st_mode), 0o755)
        tar_out = self.root / 'tar-out'
        tar_out.mkdir()
        subprocess.run([
            'bash', '-c',
            'umask 077; STAND_UMASK=$(umask); umask 022; tar -xzf "$1" -C "$2"; umask "$STAND_UMASK"',
            '_', str(archive), str(tar_out),
        ], check=True)
        self.assertEqual(os.readlink(tar_out / 'bin/tool.js'), '../lib/tool.js')
        self.assertEqual(stat.S_IMODE((tar_out / 'lib/tool.js').stat().st_mode), 0o755)
        self.assertTrue(os.access(tar_out / 'bin/tool.js', os.X_OK))
        tool.chmod(0o644)
        self.assertNotEqual(preflight.tree_digest(source, 'offline-deps/test'), before)


if __name__ == '__main__':
    unittest.main()
