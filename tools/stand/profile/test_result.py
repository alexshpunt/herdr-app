import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).parent / 'result.py'


class ResultIdentityTest(unittest.TestCase):
    def test_failed_runs_keep_requested_snapshot_and_artifact_commits(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            result = root / 'result.json'
            snapshot = root / 'snapshot.json'
            pins = {'piVersion': '1.8.0', 'pierdrRevision': 'b' * 40,
                    'extensions': {'pi-stereo-view': 'c' * 40}}
            snapshot.write_text(json.dumps(pins))
            for worker_identity in ({}, {'app': {'run_id': 123}, 'core': {'windows': {'version': '1'}}}):
                result.write_text(json.dumps({'code': 1, **worker_identity}))
                subprocess.run([sys.executable, str(SCRIPT), str(result), str(snapshot), 'a' * 40, 'd' * 40], check=True)
                data = json.loads(result.read_text())
                self.assertEqual(data['requestedSnapshot'], pins)
                self.assertEqual(data['app']['commit'], 'a' * 40)
                self.assertEqual(data['core']['commit'], 'd' * 40)
                self.assertEqual(data['code'], 1)
                for name, value in worker_identity.items():
                    for key, entry in value.items():
                        self.assertEqual(data[name][key], entry)

    def test_missing_or_invalid_snapshot_does_not_hide_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            result = root / 'result.json'
            snapshot = root / 'snapshot.json'
            for content in (None, '{broken'):
                if content is not None:
                    snapshot.write_text(content)
                result.write_text('{"code": 1}')
                subprocess.run([sys.executable, str(SCRIPT), str(result), str(snapshot), 'a' * 40, 'd' * 40], check=True)
                data = json.loads(result.read_text())
                self.assertEqual(data['code'], 1)
                self.assertIsNone(data['requestedSnapshot'])
                self.assertEqual(data['app']['commit'], 'a' * 40)


if __name__ == '__main__':
    unittest.main()
