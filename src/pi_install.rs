//! Install the app's bundled, dependency-free Pi extension on the machine that
//! runs Pi. All payload bytes travel through machine.exec stdin, never shell
//! source. Call ensure off the UI thread before a Pi launch.

use crate::hc::Core;
use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const FILES: &[(&str, &str)] = &[
    (
        "package.json",
        include_str!("../integrations/orchestration/package.json"),
    ),
    (
        "index.ts",
        include_str!("../integrations/orchestration/index.ts"),
    ),
    (
        "client.mjs",
        include_str!("../integrations/orchestration/client.mjs"),
    ),
    (
        "ownership.mjs",
        include_str!("../integrations/orchestration/ownership.mjs"),
    ),
    (
        "rpc-owner.mjs",
        include_str!("../integrations/orchestration/rpc-owner.mjs"),
    ),
    (
        "recovery.mjs",
        include_str!("../integrations/orchestration/recovery.mjs"),
    ),
    (
        "orchestration.mjs",
        include_str!("../integrations/orchestration/orchestration.mjs"),
    ),
    (
        "ipc.mjs",
        include_str!("../integrations/orchestration/ipc.mjs"),
    ),
    (
        "pi-watchdog.mjs",
        include_str!("../integrations/orchestration/pi-watchdog.mjs"),
    ),
    (
        "inspect.mjs",
        include_str!("../integrations/orchestration/inspect.mjs"),
    ),
    (
        "pending.mjs",
        include_str!("../integrations/orchestration/pending.mjs"),
    ),
    (
        "sleep-hold.mjs",
        include_str!("../integrations/orchestration/sleep-hold.mjs"),
    ),
    (
        "request.mjs",
        include_str!("../integrations/orchestration/request.mjs"),
    ),
    (
        "workflow-prompt.mjs",
        include_str!("../integrations/orchestration/workflow-prompt.mjs"),
    ),
    (
        "resume.mjs",
        include_str!("../integrations/orchestration/resume.mjs"),
    ),
    (
        "recovery-record.mjs",
        include_str!("../integrations/orchestration/recovery-record.mjs"),
    ),
    (
        "interrupted-turn.mjs",
        include_str!("../integrations/orchestration/interrupted-turn.mjs"),
    ),
    (
        "pi-capability-probe.mjs",
        include_str!("../integrations/orchestration/pi-capability-probe.mjs"),
    ),
    (
        "pane-handoff.mjs",
        include_str!("../integrations/orchestration/pane-handoff.mjs"),
    ),
    (
        "pane-switch-causes.mjs",
        include_str!("../integrations/orchestration/pane-switch-causes.mjs"),
    ),
    (
        "pane-switch-request.mjs",
        include_str!("../integrations/orchestration/pane-switch-request.mjs"),
    ),
    (
        "pane-input-fence.mjs",
        include_str!("../integrations/orchestration/pane-input-fence.mjs"),
    ),
    (
        "launch-shell.sh",
        include_str!("../integrations/orchestration/launch-shell.sh"),
    ),
    (
        "login-exec.sh",
        include_str!("../integrations/orchestration/login-exec.sh"),
    ),
    (
        "fallback-shell.sh",
        include_str!("../integrations/orchestration/fallback-shell.sh"),
    ),
    (
        "fallback-bash-env.sh",
        include_str!("../integrations/orchestration/fallback-bash-env.sh"),
    ),
];
/// Revision of the exact bundled payload, also computed by the installer.
pub(crate) fn orchestration_revision() -> &'static str {
    use sha2::{Digest, Sha256};
    static REVISION: OnceLock<String> = OnceLock::new();
    REVISION.get_or_init(|| {
        let payload = serde_json::to_vec(FILES).expect("bundled extension files serialize");
        format!("{:x}", Sha256::digest(payload))
    })
}
const PREFIX: &str = "herdr-pi-install:";
const INSTALLER: &str = r###"
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { createHash, randomUUID } = require('node:crypto');
const { setTimeout: delay } = require('node:timers/promises');
const files = JSON.parse(Buffer.from('__HERDR_FILES_BASE64__', 'base64').toString('utf8'));
const features = __HERDR_FEATURES_JSON__;
const marker = '.herdr-managed.json';
const owner = 'herdr-app';
const readJson = async file => JSON.parse(await fs.readFile(file, 'utf8'));
const optionalStat = async file => {
  try { return await fs.lstat(file); } catch (error) { if (error.code === 'ENOENT') return undefined; throw error; }
};
// BEGIN_PI_RUNTIME_DISCOVERY
async function discoverPiRuntime(searchPath = process.env.PATH || '', platform = process.platform, extra) {
  const packageName = '@earendil-works/pi-coding-agent';
  const standard = extra ?? [path.dirname(process.execPath), path.join(os.homedir(), '.local', 'bin'), path.join(os.homedir(), '.npm-global', 'bin'), ...(platform === 'win32' && process.env.APPDATA ? [path.join(process.env.APPDATA, 'npm')] : [])];
  const directories = [...new Set([...searchPath.split(platform === 'win32' ? ';' : ':'), ...standard].filter(Boolean))];
  const names = platform === 'win32' ? ['pi.exe', 'pi.cmd', 'pi.ps1', 'pi'] : ['pi'];
  const nodeScript = async file => {
    const handle = await fs.open(file, 'r');
    let header;
    try { const bytes = Buffer.alloc(512); const result = await handle.read(bytes, 0, bytes.length, 0); header = bytes.subarray(0, result.bytesRead).toString('utf8'); }
    finally { await handle.close(); }
    if (!/^#![^\r\n]*\bnode(?:\.exe)?(?:\s|$)/.test(header)) throw new Error('The pi command is not a Node.js CLI; use the supported Pi npm installation before launching it from Herdr');
    return { launch: [process.execPath, await fs.realpath(file)] };
  };
  const fromPackage = async directory => {
    let metadata;
    try { metadata = JSON.parse(await fs.readFile(path.join(directory, 'package.json'), 'utf8')); }
    catch (error) { if (error.code === 'ENOENT' || error.code === 'ENOTDIR') return undefined; throw error; }
    if (metadata.name !== packageName) return undefined;
    const bin = typeof metadata.bin === 'string' ? metadata.bin : metadata.bin?.pi;
    if (typeof bin !== 'string' || !bin) throw new Error('The installed Pi package has no pi entrypoint');
    const cli = path.resolve(directory, bin), relative = path.relative(directory, cli);
    if (relative.startsWith('..') || path.isAbsolute(relative)) throw new Error('The installed Pi entrypoint is outside its package');
    return nodeScript(cli);
  };
  for (const directory of directories) for (const name of names) {
    const command = path.join(directory, name);
    try {
      let stat;
      try { stat = await fs.stat(command); } catch (error) { if (error.code === 'ENOENT' || error.code === 'ENOTDIR') continue; throw error; }
      if (!stat.isFile()) continue;
      if (/\.(?:cmd|ps1)$/i.test(name)) {
        const shim = (await fs.readFile(command, 'utf8')).replaceAll('\\', '/');
        // The pi.dev installer puts its shims in bin/ and the active release in install/.
        const managed = name === 'pi.cmd' ? shim.includes('"%~dp0pi-launcher.js"') : shim.includes('Join-Path $basedir "pi-launcher.js"');
        if (managed) {
          const launcher = path.join(directory, 'pi-launcher.js');
          if (!(await fs.stat(launcher)).isFile()) throw new Error(`Managed Pi launcher is not a file: ${launcher}`);
          const install = path.resolve(directory, '..', 'install');
          const current = path.join(install, 'current-version');
          const version = (await fs.readFile(current, 'utf8')).trim();
          if (!/^[0-9A-Za-z._+-]+$/.test(version) || version === '.' || version === '..') throw new Error(`Managed Pi current-version is invalid: ${current}`);
          const result = await fromPackage(path.join(install, 'releases', version, 'node_modules', ...packageName.split('/')));
          if (!result) throw new Error(`The managed Pi release ${version} has no supported package in ${install}`);
          return result;
        }
        if (!shim.includes(packageName)) throw new Error('The pi command does not name the supported Pi npm package');
        const result = await fromPackage(path.join(directory, 'node_modules', ...packageName.split('/')));
        if (!result) throw new Error('The Pi npm shim has no installed package beside it');
        return result;
      }
      const resolved = await fs.realpath(command);
      let parent = path.dirname(resolved);
      for (let level = 0; level < 8; level++) {
        const result = await fromPackage(parent);
        if (result) return result;
        const next = path.dirname(parent);
        if (next === parent) break;
        parent = next;
      }
      return await nodeScript(resolved);
    } catch (error) { return { launchError: `Cannot launch Pi directly: ${error.message}` }; }
  }
  return { launchError: 'Pi is not installed on this machine or is not on its PATH; install the Pi npm package and reconnect the machine' };
}
// END_PI_RUNTIME_DISCOVERY
(async () => {
  if (!Array.isArray(files) || !files.length || files.some(item => !Array.isArray(item) || item.length !== 2 || typeof item[0] !== 'string' || !/^[a-zA-Z0-9_.-]+$/.test(item[0]) || ['.', '..', marker].includes(item[0]) || typeof item[1] !== 'string') || new Set(files.map(item => item[0])).size !== files.length) throw new Error('Invalid bundled Pi resources');
  const revision = createHash('sha256').update(JSON.stringify(files)).digest('hex');
  const runtime = await discoverPiRuntime();
  const configured = process.env.PI_CODING_AGENT_DIR;
  const agent = configured ? path.resolve(configured === '~' ? os.homedir() : configured.startsWith('~/') || configured.startsWith('~\\') ? path.join(os.homedir(), configured.slice(2)) : configured) : path.join(os.homedir(), '.pi', 'agent');
  const extensions = path.join(agent, 'extensions');
  const target = path.join(extensions, 'herdr-orchestration');
  const revisions = path.join(agent, 'herdr-orchestration-revisions');
  const snapshot = path.join(revisions, revision);
  // Preserve the selected spelling (e.g. /bin/sh rather than its symlink
  // target). The shell can use it to pick its startup mode.
  let interactive;
  if (process.platform === 'linux' && typeof process.execve === 'function') {
    const configuredShell = process.env.SHELL;
    const shell = configuredShell?.startsWith('/') ? configuredShell : '/bin/sh';
    try {
      await fs.access(shell, require('node:fs').constants.X_OK);
      interactive = {
        launcher: path.join(snapshot, 'login-exec.sh'),
        fallback: path.join(snapshot, 'fallback-shell.sh'),
        shell,
      };
    } catch { /* Leave the existing launcher in use when this shell is not executable. */ }
  }
  const entrypoint = `export { default } from "../../herdr-orchestration-revisions/${revision}/index.ts";\n`;
  const lock = path.join(agent, '.herdr-orchestration-install.lock');
  const token = randomUUID();
  const stage = path.join(agent, `.herdr-orchestration-stage-${token}`);
  const entryStage = path.join(agent, `.herdr-orchestration-entry-${token}.ts`);
  await fs.mkdir(extensions, { recursive: true });
  let held = false;
  const deadline = Date.now() + 20000;
  while (!held) {
    try {
      const handle = await fs.open(lock, 'wx', 0o600);
      try { await handle.writeFile(JSON.stringify({ owner, token, at: Date.now() })); held = true; }
      finally { await handle.close(); }
    } catch (error) {
      if (error.code !== 'EEXIST') throw error;
      // Never unlink an expired lock: another waiter may already have
      // replaced the lock we read with its own active installation.
      let previous;
      try { previous = await readJson(lock); } catch { /* A writer may still be filling the lock. */ }
      if (previous?.owner === owner && typeof previous.token === 'string' && Number.isFinite(previous.at) && Date.now() - previous.at > 120000) {
        throw new Error(`Pi extension installation lock has expired at ${lock}; verify that no Herdr installer is running on this machine, then remove this lock manually and retry`);
      }
      if (Date.now() > deadline) throw new Error('Another Pi extension installation is still running; try again after it finishes');
      await delay(100);
    }
  }
  try {
    const featurePath = path.join(agent, 'herdr-features.json');
    let previous, missing = false;
    try { previous = await readJson(featurePath); }
    catch (error) { if (error.code === 'ENOENT') missing = true; }
    const valid = previous?.version === 1 && typeof previous.usage === 'boolean' && Number.isFinite(previous.usageSince) && previous.usageSince >= 0;
    const usageSince = valid ? (!previous.usage && features.usage ? Date.now() : previous.usageSince) : missing ? 0 : Date.now();
    const featureStage = path.join(agent, `.herdr-features-${token}.json`);
    try {
      await fs.writeFile(featureStage, JSON.stringify({ version: 1, ...features, usageSince }), { mode: 0o600, flag: 'wx' });
      await fs.rename(featureStage, featurePath);
    } finally { await fs.rm(featureStage, { force: true }); }

    const existing = await optionalStat(target);
    const entry = path.join(target, 'index.ts');
    let currentEntry;
    if (existing) {
      if (!existing.isDirectory() || existing.isSymbolicLink()) throw new Error(`Refusing to replace an unmanaged Pi extension at ${target}`);
      let metadata;
      try { metadata = await readJson(path.join(target, marker)); } catch { /* Missing metadata means this is not our directory. */ }
      if (metadata?.owner !== owner || !Array.isArray(metadata.files) || metadata.files.some(name => typeof name !== 'string' || !/^[a-zA-Z0-9_.-]+$/.test(name))) throw new Error(`Refusing to replace an unmanaged Pi extension at ${target}`);
      const allowed = new Set([...metadata.files, marker]);
      if ((await fs.readdir(target)).some(name => !allowed.has(name))) throw new Error(`The managed Pi extension contains personal files; move them out of ${target} before updating`);
      const stat = await optionalStat(entry);
      if (stat?.isFile()) currentEntry = await fs.readFile(entry, 'utf8');
    }

    // Pi caches native ESM dependencies by URL, including across /reload.
    // Publish the entire graph at a new path outside extension discovery.
    // Keep old snapshots: live Pis and their published IPC routes still use them.
    await fs.mkdir(revisions, { recursive: true, mode: 0o700 });
    if (!(await fs.lstat(revisions)).isDirectory()) throw new Error(`Not a Pi extension revision directory: ${revisions}`);
    const installed = await optionalStat(snapshot);
    if (installed) {
      if (!installed.isDirectory() || (await fs.readdir(snapshot)).length !== files.length) throw new Error(`Invalid Pi extension revision at ${snapshot}`);
      for (const [name, content] of files) {
        const file = path.join(snapshot, name);
        if (!(await optionalStat(file))?.isFile() || await fs.readFile(file, 'utf8') !== content) throw new Error(`Invalid Pi extension revision file at ${file}`);
      }
    } else {
      await fs.mkdir(stage, { mode: 0o700 });
      for (const [name, content] of files) await fs.writeFile(path.join(stage, name), content, { mode: 0o600, flag: 'wx' });
      await fs.rename(stage, snapshot);
    }

    // Do not touch the flat helper files left by pre-snapshot installers.
    // An already running Pi can still import them by their original paths.
    const changed = currentEntry !== entrypoint;
    if (!existing) {
      await fs.mkdir(stage, { mode: 0o700 });
      await fs.writeFile(path.join(stage, 'index.ts'), entrypoint, { mode: 0o600, flag: 'wx' });
      await fs.writeFile(path.join(stage, marker), JSON.stringify({ owner, files: ['index.ts'] }), { mode: 0o600, flag: 'wx' });
      await fs.rename(stage, target);
    } else if (changed) {
      await fs.writeFile(entryStage, entrypoint, { mode: 0o600, flag: 'wx' });
      await fs.rename(entryStage, entry);
    }
    process.stdout.write('\nherdr-pi-install:' + JSON.stringify({ state: 'ready', path: target, revision, changed, interactive, ...runtime, node: process.execPath, request: path.join(snapshot, 'request.mjs') }) + '\n');
  } finally {
    try {
      await fs.rm(stage, { recursive: true, force: true });
      await fs.rm(entryStage, { force: true });
    } finally {
      if (held) {
        let current;
        try { current = await readJson(lock); } catch { /* Leave an unknown lock alone. */ }
        if (current?.token === token) await fs.unlink(lock);
      }
    }
  }
})().catch(error => { console.error(error.message); process.exitCode = 1; });
"###;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
struct Features {
    workflow: bool,
    usage: bool,
}
static FEATURES: Mutex<Features> = Mutex::new(Features { workflow: true, usage: true });
/// Set the switches for subsequent machine installs; return whether either changed.
pub fn configure(person: &crate::settings::Person) -> bool {
    let next = Features { workflow: person.workflow_enabled, usage: person.usage_enabled };
    let mut current = FEATURES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = *current != next;
    *current = next;
    changed
}
fn features() -> Features {
    *FEATURES.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
#[derive(Default)]
struct Install {
    state: Mutex<State>,
    changed: Condvar,
}
#[derive(Default)]
enum State {
    #[default]
    Pending,
    Installing { recovery_node: Option<String>, request_helper: Option<String> },
    Ready {
        features: Features,
        receipt: Value,
        at: Instant,
    },
    Failed {
        features: Features,
        error: String,
        at: Instant,
    },
}
impl State {
    fn recovery_node(&self) -> Option<&str> {
        match self {
            Self::Ready { receipt, .. } => receipt["node"].as_str().filter(|path| !path.is_empty()),
            Self::Installing { recovery_node, .. } => recovery_node.as_deref(),
            _ => None,
        }
    }
    fn request_helper(&self) -> Option<&str> {
        match self {
            Self::Ready { receipt, .. } => receipt["request"].as_str().filter(|path| !path.is_empty()),
            Self::Installing { request_helper, .. } => request_helper.as_deref(),
            _ => None,
        }
    }
}
static INSTALLS: OnceLock<Mutex<HashMap<Option<String>, Arc<Install>>>> = OnceLock::new();
// Keep verified prefixes while a later disk refresh is in flight; otherwise a
// queued UI launch could accidentally regain a shell wrapper during refresh.
static RUNTIMES: OnceLock<Mutex<Vec<Vec<String>>>> = OnceLock::new();
// Headless broker launches are direct roots too, but are not Pi CLI commands.
static HEADLESS_RUNTIMES: OnceLock<Mutex<Vec<(Option<String>, Vec<String>)>>> = OnceLock::new();
static LOGIN_LAUNCHES: OnceLock<Mutex<Vec<(Option<String>, LoginExec)>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
struct LoginExec {
    launcher: String,
    fallback: String,
    shell: String,
}

impl LoginExec {
    fn prefix(&self) -> [&str; 3] { ["/bin/sh", &self.launcher, &self.shell] }
}

/// A direct launch needs the target Core's fallback and recovery capabilities.
pub fn launch_interactive(core: &Core, on: Option<&str>, args: Vec<String>) -> Result<Vec<String>, String> {
    let receipt = ensure(core, on)?;
    let supported = match on {
        Some(name) => crate::hc::peer_supports_login_exit_fallback(core, name),
        None => core.supports_login_exit_fallback(),
    };
    interactive_argv(&receipt, on, args, supported)
}

fn interactive_argv(receipt: &Value, on: Option<&str>, args: Vec<String>, supports_fallback: bool) -> Result<Vec<String>, String> {
    let mut argv = runtime_argv(receipt)?;
    argv.extend(args);
    if supports_fallback
        && let Ok(launch) = serde_json::from_value::<LoginExec>(receipt["interactive"].clone())
    {
        let command = launch.prefix().into_iter().map(str::to_owned).chain(argv).collect();
        let mut launches = LOGIN_LAUNCHES.get_or_init(Mutex::default)
            .lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = (on.map(str::to_owned), launch);
        if !launches.contains(&entry) { launches.push(entry); }
        return Ok(command);
    }
    if argv[0].starts_with('/') {
        argv.push("--herdr-shell-hosted".into());
        argv = crate::remote_shell::launch(argv);
    }
    Ok(argv)
}

/// Recognize only a launcher verified on this target.
pub fn login_exit_shell(argv: &[String], on: Option<&str>) -> Option<Vec<String>> {
    let launches = LOGIN_LAUNCHES.get()?.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (prefix, command) = argv.split_at_checked(3)?;
    launches.iter().find(|(target, launch)| target.as_deref() == on && prefix == launch.prefix() && is_direct_pi(command))
        .map(|(_, launch)| vec!["/bin/sh".into(), launch.fallback.clone(), launch.shell.clone()])
}
pub(crate) fn remember_runtime(receipt: &Value) {
    if let Ok(argv) = runtime_argv(receipt) {
        let mut runtimes = RUNTIMES
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !runtimes.contains(&argv) {
            runtimes.push(argv);
        }
    }
}

fn entry(on: Option<&str>) -> Arc<Install> {
    INSTALLS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(on.map(str::to_owned))
        .or_default()
        .clone()
}

/// The drawer uses this to show installation failures without blocking the UI.
pub fn status(on: Option<&str>) -> Value {
    let install = entry(on);
    let state = install
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match &*state {
        State::Pending => json!({ "state": "pending" }),
        State::Installing { .. } => json!({ "state": "installing" }),
        State::Ready { receipt, .. } => {
            let mut receipt = receipt.clone();
            if let Some(fields) = receipt.as_object_mut() { fields.remove("request"); }
            receipt
        }
        State::Failed { error, .. } => json!({ "state": "error", "error": error }),
    }
}

/// The current App's immutable helper on that machine, not the executable
/// revision that an already running Pi publishes in its own IPC label.
pub(crate) fn request_helper(on: Option<&str>) -> Option<String> {
    entry(on)
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .request_helper()
        .map(str::to_owned)
}

/// A Node path reported by the App's installer on the target machine. This
/// also works when the installer could not find a Pi CLI on that machine.
pub(crate) fn recovery_node(on: Option<&str>) -> Option<String> {
    entry(on)
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .recovery_node()
        .map(str::to_owned)
}

#[cfg(test)]
pub(crate) fn set_recovery_node_for_test(on: Option<&str>, node: &str) {
    *entry(on).state.lock().unwrap() = State::Installing {
        recovery_node: Some(node.to_owned()),
        request_helper: None,
    };
}
/// Begin installation when a local or configured remote core becomes available.
/// Call ensure again from the existing background launch job before starting Pi.
pub fn start(core: Arc<Core>, on: Option<String>) {
    let record = entry(on.as_deref());
    if let Err(error) = std::thread::Builder::new()
        .name("pi-extension-install".into())
        .spawn(move || {
            if let Err(error) = ensure(&core, on.as_deref()) {
                tracing::warn!(machine = ?on, "cannot install the Herdr Pi extension: {error}");
            }
        })
    {
        let message = format!("Cannot start the Herdr Pi extension installer: {error}");
        *record
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = State::Failed {
            features: features(),
            error: message.clone(),
            at: Instant::now(),
        };
        record.changed.notify_all();
        tracing::warn!("{message}");
    }
}

/// Ensure the complete bundled source is installed on the machine that runs Pi.
/// This may wait for an in-flight installation; do not call it on the UI thread.
pub(crate) fn ensure(core: &Core, on: Option<&str>) -> Result<Value, String> {
    let install = entry(on);
    let mut state = install
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let desired = loop {
        let desired = features();
        match &*state {
            State::Installing { .. } => {
                state = install
                    .changed
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            }
            // Recheck disk on subsequent launches; cache only a nearby startup
            // install so simultaneous creates share the same result.
            State::Ready { features, receipt, at } if *features == desired && at.elapsed() < Duration::from_secs(5) => return Ok(receipt.clone()),
            State::Failed { features, error, at } if *features == desired && at.elapsed() < Duration::from_secs(5) => {
                return Err(error.clone())
            }
            _ => break desired,
        }
    };
    let recovery_node = state.recovery_node().map(str::to_owned);
    let request_helper = state.request_helper().map(str::to_owned);
    *state = State::Installing { recovery_node, request_helper };
    drop(state);
    let result = install_on(core, on, desired);
    let mut state = install
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match &result {
        Ok(receipt) => {
            remember_runtime(receipt);
            *state = State::Ready {
                features: desired,
                receipt: receipt.clone(),
                at: Instant::now(),
            }
        }
        Err(error) => {
            *state = State::Failed {
                features: desired,
                error: error.clone(),
                at: Instant::now(),
            }
        }
    }
    install.changed.notify_all();
    drop(state);
    // A click during installation must not leave a machine on the old value.
    if features() != desired { return ensure(core, on); }
    result
}

/// Resolve the target's own Node/Pi CLI after installing the extension. Native
/// argv keeps task text intact and makes Pi, not its shell, the terminal owner.
pub fn launch(core: &Core, on: Option<&str>) -> Result<Vec<String>, String> {
    runtime_argv(&ensure(core, on)?)
}

/// Resolve the current managed Stereo pin for a headless launch. This calls
/// the target's Node and may wait for installation; call it off the UI thread.
/// `args` are Pi arguments without the executable. `cwd` is the actual launch
/// folder, needed if Pi's agent directory is relative. `agent_dir_env` is the
/// restored environment override, if any; CLI arguments still take precedence.
/// Append `args` to the returned prefix without a shell.
pub fn headless_launch(core: &Core, on: Option<&str>, args: &[String], cwd: Option<&str>, agent_dir_env: Option<&str>) -> Result<Vec<String>, String> {
    let receipt = ensure(core, on)?;
    let node = receipt["node"].as_str().filter(|s| !s.is_empty())
        .ok_or("The Pi installer did not identify Node on this machine")?;
    let mut request = headless_discovery_request(node, args, cwd, agent_dir_env)?;
    request["on"] = json!(on);
    let result = core.call_timeout("machine.exec", request, Duration::from_secs(20))
        .map_err(|error| format!("Cannot discover the headless Pi runtime: {error:#}"))?;
    let argv = headless_receipt(node, &result)?;
    let mut runtimes = HEADLESS_RUNTIMES.get_or_init(Mutex::default)
        .lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let verified = (on.map(str::to_owned), argv.clone());
    if !runtimes.contains(&verified) { runtimes.push(verified); }
    Ok(argv)
}

fn headless_discovery_request(node: &str, args: &[String], cwd: Option<&str>, agent_dir_env: Option<&str>) -> Result<Value, String> {
    let agent_dir = crate::parked::agent_dir_argument(args)?.map(String::as_str).unwrap_or_default();
    let input = base64::engine::general_purpose::STANDARD.encode(include_str!("../scripts/pi-headless-discovery.cjs"));
    let mut request = json!({
        "argv": [node, "--input-type=commonjs", "-", agent_dir, if cwd.is_some() { "1" } else { "0" }],
        "cwd": cwd, "input": input, "timeout": 15,
    });
    if let Some(value) = agent_dir_env {
        request["env"] = json!({"PI_CODING_AGENT_DIR": value});
    }
    Ok(request)
}

fn headless_receipt(node: &str, result: &Value) -> Result<Vec<String>, String> {
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err("The installed Stereo View pin or Node cannot start a headless Pi; check the managed Stereo package and Node 24".into());
    }
    let output = base64::engine::general_purpose::STANDARD.decode(result["stdout"].as_str().unwrap_or_default())
        .ok().and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or("Invalid headless Pi runtime confirmation")?;
    let path = output.lines().rev().find_map(|line| line.strip_prefix("herdr-headless-runtime:"))
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|value| value["runtime"].as_str().filter(|path| !path.is_empty()).map(str::to_owned))
        .ok_or("The headless Pi runtime did not confirm its installed path")?;
    Ok(vec![node.to_owned(), path, "launch".into()])
}

/// True only for a headless prefix verified on this App process. Unlike
/// `is_direct_pi`, this is not a Pi CLI and cannot be parsed as one.
pub fn is_direct_headless(argv: &[String], on: Option<&str>) -> bool {
    HEADLESS_RUNTIMES.get().is_some_and(|runtimes| runtimes.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter().any(|(target, runtime)| target.as_deref() == on && argv.starts_with(runtime)))
}
/// Store literal bytes on the target. An immutable, private file can be
/// reopened after a crash, unlike a launch-scoped temporary file.
pub fn stage_workflow_prompt(core: &Core, on: Option<&str>, node: &str, bytes: &[u8]) -> Result<String, String> {
    let result = core.call_timeout(
        "machine.exec",
        json!({
            "on": on,
            "argv": [node, "-e", include_str!("../scripts/stage-workflow-prompt.cjs")],
            "input": base64::engine::general_purpose::STANDARD.encode(bytes),
            "timeout": 15,
        }),
        Duration::from_secs(20),
    ).map_err(|_| "Cannot stage the workflow system prompt on the target; check its Core connection".to_owned())?;
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err("Cannot write the workflow system prompt snapshot in the target user's private home directory".into());
    }
    let id = base64::engine::general_purpose::STANDARD
        .decode(result["stdout"].as_str().unwrap_or_default()).ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|text| text.len() == 32 && text.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()))
        .ok_or("The target did not confirm the workflow system prompt snapshot")?;
    Ok(id)
}

/// The launch variables a durable recovery record may carry. This is the App's copy of
/// `LAUNCH_ENV` in `integrations/orchestration/recovery-record.mjs`; a test keeps them equal.
const RECOVERY_ENV: &[&str] = &[
    "PI_CODING_AGENT_DIR",
    "PI_OFFLINE",
    "PI_SKIP_VERSION_CHECK",
    "PI_TELEMETRY",
    "HERDR_APP_BIN",
    "HERDR_WINDOWS_POWERSHELL",
    "HERDR_PLANNOTATOR_MODE",
    "HERDR_HEADLESS",
    "HERDR_GUEST",
];
/// Per-process and secret values that never go into a record, whatever else matches.
const NEVER_RECORDED_ENV: &[&str] = &[
    "PI_HERDR_RPC_OWNER",
    "PI_HERDR_PANE_FENCE",
    "PI_HERDR_PANE_VIEW",
    "PI_HERDR_PANE_ERROR",
    "PI_HERDR_PANE_RECOVERY",
    "HERDR_PLANNOTATOR_SOCKET",
    "HERDR_PLANNOTATOR_TOKEN",
    "HERDR_PLANNOTATOR_SESSION_ID",
    "HERDR_PLANNOTATOR_NODE",
    "PI_CODING_AGENT",
    "AI_AGENT",
];

pub(crate) fn recordable_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    RECOVERY_ENV.contains(&name)
        && !NEVER_RECORDED_ENV.contains(&name)
        && !["KEY", "TOKEN", "SECRET", "PASSW", "CREDENTIAL", "AUTH"].iter().any(|word| upper.contains(word))
}

/// The record's `env` for a Pi this App starts on this computer. Another machine's Pi gets its
/// own from the Pi itself; the viewer's variables mean nothing there.
pub fn recovery_env(on: Option<&str>, vars: impl Iterator<Item = (String, String)>) -> Value {
    if on.is_some() { return json!({}); }
    let record: std::collections::BTreeMap<String, String> = vars.filter(|(name, value)| !value.is_empty() && recordable_env(name)).collect();
    json!(record)
}

fn runtime_argv(receipt: &Value) -> Result<Vec<String>, String> {
    let argv = receipt["launch"]
        .as_array()
        .filter(|argv| argv.len() == 2)
        .and_then(|argv| {
            argv.iter()
                .map(|part| part.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        });
    argv.ok_or_else(|| {
        receipt["launchError"]
            .as_str()
            .unwrap_or(
                "Pi's native Node entrypoint is unavailable; install Pi and reconnect this machine",
            )
            .to_owned()
    })
}
/// Only installer-verified runtime prefixes bypass generic shell wrapping.
pub fn is_direct_pi(argv: &[String]) -> bool {
    if argv.len() < 2 {
        return false;
    }
    let Some(runtimes) = RUNTIMES.get() else {
        return false;
    };
    runtimes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|runtime| argv.starts_with(runtime))
}
#[derive(Debug)]
enum ExecFailure {
    Spawn(String),
    Other(String),
}
impl ExecFailure {
    fn message(self) -> String {
        match self {
            Self::Spawn(message) | Self::Other(message) => message,
        }
    }
}

fn install_on(core: &Core, on: Option<&str>, features: Features) -> Result<Value, String> {
    let files = serde_json::to_vec(FILES).map_err(|error| error.to_string())?;
    let script = INSTALLER.replace(
        "__HERDR_FILES_BASE64__",
        &base64::engine::general_purpose::STANDARD.encode(files),
    ).replace("__HERDR_FEATURES_JSON__", &serde_json::to_string(&features).map_err(|e| e.to_string())?);
    receipt(&run_script(core, on, &script)?)
}

/// Read Pi's global scope without installing resources or starting a Pi session.
pub fn model_catalog(core: &Core, on: Option<&str>) -> Result<Value, String> {
    let discovery = INSTALLER
        .split_once("// BEGIN_PI_RUNTIME_DISCOVERY\n")
        .and_then(|(_, rest)| rest.split_once("// END_PI_RUNTIME_DISCOVERY"))
        .map(|(source, _)| source)
        .ok_or("The bundled Pi runtime discovery is missing")?;
    let script = include_str!("../scripts/pi-catalog.cjs").replace("__HERDR_DISCOVERY__", discovery);
    let result = run_script(core, on, &script)?;
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err(format!("Pi model lookup failed (exit {}); check Node.js and Pi on this machine", result["code"]));
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(result["stdout"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
    let output = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let value: Value = output.lines().rev().find_map(|line| line.strip_prefix("herdr-pi-models:"))
        .ok_or("Pi model lookup returned no confirmation")
        .and_then(|line| serde_json::from_str(line).map_err(|_| "Pi model lookup returned invalid JSON"))?;
    if !value["models"].is_array() { return Err("Pi model lookup returned no models array".into()); }
    Ok(value)
}

fn run_script(core: &Core, on: Option<&str>, script: &str) -> Result<Value, String> {
    let input = base64::engine::general_purpose::STANDARD.encode(script);
    let result = execute_with(|argv| {
        core.call_timeout(
            "machine.exec",
            json!({ "on": on, "argv": argv, "input": input, "timeout": 45 }),
            Duration::from_secs(50),
        )
        .map_err(|error| {
            let message = format!("{error:#}");
            if crate::hc::error_kind(&error) == Some("spawn_failed") {
                ExecFailure::Spawn(message)
            } else {
                ExecFailure::Other(message)
            }
        })
    })
    .map_err(ExecFailure::message)?;
    Ok(result)
}

// Retry PATH discovery only when Node was not started. A timeout, disconnect or
// installer failure has an unknown/known effect and must not rerun the payload.
fn execute_with(
    mut execute: impl FnMut(Vec<String>) -> Result<Value, ExecFailure>,
) -> Result<Value, ExecFailure> {
    match execute(vec![
        "node".into(),
        "--input-type=commonjs".into(),
        "-".into(),
    ]) {
        Err(ExecFailure::Spawn(_)) => {}
        other => return other,
    }
    let login = r#"shell=${SHELL:-/bin/sh}
case "${shell##*/}" in
  fish|sh|bash|zsh|dash|ksh) exec "$shell" -lic 'exec node --input-type=commonjs -' ;;
  *) exec sh -c 'exec node --input-type=commonjs -' ;;
esac"#;
    match execute(vec!["sh".into(), "-c".into(), login.into()]) {
        Err(ExecFailure::Spawn(_)) => {}
        Ok(result) if result["code"] == 127 && result["timed_out"] != true => {}
        other => return other,
    }
    // Windows cores can predate a Node PATH update. Keep data on stdin and
    // resolve only the application/standard Node install, not a shell function.
    let windows = r#"$ErrorActionPreference='Stop'; $node=(Get-Command node.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source; if (-not $node) { $candidate=Join-Path $env:ProgramFiles 'nodejs\node.exe'; if (Test-Path -LiteralPath $candidate) { $node=$candidate } }; if (-not $node) { throw 'Node.js is not available on this machine; install Node.js and reconnect the machine' }; & $node --input-type=commonjs -; exit $LASTEXITCODE"#;
    execute(vec![
        "powershell.exe".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-Command".into(),
        windows.into(),
    ])
}

fn receipt(result: &Value) -> Result<Value, String> {
    let decode = |field: &str| -> Result<String, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(result[field].as_str().unwrap_or_default())
            .map_err(|error| format!("Invalid installer {field}: {error}"))?;
        String::from_utf8(bytes).map_err(|error| format!("Invalid installer {field}: {error}"))
    };
    if result["timed_out"] == true {
        return Err(
            "The Pi extension installation timed out; reconnect the machine and try again".into(),
        );
    }
    if result["code"].as_i64() != Some(0) {
        let error = decode("stderr")?;
        return Err(format!(
            "Pi extension installation failed (exit {}): {}",
            result["code"],
            error.trim().chars().take(4000).collect::<String>()
        ));
    }
    let output = decode("stdout")?;
    let value: Value = output
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix(PREFIX))
        .ok_or_else(|| "The Pi extension installer returned no confirmation".to_owned())
        .and_then(|line| {
            serde_json::from_str(line)
                .map_err(|error| format!("Invalid Pi extension installation confirmation: {error}"))
        })?;
    if value["state"] != "ready"
        || !value["revision"].as_str().is_some_and(|revision| {
            revision.len() == 64 && revision.bytes().all(|c| c.is_ascii_hexdigit())
        })
        || !value["path"].is_string()
    {
        return Err("The Pi extension installer returned an incomplete confirmation".into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(code: i32, output: &str) -> Value {
        json!({ "code": code, "stdout": base64::engine::general_purpose::STANDARD.encode(output), "stderr": "", "timed_out": false })
    }

    #[test]
    fn rust_revision_matches_the_javascript_installer() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let payload = serde_json::to_vec(FILES).unwrap();
        let mut node = Command::new("node")
            .args(["-e", "let s='';process.stdin.setEncoding('utf8');process.stdin.on('data',x=>s+=x);process.stdin.on('end',()=>process.stdout.write(require('node:crypto').createHash('sha256').update(JSON.stringify(JSON.parse(s))).digest('hex')))"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("node is required for the installer");
        node.stdin.take().unwrap().write_all(&payload).unwrap();
        let output = node.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(std::str::from_utf8(&output.stdout).unwrap(), orchestration_revision());
    }
    #[test]
    fn embedded_unix_scripts_keep_lf_on_windows() {
        for (name, source) in FILES.iter().filter(|(name, _)| name.ends_with(".sh")) {
            assert!(!source.contains('\r'), "{name} must be shipped with LF line endings");
        }
    }

    #[test]
    fn interactive_launch_uses_the_verified_target_and_preserves_legacy_shells() {
        let unix = json!({
            "launch":["/opt/node","/opt/pi.js"],
            "interactive":{"launcher":"/target/revision/login-exec.sh","fallback":"/target/revision/fallback-shell.sh","shell":"/bin/zsh"}
        });
        let windows = json!({"launch":[r"C:\Tools\node.exe",r"C:\Pi\pi.js"]});
        remember_runtime(&unix);
        for args in [vec![], vec!["--session".into(), "/sessions/saved chat.jsonl".into()]] {
            for on in [None, Some("fixture-peer")] {
                let legacy = interactive_argv(&unix, on, args.clone(), false).unwrap();
                let inner = crate::remote_shell::launched_command(&legacy).unwrap();
                assert_eq!(inner, ["/opt/node".to_owned(), "/opt/pi.js".to_owned()]
                    .into_iter().chain(args.clone()).chain(["--herdr-shell-hosted".into()]).collect::<Vec<_>>());
                assert_eq!(login_exit_shell(&legacy, on), None);

                let direct = interactive_argv(&unix, on, args.clone(), true).unwrap();
                assert_eq!(direct, ["/bin/sh", "/target/revision/login-exec.sh", "/bin/zsh", "/opt/node", "/opt/pi.js"]
                    .map(str::to_owned).into_iter().chain(args.clone()).collect::<Vec<_>>());
                assert_eq!(login_exit_shell(&direct, on), Some(vec!["/bin/sh".into(), "/target/revision/fallback-shell.sh".into(), "/bin/zsh".into()]));
                assert_eq!(login_exit_shell(&direct, Some("different-peer")), None);
            }

            let native = interactive_argv(&windows, None, args.clone(), true).unwrap();
            assert_eq!(native, [r"C:\Tools\node.exe",r"C:\Pi\pi.js"].map(str::to_owned)
                .into_iter().chain(args).collect::<Vec<_>>());
        }
    }

    #[test]
    fn native_launches_use_only_installer_verified_runtime_prefixes() {
        let runtime = json!({"launch":["/herdr-native-test/node", "/herdr-native-test/pi.js"]});
        let mut argv = runtime_argv(&runtime).unwrap();
        assert!(!is_direct_pi(&argv));
        remember_runtime(&runtime);
        argv.extend([
            "--model".into(),
            "fixture/success".into(),
            "task with \"quotes\"\nand newline".into(),
        ]);
        assert!(is_direct_pi(&argv));
        argv[1] = "/another/cli.js".into();
        assert!(!is_direct_pi(&argv));
        assert!(runtime_argv(&json!({"launchError":"unavailable"})).is_err());
        assert!(runtime_argv(&json!({"launch":["node"]})).is_err());
    }
    #[test]
    fn headless_discovery_uses_restored_environment_and_pi_argument_precedence() {
        let args = |parts: &[&str]| parts.iter().map(|part| (*part).to_owned()).collect::<Vec<_>>();
        let restored = headless_discovery_request("node", &args(&["--session", "saved"]), Some("/work"), Some("/saved-profile")).unwrap();
        assert_eq!(restored["env"]["PI_CODING_AGENT_DIR"], "/saved-profile");
        assert_eq!(restored["argv"][3], "");
        let override_cli = headless_discovery_request("node", &args(&["--agent-dir", "/cli", "--", "--agent-dir", "/prompt"]), Some("/work"), Some("/saved-profile")).unwrap();
        assert_eq!(override_cli["argv"][3], "/cli");
        let after_separator = headless_discovery_request("node", &args(&["--", "--agent-dir", "/prompt"]), Some("/work"), None).unwrap();
        assert_eq!(after_separator["argv"][3], "");
        assert!(after_separator.get("env").is_none());
        let empty = headless_discovery_request("node", &[], Some("/work"), Some("")).unwrap();
        assert_eq!(empty["env"]["PI_CODING_AGENT_DIR"], "");
        assert!(headless_discovery_request("node", &args(&["--agent-dir"]), None, None).is_err());
    }

    #[test]
    fn headless_launch_only_accepts_a_verified_broker_prefix() {
        let output = "herdr-headless-runtime:{\"runtime\":\"/fixture/headless/rpc-pane-runtime.ts\"}\n";
        let argv = headless_receipt("/fixture/headless/node", &result(0, output)).unwrap();
        assert_eq!(argv, ["/fixture/headless/node", "/fixture/headless/rpc-pane-runtime.ts", "launch"]);
        assert!(!is_direct_headless(&argv, Some("peer")));
        HEADLESS_RUNTIMES.get_or_init(Mutex::default).lock().unwrap().push((Some("peer".into()), argv.clone()));
        let mut with_args = argv.clone();
        with_args.extend(["--model".into(), "provider/model".into()]);
        assert!(is_direct_headless(&with_args, Some("peer")));
        assert!(!is_direct_headless(&with_args, None));
        assert!(!is_direct_headless(&with_args, Some("other")));
        assert!(!is_direct_pi(&with_args));
        with_args[2] = "recover".into();
        assert!(!is_direct_headless(&with_args, Some("peer")));
        assert!(headless_receipt("node", &result(1, output)).is_err());
        assert!(headless_receipt("node", &result(0, "")).is_err());
        assert!(headless_receipt("node", &result(0, "herdr-headless-runtime:{}")).is_err());
    }

    /// The quoted names of `export const <name> = Object.freeze([ ... ]);` in the JavaScript module.
    fn js_list(name: &str) -> Vec<String> {
        let source = include_str!("../integrations/orchestration/recovery-record.mjs");
        let start = source.find(&format!("export const {name} = Object.freeze([")).expect("list in recovery-record.mjs");
        let body = &source[start..][..source[start..].find("]);").unwrap()];
        body.lines().filter_map(|line| line.trim().strip_prefix('\'')?.split('\'').next().map(str::to_owned)).collect()
    }

    #[test]
    fn the_recovery_env_lists_equal_the_pi_integrations() {
        assert_eq!(js_list("LAUNCH_ENV"), RECOVERY_ENV);
        assert_eq!(js_list("NEVER_STORED_ENV"), NEVER_RECORDED_ENV);
    }

    #[test]
    fn a_recovery_record_carries_only_stable_launch_variables() {
        let loaded = ["PI_CODING_AGENT_DIR", "PI_OFFLINE", "PATH", "OPENAI_API_KEY", "GITHUB_TOKEN", "PI_HERDR_RPC_OWNER", "PI_HERDR_PANE_RECOVERY",
            "HERDR_PLANNOTATOR_TOKEN", "HERDR_PLANNOTATOR_SOCKET", "HERDR_PLANNOTATOR_SESSION_ID", "XDG_RUNTIME_DIR", "WSL_INTEROP", "SSH_AUTH_SOCK", "HC_SESSION"];
        let vars = || loaded.iter().map(|name| (name.to_string(), "value".to_string()));
        assert_eq!(recovery_env(None, vars()), json!({"PI_CODING_AGENT_DIR": "value", "PI_OFFLINE": "value"}));
        assert_eq!(recovery_env(Some("box"), vars()), json!({}), "the viewer's environment means nothing on another machine");
        assert_eq!(recovery_env(None, [("PI_OFFLINE".to_string(), String::new())].into_iter()), json!({}));
        for name in RECOVERY_ENV {
            assert!(!NEVER_RECORDED_ENV.contains(name), "{name}");
            assert!(recordable_env(name), "{name}");
        }
    }

    #[test]
    fn parses_the_target_machine_confirmation_after_shell_greetings() {
        let expected = json!({ "state": "ready", "path": "C:\\Users\\Person\\.pi\\agent\\extensions\\herdr-orchestration", "revision": "a".repeat(64), "changed": true });
        let output = format!("login greeting\n{PREFIX}{expected}\n");
        assert_eq!(receipt(&result(0, &output)).unwrap(), expected);
        assert!(receipt(&result(1, &output)).is_err());
        assert!(receipt(&result(0, "")).is_err());
        assert!(receipt(&result(0, &format!("{PREFIX}{{\"state\":\"ready\"}}"))).is_err());
    }

    #[test]
    fn discovers_login_node_only_after_a_spawn_failure() {
        let mut commands = Vec::new();
        let output = execute_with(|argv| {
            commands.push(argv[0].clone());
            if commands.len() == 1 {
                Err(ExecFailure::Spawn("missing".into()))
            } else {
                Ok(result(0, ""))
            }
        })
        .unwrap();
        assert_eq!(commands, ["node", "sh"]);
        assert_eq!(output["code"], 0);
    }

    #[test]
    fn does_not_rerun_an_installer_with_failed_or_unknown_effects() {
        for code in [0, 1, 127] {
            let mut calls = 0;
            let _ = execute_with(|_| {
                calls += 1;
                Ok(result(code, ""))
            });
            assert_eq!(calls, 1);
        }
        let mut calls = 0;
        assert!(execute_with(|_| {
            calls += 1;
            Err(ExecFailure::Other("disconnected".into()))
        })
        .is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn discovers_windows_node_only_when_the_posix_probe_could_not_start_it() {
        let mut commands = Vec::new();
        let _ = execute_with(|argv| {
            commands.push(argv[0].clone());
            match commands.len() {
                1 => Err(ExecFailure::Spawn("missing node".into())),
                2 => Ok(result(127, "")),
                _ => Ok(result(0, "")),
            }
        });
        assert_eq!(commands, ["node", "sh", "powershell.exe"]);
    }
}
