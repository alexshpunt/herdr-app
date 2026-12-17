"""Stand teardown regression with no access to the host's service manager."""
import shutil
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path


STAND = Path(__file__).resolve().parent.parent / 'stand.sh'


class FakeTeardownTest(unittest.TestCase):
    def environment(self, root: Path) -> dict[str, str]:
        fake_bin = root / 'bin'
        fake_bin.mkdir()
        for name in ('basename', 'cat', 'cp', 'date', 'dirname', 'env', 'jq', 'mkdir', 'mktemp', 'mv', 'rm', 'sed', 'setsid', 'timeout'):
            path = shutil.which(name)
            if path is None:
                self.fail(f'missing unit-test dependency: {name}')
            (fake_bin / name).symlink_to(path)
        env = {'PATH': str(fake_bin), 'HOME': str(root), 'TMPDIR': str(root),
               'PI_NATIVE_RESULT_DIR': str(root / 'evidence'), 'TEST_ROOT': str(root)}
        return env

    def test_same_scratch_and_run_id_are_claimed_once(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            script = r'''source <(sed '/^case ${1:-} in/,$d' "$0")
wslhome="$TEST_ROOT/wsl"
claim_run fixture1
if /usr/bin/flock -n "$wslhome/runs/.fixture1.claim" /bin/true; then exit 1; fi
'''
            result = subprocess.run(['/bin/bash', '-c', script, str(STAND)], env=env,
                                    capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_cancel_before_child_launch_still_reaches_child(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            script = r'''source <(sed '/^case ${1:-} in/,$d' "$0")
set() {
  builtin set "$@"
  if [[ ${1:-} == -m ]]; then kill -TERM "$$"; fi
}
cmd_run() { /bin/sleep 1; : > "$TEST_ROOT/child-completed"; }
run_private fixture1 smoke fake
'''
            result = subprocess.run(['/bin/bash', '-c', script, str(STAND)], env=env,
                                    capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 143, result.stderr)
            self.assertFalse((root / 'child-completed').exists())

    def test_cancel_does_not_hide_cleanup_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            script = r'''source <(sed '/^case ${1:-} in/,$d' "$0")
cmd_run() {
  trap 'exit 98' TERM
  : > "$TEST_ROOT/ready"
  while :; do /bin/sleep .05; done
}
run_private
'''
            proc = subprocess.Popen(['/bin/bash', '-c', script, str(STAND)], env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                deadline = time.monotonic() + 5
                while not (root / 'ready').exists() and proc.poll() is None and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertTrue((root / 'ready').exists())
                proc.send_signal(signal.SIGTERM)
                stdout, stderr = proc.communicate(timeout=5)
                self.assertEqual(proc.returncode, 98, (stdout, stderr))
            finally:
                if proc.poll() is None:
                    proc.kill()
                _ = proc.communicate(timeout=5)


if __name__ == '__main__':
    _ = unittest.main()
