"""Isolated process tests for the Stand fixture owner; no Core or service manager."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from typing import TypedDict, cast


class ProcessIdentity(TypedDict):
    startTicks: int
    cgroup: str

STAND = Path(__file__).resolve().parent.parent / 'stand.sh'
PROCESS = STAND.parent / 'profile/owned-process.py'


class RemainingFixtureTest(unittest.TestCase):
    def test_inaccessible_executable_is_ignored_only_outside_owned_scope(self):
        import importlib.util

        spec = importlib.util.spec_from_file_location('owned_process', PROCESS)
        assert spec and spec.loader
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)

        class ProcPath(type(Path())):
            def readlink(self):
                if self.name == 'exe':
                    raise PermissionError('inaccessible executable')
                return super().readlink()

        with tempfile.TemporaryDirectory() as tmp:
            proc = ProcPath(tmp) / '12345'
            proc.mkdir()
            # /proc/PID/stat fields: state, ppid, pgid, then through starttime.
            (proc / 'stat').write_text('12345 (fixture) S 1 77 ' + '0 ' * 16 + '42\n')
            (proc / 'cgroup').write_text('0::/other.service\n')
            root = ProcPath(tmp)
            self.assertEqual(module.remaining(99, '0::/owned.service', '/fixture/core', root), [])
            with self.assertRaises(PermissionError):
                module.remaining(77, '0::/owned.service', '/fixture/core', root)
            with self.assertRaises(PermissionError):
                module.remaining(99, '0::/other.service', '/fixture/core', root)

    def test_scoped_group_and_executable_are_reported(self):
        import importlib.util

        spec = importlib.util.spec_from_file_location('owned_process', PROCESS)
        assert spec and spec.loader
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for pid, group, cgroup, exe in (
                (101, 77, '/other.service', '/unrelated'),
                (102, 88, '/owned.service', '/fixture/core (deleted)'),
                (103, 88, '/owned.service', '/unrelated'),
                (104, 88, '/other.service', '/fixture/core'),
            ):
                proc = root / str(pid)
                proc.mkdir()
                (proc / 'stat').write_text(f'{pid} (fixture) S 1 {group} ' + '0 ' * 16 + '42\n')
                (proc / 'cgroup').write_text(f'0::{cgroup}\n')
                (proc / 'exe').symlink_to(exe)
            found = module.remaining(77, '0::/owned.service', '/fixture/core', root)
            self.assertEqual({item['pid'] for item in found}, {101, 102})


class OwnedFixtureTest(unittest.TestCase):
    def environment(self, root: Path) -> dict[str, str]:
        fake_bin = root / 'bin'
        fake_bin.mkdir()
        return dict(os.environ, PATH=f'{fake_bin}:/usr/bin:/bin', HOME=str(root), TMPDIR=str(root),
                    PI_NATIVE_RESULT_DIR=str(root / 'evidence'), PI_NATIVE_RUN_ID='native-test',
                    PI_NATIVE_DESKTOP='native-test', TEST_ROOT=str(root))

    def fixture(self, root: Path) -> None:
        scripts = root / 'scripts'
        scripts.mkdir()
        _ = shutil.copyfile(STAND.parent / 'fixture-wsl.sh', scripts / 'fixture-wsl.sh')
        run = root / 'runs/run-fixture1'
        for path in ('core', 'runtime', 'profile/agent', 'home', 'bin'):
            (run / path).mkdir(parents=True, exist_ok=True)
        _ = (run / 'profile/agent/models.json').write_text('{}')
        _ = (run / 'profile/receipt.json').write_text(json.dumps({'piBinDir': str(root / 'bin')}))
        core = run / 'core/herdr-core'
        _ = core.write_text('#!/bin/bash\n[[ $HC_NO_AUTOSTART == 1 && $XDG_RUNTIME_DIR == "${HC_SOCKET%/*}" ]] || exit 4\n' +
                            'if [[ ${1:-} == --json && ${2:-} == server && ${3:-} == stop ]]; then : > "$TEST_ROOT/core-stopped"; exit "${FAKE_STOP_STATUS:-0}"; fi\n' +
                            f'printf "%s" "$$" > "{root}/core-pid"\nexec /bin/sleep 60\n')
        core.chmod(0o755)
        provider = scripts / 'provider'
        provider.mkdir()
        _ = (provider / 'host.mjs').write_text(
            f"import {{ writeFileSync }} from 'node:fs'; writeFileSync({json.dumps(str(root / 'provider-started'))}, ''); setInterval(() => {{}}, 1000);\n")
        node = root / 'bin/node'
        _ = node.write_text(f'#!/bin/bash\n: > "{root}/shadow-node-started"\nexit 1\n')
        node.chmod(0o755)

    def run_owner(self, root: Path, env: dict[str, str], worker_pending: bool = False) -> subprocess.CompletedProcess[bytes]:
        (root / 'results').mkdir()
        (root / 'console').mkdir()
        _ = (root / 'console/stdout.log').write_text('stdout')
        _ = (root / 'console/stderr.log').write_text('stderr')
        _ = (root / 'results/fixture1.result.json').write_text('{"code":0}')
        script = r'''source <(sed '/^case ${1:-} in/,$d' "$0")
run=fixture1 wslhome="$TEST_ROOT" RUN_RESULTS="$TEST_ROOT/results" RUN_CONSOLE_DIR="$TEST_ROOT/console"
RUN_SCENARIO=smoke RUN_PLUGINS=fake RUN_STARTED=$SECONDS
HERDR_STAND_APP_COMMIT=fake HERDR_STAND_CORE_COMMIT=fake
owner_pid=$BASHPID
RUN_OWNER=$(python3 "$src/profile/owned-process.py" identity "$owner_pid")
RUN_CGROUP=$(jq -r '.cgroup' <<<"$RUN_OWNER")
RUN_WORKER_IN_FLIGHT=$1
python3() { if [[ $1 == */result.py ]]; then return 0; fi; /usr/bin/python3 "$@"; }
started_core=0
write_teardown_receipt starting 98 'null'
start_fixture fake
while [[ ! -f $TEST_ROOT/core-pid || ! -f $TEST_ROOT/provider-started ]]; do /bin/sleep .02; done
cleanup fixture1
'''
        return subprocess.run(['/bin/bash', '-c', script, str(STAND), str(int(worker_pending))],
                              env=env, capture_output=True, timeout=8)

    def test_fixture_cannot_start_before_owner_authorizes_it(self):
        import signal
        import time
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            self.fixture(root)
            node = root / 'bin/node'
            _ = node.write_text(f'#!/bin/bash\n: > "{root}/provider-started"\nexec /bin/sleep 60\n')
            node.chmod(0o755)
            proc = subprocess.Popen(['/bin/bash', str(root / 'scripts/fixture-wsl.sh'), 'fixture1', 'serve', 'fake'],
                                    env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            try:
                ready = root / 'runs/run-fixture1/runtime/serve-ready'
                deadline = time.monotonic() + 5
                while not ready.exists() and proc.poll() is None and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertTrue(ready.exists())
                identity = cast(ProcessIdentity, json.loads(subprocess.check_output(
                    ['/usr/bin/python3', str(PROCESS), 'identity', str(proc.pid)])))
                rejected = subprocess.run(['/usr/bin/python3', str(PROCESS), 'terminate', str(proc.pid),
                                           str(identity['startTicks'] + 1), identity['cgroup'], str(os.getpid()),
                                           str(root / 'scripts/fixture-wsl.sh')], capture_output=True)
                self.assertNotEqual(rejected.returncode, 0)
                self.assertIsNone(proc.poll())
                self.assertFalse((root / 'provider-started').exists())
                self.assertFalse((root / 'core-pid').exists())
                proc.send_signal(signal.SIGTERM)
                _ = proc.communicate(timeout=5)
                self.assertFalse((root / 'core-pid').exists())
            finally:
                if proc.poll() is None:
                    proc.kill()
                    _ = proc.communicate(timeout=5)

    def test_cancel_after_start_records_uncertainty_and_reaps_fixture(self):
        import signal
        import time
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            self.fixture(root)
            (root / 'results').mkdir()
            (root / 'console').mkdir()
            _ = (root / 'console/stdout.log').write_text('stdout')
            _ = (root / 'console/stderr.log').write_text('stderr')
            script = r'''source <(sed '/^case ${1:-} in/,$d' "$0")
run=fixture1 wslhome="$TEST_ROOT" RUN_RESULTS="$TEST_ROOT/results" RUN_CONSOLE_DIR="$TEST_ROOT/console"
RUN_SCENARIO=smoke RUN_PLUGINS=fake RUN_STARTED=$SECONDS
HERDR_STAND_APP_COMMIT=fake HERDR_STAND_CORE_COMMIT=fake
owner_pid=$BASHPID
RUN_OWNER=$(python3 "$src/profile/owned-process.py" identity "$owner_pid")
RUN_CGROUP=$(jq -r '.cgroup' <<<"$RUN_OWNER")
RUN_WORKER_IN_FLIGHT=1
python3() { if [[ $1 == */result.py ]]; then return 0; fi; /usr/bin/python3 "$@"; }
started_core=0
trap 'cleanup fixture1' EXIT
trap 'exit 143' TERM
write_teardown_receipt starting 98 'null'
start_fixture fake
while :; do /bin/sleep .05; done
'''
            proc = subprocess.Popen(['/bin/bash', '-c', script, str(STAND)], env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
            try:
                core_pid = root / 'core-pid'
                deadline = time.monotonic() + 5
                while not core_pid.exists() and proc.poll() is None and time.monotonic() < deadline:
                    time.sleep(.01)
                self.assertTrue(core_pid.exists())
                receipt_path = root / 'evidence/stand/teardown.json'
                running = cast(dict[str, object], json.loads(receipt_path.read_text()))
                self.assertEqual(running['phase'], 'running')
                self.assertIsNone(running['remaining'])
                self.assertTrue(running['fixturePid'])
                self.assertTrue(running['fixtureStartTicks'])
                proc.send_signal(signal.SIGTERM)
                _, stderr = proc.communicate(timeout=5)
                self.assertEqual(proc.returncode, 98, stderr)
                receipt = cast(dict[str, object], json.loads(receipt_path.read_text()))
                self.assertEqual(receipt['phase'], 'uncertain')
                self.assertTrue(receipt['workerExitUnconfirmed'])
                self.assertEqual(receipt['remaining'], [])
                self.assertFalse(Path('/proc', core_pid.read_text()).exists())
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    _ = proc.communicate(timeout=5)

    def test_observer_accepts_only_owned_child_and_returns_guard_booleans(self):
        env = dict(os.environ, HC_NO_AUTOSTART='1', HC_SOCKET='/private/core.sock', XDG_RUNTIME_DIR='/private',
                   PRIVATE_SENTINEL='never-print-this')
        proc = subprocess.Popen(['/bin/sleep', '60'], env=env)
        try:
            identity = cast(ProcessIdentity, json.loads(subprocess.check_output(
                ['/usr/bin/python3', str(PROCESS), 'identity', str(proc.pid)])))
            args = ['/usr/bin/python3', str(PROCESS), 'observe-core', str(proc.pid), str(os.getpid()),
                    identity['cgroup'], '/usr/bin/sleep', '/private/core.sock', '/private']
            result = subprocess.run(args, capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            receipt = cast(dict[str, object], json.loads(result.stdout))
            self.assertEqual(receipt['pid'], proc.pid)
            self.assertEqual(receipt['guard'], {'HC_NO_AUTOSTART': True, 'HC_SOCKET': True, 'XDG_RUNTIME_DIR': True})
            self.assertNotIn(b'never-print-this', result.stdout)
            args[4] = str(os.getpid() + 1)
            refused = subprocess.run(args, capture_output=True, timeout=5)
            self.assertNotEqual(refused.returncode, 0)
            self.assertNotIn(b'never-print-this', refused.stderr)
            args[4] = str(os.getpid())
            args[5] = identity['cgroup'] + '-other'
            self.assertNotEqual(subprocess.run(args, capture_output=True, timeout=5).returncode, 0)
            args[5] = identity['cgroup']
            args[6] = '/wrong/executable'
            self.assertNotEqual(subprocess.run(args, capture_output=True, timeout=5).returncode, 0)
            args[6] = '/usr/bin/sleep'
            args[7] = '/wrong/socket'
            mismatched = subprocess.run(args, capture_output=True, timeout=5)
            self.assertEqual(mismatched.returncode, 0, mismatched.stderr)
            mismatch_receipt = cast(dict[str, object], json.loads(mismatched.stdout))
            self.assertFalse(cast(dict[str, bool], mismatch_receipt['guard'])['HC_SOCKET'])
        finally:
            proc.terminate()
            _ = proc.wait(timeout=5)

    def test_clients_use_existing_only_and_private_runtime(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            self.fixture(root)
            core = root / 'runs/run-fixture1/core/herdr-core'
            _ = core.write_text('#!/bin/bash\n[[ $HC_NO_AUTOSTART == 1 && $XDG_RUNTIME_DIR == "${HC_SOCKET%/*}" ]]\n')
            core.chmod(0o755)
            for action in ('status', 'connect'):
                result = subprocess.run(['/bin/bash', str(root / 'scripts/fixture-wsl.sh'), 'fixture1', action],
                                        env=env, capture_output=True, timeout=5)
                self.assertEqual(result.returncode, 0, (action, result.stderr))

    def test_owner_reaps_fixture_before_success_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            self.fixture(root)
            result = self.run_owner(root, env)
            self.assertEqual(result.returncode, 0, result.stderr)
            receipt = cast(dict[str, object], json.loads((root / 'evidence/stand/teardown.json').read_text()))
            self.assertEqual(receipt['phase'], 'complete')
            self.assertEqual(receipt['nativeRunId'], 'native-test')
            self.assertEqual(receipt['remaining'], [])
            self.assertTrue((root / 'core-stopped').exists())
            self.assertFalse((root / 'shadow-node-started').exists())
            self.assertEqual(cast(dict[str, object], receipt['owner'])['cgroup'], receipt['cgroup'])
            self.assertFalse(Path('/proc', (root / 'core-pid').read_text()).exists())

    def test_failed_graceful_stop_never_reports_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            env['FAKE_STOP_STATUS'] = '7'
            self.fixture(root)
            result = self.run_owner(root, env)
            self.assertEqual(result.returncode, 98, result.stderr)
            receipt = cast(dict[str, object], json.loads((root / 'evidence/stand/teardown.json').read_text()))
            self.assertEqual(receipt['phase'], 'uncertain')
            self.assertTrue((root / 'runs/run-fixture1/runtime/core-stop-failed').exists())
            self.assertFalse(Path('/proc', (root / 'core-pid').read_text()).exists())

    def test_unconfirmed_worker_exit_fails_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            env = self.environment(root)
            self.fixture(root)
            result = self.run_owner(root, env, worker_pending=True)
            self.assertEqual(result.returncode, 98, result.stderr)
            receipt = cast(dict[str, object], json.loads((root / 'evidence/stand/teardown.json').read_text()))
            self.assertTrue(receipt['workerExitUnconfirmed'])
            self.assertEqual(receipt['phase'], 'uncertain')
            self.assertEqual(cast(dict[str, int], json.loads((root / 'results/fixture1.result.json').read_text()))['code'], 98)

    def test_stale_identity_never_signals_an_unrelated_process(self):
        proc = subprocess.Popen(['/bin/sleep', '60'], start_new_session=True)
        try:
            identity = cast(ProcessIdentity, json.loads(subprocess.check_output(['/usr/bin/python3', str(PROCESS), 'identity', str(proc.pid)])))
            result = subprocess.run(['/usr/bin/python3', str(PROCESS), 'terminate', str(proc.pid),
                                     str(identity['startTicks'] + 1), identity['cgroup'], str(os.getpid()), '/unused'], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIsNone(proc.poll())
        finally:
            proc.terminate()
            _ = proc.wait(timeout=5)

    def test_manual_stop_refuses_unowned_run(self):
        result = subprocess.run(['/bin/bash', str(STAND), 'stop', 'fixture1'], capture_output=True, timeout=5)
        self.assertEqual(result.returncode, 98)


if __name__ == '__main__':
    _ = unittest.main()
