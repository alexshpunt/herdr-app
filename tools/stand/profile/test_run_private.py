import os
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path


STAND = Path(__file__).resolve().parent.parent / 'stand.sh'


class StandRunTest(unittest.TestCase):
    def test_invalid_run_reports_safe_reason_and_exports_sanitized_evidence(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, PI_NATIVE_RESULT_DIR=tmp)
            result = subprocess.run(['bash', str(STAND), 'run', 'token=private-value', 'states', 'plugins'],
                                    env=env, capture_output=True, text=True, timeout=10)
            evidence = (Path(tmp) / 'stand' / 'stand.stderr.log').read_text()
            self.assertEqual(result.returncode, 64)
            self.assertIn('invalid run ID', result.stderr)
            self.assertIn('invalid run ID', evidence)
            self.assertNotIn('private-value', result.stderr + result.stdout + evidence)

    def test_parent_forwards_signals_and_waits_for_child_cleanup(self):
        for sig, expected in ((signal.SIGTERM, 143), (signal.SIGINT, 130)):
            with self.subTest(signal=sig), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                env = dict(os.environ, PI_NATIVE_RESULT_DIR=str(root), MARKER=str(root / 'cleaned'), READY=str(root / 'ready'))
                script = '''source <(sed '/^case ${1:-} in/,$d' "$0")
cmd_run() {
  trap 'sleep .2; echo cleaned > "$MARKER"; exit 143' TERM
  trap 'sleep .2; echo cleaned > "$MARKER"; exit 130' INT
  : > "$READY"
  sleep 60
}
run_private
'''
                proc = subprocess.Popen(['bash', '-c', script, str(STAND)], env=env,
                                        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                try:
                    deadline = time.monotonic() + 5
                    while not (root / 'ready').exists() and proc.poll() is None and time.monotonic() < deadline:
                        time.sleep(.01)
                    self.assertTrue((root / 'ready').exists(), 'child did not start')
                    proc.send_signal(sig)
                    stdout, stderr = proc.communicate(timeout=5)
                    self.assertEqual(proc.returncode, expected, (stdout, stderr))
                    self.assertEqual((root / 'cleaned').read_text().strip(), 'cleaned')
                finally:
                    if proc.poll() is None:
                        proc.kill()
                    proc.communicate(timeout=5)


if __name__ == '__main__':
    unittest.main()
