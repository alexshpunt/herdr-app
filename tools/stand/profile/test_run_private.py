import os
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path


STAND = Path(__file__).resolve().parent.parent / 'stand.sh'


class StandRunTest(unittest.TestCase):
    def test_early_failure_exports_raw_streams(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, PI_NATIVE_RESULT_DIR=tmp)
            script = '''source <(sed '/^case ${1:-} in/,$d' "$0")
cmd_run() { printf 'token=private-value\\377' >&2; return 64; }
run_private
'''
            result = subprocess.run(['bash', '-c', script, str(STAND)], env=env,
                                    capture_output=True, timeout=10)
            evidence = (Path(tmp) / 'stand' / 'stand.stderr.log').read_bytes()
            self.assertEqual(result.returncode, 64)
            self.assertEqual(evidence, b'token=private-value\xff')
            self.assertIn(evidence, result.stderr)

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
