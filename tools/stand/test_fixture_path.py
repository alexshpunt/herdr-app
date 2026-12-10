import subprocess
import unittest
from pathlib import Path


class FixturePathTests(unittest.TestCase):
    def test_allowed_and_rejected_roots(self) -> None:
        guard = Path(__file__).with_name('fixture-path.sh')
        cases = [
            ('/home/user/.tmp/herdr-stand/runs/run-stand-123', 'stand-123', True),
            ('/home/user/.tmp/herdr-stand-task/runs/run-stand-123', 'stand-123', True),
            ('/home/user/.tmp/pi-worker/n/1234abcd/s/runs/run-stand-123', 'stand-123', True),
            ('/home/user/.tmp/pi-worker/n/nothex00/s/runs/run-stand-123', 'stand-123', False),
            ('/home/user/.tmp/pi-worker/n/1234abcd/s/runs/run-other-123', 'stand-123', False),
            ('/home/user/.tmp/pi-worker/n/1234abcd/other/runs/run-stand-123', 'stand-123', False),
        ]
        for root, session, expected in cases:
            with self.subTest(root=root):
                result = subprocess.run(['bash', str(guard), root, session], capture_output=True, check=False)
                self.assertEqual(result.returncode == 0, expected)


if __name__ == '__main__':
    unittest.main()
