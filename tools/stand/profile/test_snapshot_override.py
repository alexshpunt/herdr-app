import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class SnapshotStereoOverrideContract(unittest.TestCase):
    def run_create(self, prepared: str, selected: str, override: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            bundles = root / 'bundles'
            bundles.mkdir()

            def snapshot(revision: str) -> dict[str, str | dict[str, str]]:
                return {'piVersion': '1.8.0', 'pierdrRevision': 'b' * 40,
                        'extensions': {'pi-stereo-view': revision, 'pi-agent-paste': 'c' * 40,
                                       'pi-agent-ask': 'd' * 40}}

            (bundles / 'snapshot.json').write_text(json.dumps(snapshot(prepared)), encoding='utf-8')
            selected_file = root / 'selected.json'
            selected_file.write_text(json.dumps(snapshot(selected)), encoding='utf-8')
            # Deliberately mismatched App source: reaching this check proves the override was accepted,
            # without a cache, network, or Windows desktop.
            (bundles / 'app-revision.txt').write_text('e' * 40, encoding='ascii')
            env = {**os.environ, 'STAND_STEREO_REVISION': override}
            script = Path(__file__).with_name('snapshot.py')
            return subprocess.run([sys.executable, str(script), 'create', '--bundles', str(bundles),
                                   '--cache-tool', str(root / 'cache.py'), '--windows-root', str(root / 'windows'),
                                   '--linux-root', str(root / 'linux'), '--app-revision', 'f' * 40,
                                   '--snapshot', str(selected_file)], env=env, text=True, capture_output=True, check=False)

    def test_matching_override_reaches_source_validation(self):
        result = self.run_create('a' * 40, 'a' * 40, 'a' * 40)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Orchestration source does not match App commit', result.stderr)

    def test_mismatch_with_prepared_bundle_or_selected_snapshot_fails(self):
        for prepared, selected in (('b' * 40, 'a' * 40), ('a' * 40, 'b' * 40)):
            with self.subTest(prepared=prepared, selected=selected):
                result = self.run_create(prepared, selected, 'a' * 40)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('does not match the prepared Stereo bundle', result.stderr)

    def test_invalid_override_rejected(self):
        result = self.run_create('a' * 40, 'a' * 40, 'main')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('full lowercase commit ID', result.stderr)


if __name__ == '__main__':
    unittest.main()
