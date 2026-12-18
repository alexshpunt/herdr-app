"""Check that a joined private-desktop worker belongs to the expected run."""
import json
import subprocess
import tempfile
import unittest
from pathlib import Path


STAND = Path(__file__).resolve().parent.parent / 'stand.sh'
DESKTOP = 'native-1797550352182-56f9e868'
CANONICAL = 'pd-native-1797550352182-56f9e868'
RUN = 'stand-8f0d38afe33d'
OWNER = 'test-owner'


class WorkerJoinTest(unittest.TestCase):
    def confirmed(self, response: object, receipt: object, desktop: str = DESKTOP) -> bool:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'worker.json'
            _ = path.write_text(json.dumps(receipt), encoding='utf-8')
            script = '''source <(sed '/^case ${1:-} in/,$d' "$0")
worker_join_confirmed "$1" "$2" "$3" "$4" "$5"
'''
            result = subprocess.run(['/bin/bash', '-c', script, str(STAND), desktop,
                                     json.dumps(response), str(path), RUN, OWNER],
                                    capture_output=True, timeout=5)
            return result.returncode == 0

    def test_confirmed_worker_requires_matching_desktop_owner_pid_and_completion(self):
        response = {'ok': True, 'desktop': CANONICAL, 'owner': OWNER, 'pid': 8320,
                    'timedOut': False, 'exitCode': 0}
        receipt = {'id': RUN, 'desktop': CANONICAL, 'pid': 8320,
                   'stage': 'complete', 'jobActiveProcesses': 1}
        self.assertTrue(self.confirmed(response, receipt))
        self.assertTrue(self.confirmed(response, receipt, CANONICAL))
        for change in ({'desktop': 'pd-other'}, {'pid': 9999}, {'owner': 'other'},
                       {'exitCode': 1}, {'timedOut': True}, {'ok': False}):
            with self.subTest(response=change):
                self.assertFalse(self.confirmed(response | change, receipt))
        for change in ({'id': 'stand-other'}, {'desktop': 'pd-other'}, {'pid': 9999},
                       {'stage': 'cleanup'}, {'jobActiveProcesses': 2}):
            with self.subTest(receipt=change):
                self.assertFalse(self.confirmed(response, receipt | change))
        invalid_receipts: tuple[object, ...] = (None, {}, [])
        for invalid in invalid_receipts:
            with self.subTest(invalid_receipt=invalid):
                self.assertFalse(self.confirmed(response, invalid))
        for pid in (0, -1, 1.5, '8320', None):
            with self.subTest(invalid_pid=pid):
                self.assertFalse(self.confirmed(response | {'pid': pid}, receipt))
        for missing in ('desktop', 'pid', 'owner', 'exitCode', 'timedOut', 'ok'):
            with self.subTest(missing=missing):
                self.assertFalse(self.confirmed({k: v for k, v in response.items() if k != missing}, receipt))


if __name__ == '__main__':
    _ = unittest.main()
