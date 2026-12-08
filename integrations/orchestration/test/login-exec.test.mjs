import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { accessSync, constants } from 'node:fs';
import { chmod, copyFile, mkdir, mkdtemp, readFile, readdir, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const run = promisify(execFile);
const launcher = fileURLToPath(new URL('../login-exec.sh', import.meta.url));
const legacyLauncher = new URL('../launch-shell.sh', import.meta.url);
const fallbackScripts = ['fallback-shell.sh', 'fallback-bash-env.sh'];
const zshStartup = ['.zshenv', '.zprofile', '.zshrc', '.zlogin'];
const probe = `const fs = require('node:fs');
const observed = {
  pid: process.pid, tty: process.stdin.isTTY === true,
  device: fs.readlinkSync('/proc/self/fd/0'), cwd: process.cwd(),
  home: process.env.HOME, path: process.env.PATH,
  login: process.env.TEST_LOGIN, interactive: process.env.TEST_INTERACTIVE,
  launcher: process.env.HERDR_PI_LOGIN_EXEC, shell: process.env.HERDR_PI_LOGIN_SHELL,
  fallbackEnv: Object.keys(process.env).filter(key => key.startsWith('HERDR_FALLBACK_')),
  launchOnly: process.env.TEST_PI_FINAL_DIR,
  argv: process.argv.slice(2),
};
const mode = process.argv.at(-1);
if (mode === 'wait-for-exit' || mode === 'after-exit') {
  if (mode === 'wait-for-exit' && process.env.TEST_PI_FINAL_DIR) {
    process.chdir(process.env.TEST_PI_FINAL_DIR);
    observed.exitCwd = process.cwd();
  }
  const receipt = require('node:path').join(process.env.HOME, mode + '.json');
  fs.writeFileSync(receipt + '.tmp', JSON.stringify(observed));
  fs.renameSync(receipt + '.tmp', receipt);
}
console.log('LAUNCH_PROBE ' + JSON.stringify(observed));
if (mode === 'wait-for-exit') process.stdin.once('data', () => process.exit(0));
`;

// pty.fork gives the launcher both a controlling terminal and a known PID.
// execvp passes argv literally; no test-side shell parses the probe arguments.
const ptyDriver = String.raw`
import errno, json, os, pty, select, signal, sys, time

pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])

output = bytearray()
quit_after_probe = os.environ.get('TEST_LEGACY_EXIT') == '1'
prompt_command = os.environ.get('TEST_PTY_COMMAND')
deadline = time.monotonic() + 5
try:
    while True:
        ready, _, _ = select.select([terminal], [], [], max(0, deadline - time.monotonic()))
        if not ready:
            raise TimeoutError('login launcher did not exit')
        try:
            chunk = os.read(terminal, 4096)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            break
        if not chunk:
            break
        output.extend(chunk)
        if prompt_command and b'__HERDR_FIXTURE_PROMPT__ ' in output:
            os.write(terminal, prompt_command.encode() + b'\n')
            prompt_command = None
        if quit_after_probe and b'LAUNCH_PROBE ' in output:
            os.write(terminal, b'exit\n')
            quit_after_probe = False
finally:
    os.close(terminal)
    if sys.exc_info()[0] is not None:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    _, status = os.waitpid(pid, 0)

print(json.dumps({'pid': pid, 'code': os.waitstatus_to_exitcode(status), 'output': output.decode(errors='replace')}))
`;

function executable(command) {
  for (const dir of (process.env.PATH ?? '').split(path.delimiter).filter(Boolean)) {
    const candidate = path.resolve(dir, command);
    try { accessSync(candidate, constants.X_OK); return candidate; } catch { /* try the next PATH entry */ }
  }
}

const shellProfiles = {
  bash: {
    '.bash_profile': 'shopt -q login_shell && export TEST_LOGIN=loaded\n. "$HOME/.bashrc"\n',
    '.bashrc': '[[ $- == *i* ]] || return\nexport TEST_INTERACTIVE=loaded\nexport PATH="$HOME/bin:$PATH"\ncd "$HOME/profile folder"\nalias fallback-probe="test-node ./fallback-probe.cjs"\n',
  },
  dash: {
    '.profile': 'export TEST_LOGIN=loaded\ncd "$HOME/profile folder"\n',
    '.shrc': 'case $- in *i*) ;; *) return ;; esac\nexport TEST_INTERACTIVE=loaded\nexport PATH="$HOME/bin:$PATH"\nalias fallback-probe="test-node ./fallback-probe.cjs"\n',
  },
  zsh: {
    '.zshenv': 'export ZDOTDIR="$HOME/zsh config"\n',
    'zsh config/.zprofile': '[[ -o login ]] && export TEST_LOGIN=loaded\n',
    'zsh config/.zshrc': 'export TEST_INTERACTIVE=loaded\nexport PATH="$HOME/bin:$PATH"\nalias fallback-probe="test-node ./fallback-probe.cjs"\n',
    'zsh config/.zlogin': 'cd "$HOME/profile folder"\n',
  },
  fish: {
    '.config/fish/config.fish': 'status is-login; and set -gx TEST_LOGIN loaded\nstatus is-interactive; or return\nset -gx TEST_INTERACTIVE loaded\nset -gx PATH "$HOME/bin" $PATH\ncd "$HOME/profile folder"\nfunction fallback-probe; test-node ./fallback-probe.cjs $argv; end\n',
  },
};

async function fixture(t, name, shell) {
  const home = await mkdtemp(path.join(tmpdir(), 'herdr-login-'));
  t.after(() => rm(home, { recursive: true, force: true }));
  const config = path.join(home, '.config');
  const moved = path.join(home, 'profile folder');
  const cwd = path.join(home, 'original folder');
  const finalCwd = path.join(home, "Pi's last folder");
  const cli = path.join(home, 'Pi entrypoint.cjs');
  const bin = path.join(home, 'bin');
  for (const dir of [path.join(config, 'fish'), moved, cwd, finalCwd, bin]) await mkdir(dir, { recursive: true });
  for (const [file, contents] of Object.entries(shellProfiles[name])) {
    const target = path.join(home, file);
    await mkdir(path.dirname(target), { recursive: true });
    await writeFile(target, contents);
  }
  await writeFile(cli, probe);
  await symlink(process.execPath, path.join(bin, 'test-node'));
  await symlink(cli, path.join(moved, 'fallback-probe.cjs'));
  await symlink(cli, path.join(finalCwd, 'fallback-probe.cjs'));
  const env = {
    HOME: home, SHELL: shell, TERM: 'xterm', PATH: '/usr/bin:/bin', LANG: 'C.UTF-8',
    XDG_CONFIG_HOME: config, XDG_DATA_HOME: path.join(home, 'data'), XDG_CACHE_HOME: path.join(home, 'cache'),
    ...(name === 'dash' ? { ENV: '$HOME/.shrc' } : {}),
  };
  return { home, cwd, moved, finalCwd, cli, bin, env, shell };
}

async function stageFallbackRevision(home) {
  const revision = path.join(home, 'app $(printf revision)');
  await mkdir(revision);
  for (const script of fallbackScripts) {
    await copyFile(new URL('../' + script, import.meta.url), path.join(revision, script));
  }
  for (const rc of zshStartup) {
    await copyFile(new URL('../fallback-zsh-rc.sh', import.meta.url), path.join(revision, rc));
  }
  return path.join(revision, 'fallback-shell.sh');
}

function launchArgv(fixture, args, node = process.execPath, cli = fixture.cli) {
  return ['/bin/sh', launcher, fixture.shell, node, cli, ...args];
}

async function launch(fixture, args, node, cli) {
  const { stdout } = await run(executable('python3'), ['-c', ptyDriver, ...launchArgv(fixture, args, node, cli)], {
    cwd: fixture.cwd, env: fixture.env, timeout: 10_000,
  });
  return JSON.parse(stdout);
}

function readProbe(output) {
  const match = output.match(/(?:^|\r?\n)LAUNCH_PROBE (\{[^\r\n]*\})/);
  assert.ok(match, output);
  return JSON.parse(match[1]);
}

function checkLaunch(result, fixture, cwd, argv) {
  assert.equal(result.code, 0, result.output);
  const observed = readProbe(result.output);
  assert.equal(observed.pid, result.pid, 'Pi must replace the launcher at the PTY root');
  assert.equal(observed.tty, true);
  assert.equal(observed.cwd, cwd);
  assert.equal(observed.home, fixture.home);
  assert.equal(observed.path.split(path.delimiter)[0], fixture.bin);
  assert.equal(observed.login, 'loaded');
  assert.equal(observed.interactive, 'loaded');
  assert.equal(observed.launcher, launcher);
  assert.equal(observed.shell, fixture.shell);
  assert.deepEqual(observed.argv, argv);
}

// The launcher exits with Pi. Only Core can turn that exit into a new shell in the same PTY.
const coreBinary = process.env.HERDR_LOGIN_TEST_CORE;
function rpc(socketPath, method, params) {
  return new Promise((resolve, reject) => {
    const socket = createConnection(socketPath);
    socket.setEncoding('utf8');
    socket.setTimeout(5000, () => socket.destroy(new Error(`${method} timed out`)));
    socket.once('error', reject);
    socket.once('close', () => reject(new Error(`${method} closed without a reply`)));
    socket.once('connect', () => socket.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }) + '\n'));
    let output = '';
    socket.on('data', chunk => {
      output += chunk;
      const end = output.indexOf('\n');
      if (end < 0) return;
      try {
        const { result, error } = JSON.parse(output.slice(0, end));
        if (error) reject(new Error(`${method}: ${JSON.stringify(error)}`));
        else resolve(result);
      } catch (error) {
        reject(error);
      } finally {
        socket.destroy();
      }
    });
  });
}

async function eventually(description, observe) {
  const deadline = Date.now() + 5000;
  do {
    const value = await observe();
    if (value) return value;
    await delay(50);
  } while (Date.now() < deadline);
  throw new Error(description + ' did not happen within five seconds');
}

function receipt(home, name) {
  return readFile(path.join(home, name + '.json'), 'utf8').then(JSON.parse, error => {
    if (error.code !== 'ENOENT') throw error;
  });
}

for (const name of Object.keys(shellProfiles)) {
  const shell = executable(name);
  const shellSkip = process.platform !== 'linux' ? 'requires a Linux PTY' : !shell ? `${name} is unavailable` : false;
  const skip = shellSkip || (!executable('python3') && 'requires Python pty.fork');
  test(`${name}: login profile supplies the environment and Pi replaces the PTY root`, { skip }, async t => {
    const f = await fixture(t, name, shell);
    const argv = ['--', 'a space', '"double" and \'single\'', 'a\\b', '$HOME * ? [abc]', 'line\nnext', '', 'café'];
    checkLaunch(await launch(f, argv), f, f.moved, argv);
  });

  test(`${name}: saved sessions keep their folder, but an unsaved recovery uses the profile's cd`, { skip }, async t => {
    const f = await fixture(t, name, shell);
    const recovery = ['--herdr-workflow-recovery'];
    const saved = ['--session', path.join(f.home, 'saved session.jsonl')];
    for (const argv of [saved, [...saved, ...recovery]]) {
      checkLaunch(await launch(f, argv), f, f.cwd, argv);
    }
    checkLaunch(await launch(f, recovery), f, f.moved, recovery);
  });

  test(`${name}: an older Core's shell-hosted Previous sessions retains its saved folder`, { skip }, async t => {
    const f = await fixture(t, name, shell);
    const argv = ['--session', path.join(f.home, 'saved session.jsonl'), '--herdr-shell-hosted'];
    const script = await readFile(legacyLauncher, 'utf8');
    const { stdout } = await run(executable('python3'), [
      '-c', ptyDriver, '/bin/sh', '-c', script, 'sh', process.execPath, f.cli, ...argv,
    ], { cwd: f.cwd, env: { ...f.env, TEST_LEGACY_EXIT: '1' }, timeout: 10_000 });
    const result = JSON.parse(stdout), observed = readProbe(result.output);
    assert.equal(result.code, 0, result.output);
    assert.notEqual(observed.pid, result.pid, 'Pi stays a foreground child on an older Core');
    assert.equal(observed.tty, true);
    assert.equal(observed.cwd, f.cwd);
    assert.equal(observed.login, 'loaded');
    assert.equal(observed.interactive, 'loaded');
    assert.deepEqual(observed.argv, argv);
  });

  test(`${name}: a missing Node or Pi fails at the PTY root`, { skip }, async t => {
    const f = await fixture(t, name, shell);
    const missingNode = path.join(f.home, 'missing-node');
    const missingCli = path.join(f.home, 'missing-pi.cjs');
    for (const [node, cli, missing] of [[missingNode, f.cli, missingNode], [process.execPath, missingCli, missingCli]]) {
      const result = await launch(f, [], node, cli);
      assert.ok(result.code > 0, result.output);
      assert.ok(result.output.includes(missing), result.output);
      assert.doesNotMatch(result.output, /LAUNCH_PROBE/);
    }
  });

  for (const saved of [false, true]) {
    test(`${name}: Core starts a working login shell in the same PTY and folder when ${saved ? 'saved' : 'new'} Pi exits`, {
      skip: shellSkip || (!coreBinary && 'set HERDR_LOGIN_TEST_CORE to a Linux Core with exit_fallback'),
    }, async t => {
      assert.ok(path.isAbsolute(coreBinary), 'HERDR_LOGIN_TEST_CORE must be an absolute path');
      const f = await fixture(t, name, shell);
      const args = saved ? ['--session', path.join(f.home, 'saved session.jsonl')] : [];
      const runtime = path.join(f.home, 'run');
      const session = path.basename(f.home);
      await mkdir(runtime);
      const fallback = await stageFallbackRevision(f.home);
      const env = {
        ...f.env, XDG_RUNTIME_DIR: runtime, XDG_STATE_HOME: path.join(f.home, 'state'),
        HC_SESSION: session, HC_SETTLE_MS: '0',
      };
      const hc = args => run(coreBinary, ['--json', ...args], { cwd: f.cwd, env, timeout: 5000 }).then(({ stdout }) => JSON.parse(stdout));
      const socket = path.join(runtime, 'herdr-core', session + '.sock');
      try {
        await hc(['server', 'start']);
        const root = await rpc(socket, 'terminal.run', {
          argv: launchArgv(f, [...args, 'wait-for-exit']), cwd: f.cwd, keep: true, bg: true,
          ...(saved ? { env: { TEST_PI_FINAL_DIR: f.finalCwd } } : {}),
          exit_fallback: { argv: ['/bin/sh', fallback, shell], env_policy: 'login' },
        });
        const first = await eventually('Pi startup', () => receipt(f.home, 'wait-for-exit'));
        assert.equal(first.pid, root.pid);
        assert.equal(first.tty, true);
        assert.equal(first.cwd, saved ? f.cwd : f.moved);
        if (saved) assert.equal(first.exitCwd, f.finalCwd);
        await rpc(socket, 'terminal.exit_fallback', { terminal: root.address });
        await hc(['send', root.address, 'exit-now']);
        const replacement = await eventually('Core shell fallback', async () => {
          const record = await hc(['get', root.address]);
          return record.exit_fallback_started && record;
        });
        assert.equal(replacement.address, root.address);
        assert.notEqual(replacement.pid, root.pid);
        assert.equal(replacement.state, 'live');
        assert.deepEqual(replacement.exit_fallback_started, { previous_pid: root.pid, exit: { code: 0, signal: null } });
        await hc(['send', root.address, 'fallback-probe after-exit']);
        const after = await eventually('typed command in the fallback shell', () => receipt(f.home, 'after-exit'));
        assert.equal(after.tty, true);
        assert.equal(after.device, first.device);
        assert.equal(after.cwd, saved ? f.finalCwd : f.moved);
        assert.equal(after.home, first.home);
        assert.equal(after.path.split(path.delimiter)[0], f.bin);
        assert.equal(after.login, 'loaded');
        assert.equal(after.interactive, 'loaded');
        assert.equal(after.launcher, undefined);
        assert.equal(after.shell, undefined);
        assert.deepEqual(after.fallbackEnv, []);
        assert.equal(after.launchOnly, undefined);
      } finally {
        await hc(['server', 'stop']);
      }
    });
  }
}
async function observeFallbackPrompt(f, fallback, wrap = argv => argv, command = 'fallback-probe after-exit') {
  const argv = wrap([executable('python3'), '-c', ptyDriver, '/bin/sh', fallback, f.shell]);
  const { stdout } = await run(argv[0], argv.slice(1), {
    cwd: f.finalCwd,
    env: { ...f.env, TEST_PTY_COMMAND: command, TEST_LEGACY_EXIT: '1' },
    timeout: 10_000,
  });
  const result = JSON.parse(stdout);
  assert.equal(result.code, 0, result.output);
  const observed = readProbe(result.output);
  assert.equal(observed.tty, true);
  assert.deepEqual(observed.fallbackEnv, [], 'startup-only environment must not survive at the prompt');
  return observed;
}

const dash = executable('dash');
test('Dash honors the ENV chosen by the login profile', {
  skip: process.platform !== 'linux' || !dash || !executable('python3'),
}, async t => {
  const f = await fixture(t, 'dash', dash);
  await writeFile(path.join(f.home, '.profile'), shellProfiles.dash['.profile'] + "export ENV='\$HOME/second shrc'\n");
  await writeFile(path.join(f.home, 'second shrc'), shellProfiles.dash['.shrc'] +
    "export TEST_INTERACTIVE=from-profile-env\nPS1='__HERDR_FIXTURE_PROMPT__ '\n");
  const observed = await observeFallbackPrompt(f, await stageFallbackRevision(f.home));
  assert.equal(observed.interactive, 'from-profile-env');
  assert.equal(observed.cwd, f.finalCwd);
});

const zsh = executable('zsh');
const unshare = executable('unshare');
const mount = executable('mount');
// To exercise a system zshenv without changing the machine, mount a private
// /etc over the real one in a user/mount namespace. Opt-in where permitted.
const runSystemZshenv = process.env.HERDR_LOGIN_TEST_ZSHENV === '1';
const recordZshFds = `
if [[ -e /proc/$$/fd/9 ]]; then shell_fd=present; else shell_fd=absent; fi
/bin/sh -c 'if [ -e /proc/$$/fd/9 ]; then printf present; else printf absent; fi'
printf ' %s\\n' "$shell_fd"
`;
for (const startup of ['ordinary', 'redirected ZDOTDIR', 'RCS disabled']) {
  test(`Zsh system startup (${startup}) and prompt never inherit a bootstrap fd`, {
    skip: process.platform !== 'linux' || !zsh || !unshare || !mount || !executable('python3') ||
      (!runSystemZshenv && 'set HERDR_LOGIN_TEST_ZSHENV=1 on Linux allowing private user/mount namespaces'),
  }, async t => {
    const f = await fixture(t, 'zsh', zsh);
    const sharedTmp = path.join(f.home, 'shared tmp');
    await mkdir(sharedTmp);
    await chmod(sharedTmp, 0o777);
    f.env.TMPDIR = sharedTmp;
    const etc = path.join(f.home, 'fixture-etc');
    await mkdir(path.join(etc, 'zsh'), { recursive: true });
    const nativeStartup = startup === 'redirected ZDOTDIR'
      ? 'export ZDOTDIR="$HOME/redirected zsh"\n'
      : startup === 'RCS disabled' ? 'unsetopt RCS\n' : '';
    const global = `{ ${recordZshFds} } > "$HOME/global-fds"\n${nativeStartup}PROMPT='__HERDR_FIXTURE_PROMPT__ '\n`;
    for (const relativePath of ['zshenv', 'zsh/zshenv']) await writeFile(path.join(etc, relativePath), global);
    const redirected = path.join(f.home, 'redirected zsh');
    await mkdir(redirected);
    for (const rc of ['.zprofile', '.zshrc', '.zlogin']) {
      await writeFile(path.join(redirected, rc), shellProfiles.zsh['zsh config/' + rc] +
        (rc === '.zshrc' ? 'export TEST_INTERACTIVE=from-system-zdotdir\n' : ''));
    }
    const command = `{ ${recordZshFds.trim().replaceAll('\n', '; ')}; } > "$HOME/prompt-fds"; "$HOME/bin/test-node" "$HOME/Pi entrypoint.cjs"`;
    const runInFixture = argv => [
      unshare, '--user', '--map-root-user', '--mount', '--propagation', 'private',
      '/bin/sh', '-c', '"$1" --bind "$2" /etc || exit; shift 2; exec "$@"', 'test-zshenv',
      mount, etc, ...argv,
    ];
    const fallback = await stageFallbackRevision(f.home);
    const observed = await observeFallbackPrompt(f, fallback, runInFixture, command);
    for (const phase of ['global', 'prompt']) {
      assert.equal((await readFile(path.join(f.home, phase + '-fds'), 'utf8')).trim(), 'absent absent',
        `${phase} startup shell and its child must not inherit fd 9`);
    }
    assert.equal(observed.interactive, startup === 'ordinary' ? 'loaded'
      : startup === 'redirected ZDOTDIR' ? 'from-system-zdotdir' : undefined);
    assert.equal(observed.cwd, startup === 'redirected ZDOTDIR' ? f.moved : f.finalCwd);
    assert.deepEqual(await readdir(sharedTmp), []);
    const metadata = async () => (await readdir(f.home)).filter(name => name.startsWith('.zsh-startup.'));
    if (startup !== 'ordinary') {
      const leftovers = await metadata();
      assert.equal(leftovers.length, 1, 'a skipped user rc leaves one private receipt');
      const leftover = path.join(f.home, leftovers[0]);
      assert.equal((await stat(leftover)).mode & 0o777, 0o700);
      assert.equal((await stat(path.join(leftover, 'state'))).mode & 0o777, 0o600);
      // The old shell has exited. The next normal startup reaps its receipt.
      for (const relativePath of ['zshenv', 'zsh/zshenv']) {
        await writeFile(path.join(etc, relativePath), "PROMPT='__HERDR_FIXTURE_PROMPT__ '\n");
      }
      await observeFallbackPrompt(f, fallback, runInFixture, command);
    }
    assert.deepEqual(await metadata(), [], 'the normal startup consumes its receipt');
  });
}
