import hashlib
import importlib.util
import json
import os
from pathlib import Path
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
        finally:
            os.chdir(old)


if __name__ == '__main__':
    unittest.main()
