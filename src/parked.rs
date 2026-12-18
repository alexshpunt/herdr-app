//! Parked helpers (LPT-2332): an owner closes an idle helper for good and keeps a bookmark, then restores
//! it later on the same Pi session.
//!
//! The bookmarks of one owner live in one App-owned document on the App's local core,
//! `hp.<sha256(owner session)[..28]>`, keyed by the owner's Pi session id (not its terminal), so a restored
//! owner finds them again and the user can list those of an owner that is gone. Only the App reads and
//! writes it; the Pi-facing document whitelist stays `ho.*`.
//!
//! Every function here runs on a worker, never on the window thread. Each re-reads what it relies on and
//! writes the document with compare-and-set. Park is crash-safe: the item is written as `closing` before
//! the terminal is killed and committed to `parked` after it, and `reconcile` settles whatever a crash
//! left behind.
use crate::agents;
use crate::hc::{self, Core};
use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::Mutex;
use std::time::Duration;

/// Bookmarks one owner session may hold.
pub const ITEM_LIMIT: usize = 32;
const CAS_ATTEMPTS: usize = 16;
/// A restore the App never saw confirmed is put back after this long without a live terminal.
const RESTORE_STALE_MS: u64 = 120_000;
/// A bookmark the user restored is kept this long, so its owner can still be told.
const USER_RESTORE_KEEP_MS: u64 = 24 * 60 * 60 * 1000;
const TASK_CHARS: usize = 1024;
pub const CONFIRM_WAIT: Duration = Duration::from_secs(45);

// A read must not reconcile a write-ahead entry while this App is still closing its terminal.
static PARK_CLAIMS: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());

struct ParkClaim((usize, String));

impl Drop for ParkClaim {
    fn drop(&mut self) {
        PARK_CLAIMS
            .lock()
            .expect("park claims")
            .retain(|key| key != &self.0);
    }
}

fn park_claim(core: &Core, name: &str) -> Option<ParkClaim> {
    let key = (std::ptr::from_ref(core) as usize, name.to_owned());
    let mut claims = PARK_CLAIMS.lock().expect("park claims");
    if claims.contains(&key) {
        return None;
    }
    claims.push(key.clone());
    Some(ParkClaim(key))
}

pub fn doc_name(owner_session: &str) -> String {
    format!(
        "hp.{}",
        &format!("{:x}", Sha256::digest(owner_session.as_bytes()))[..28]
    )
}

pub(crate) fn is_doc_name(name: &str) -> bool {
    name.len() == 31
        && name.starts_with("hp.")
        && name[3..]
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// A user's selection in the App, not a credential and never admitted on the mailbox.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    pub owner: SelectedAgent,
    pub target: SelectedAgent,
    pub revision: u64,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SelectedAgent {
    pub terminal: String,
    pub session: String,
}

impl Selection {
    pub fn parse(args: Value) -> Res<Self> {
        serde_json::from_value::<Self>(args)
            .ok()
            .filter(|selection| {
                [&selection.owner, &selection.target].iter().all(|agent| {
                    crate::helper_relations::address(&agent.terminal).is_ok()
                        && !agent.session.trim().is_empty()
                }) && selection.owner.terminal != selection.target.terminal
            })
            .ok_or_else(|| {
                refuse(
                    "HERDR_PARK_INVALID",
                    "Park needs the selected owner, target and ownership revision.",
                    Value::Null,
                )
            })
    }
}

pub(crate) fn storage_supported(core: &Core) -> bool {
    core.hello["methods"].as_array().is_some_and(|methods| {
        ["doc.get", "doc.set", "doc.list"]
            .iter()
            .all(|method| methods.iter().any(|m| m == *method))
    })
}

/// Connected remote rows do not carry the peer hello features in this generation.
pub(crate) fn peer_can_park(peer: &Value) -> bool {
    peer["state"] == "connected"
        && peer["version"]
            .as_str()
            .and_then(crate::update::fork_order)
            .is_some_and(|(base, build)| {
                base.len() == 3 && build.len() == 2 && build[0] >= 38 && build[1] > 0
            })
}

enum ParkAuthority<'a> {
    Agent(&'a Caller<'a>),
    User {
        owner: &'a SelectedAgent,
        placement_current: &'a dyn Fn() -> bool,
    },
}

impl ParkAuthority<'_> {
    fn owner(&self) -> (&str, &str) {
        match self {
            Self::Agent(caller) => (caller.terminal, caller.session),
            Self::User { owner, .. } => (&owner.terminal, &owner.session),
        }
    }

    fn is_user(&self) -> bool {
        matches!(self, Self::User { .. })
    }
}
/// The verified identity of an agent calling through the mailbox. Never taken from arguments.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    pub terminal: &'a str,
    pub session: &'a str,
    pub pid: u64,
}

/// A refusal or failure with a stable code and data the agent can act on.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub data: Value,
    /// "not-applied" when nothing changed, "unknown" when a step may have applied.
    pub effect: &'static str,
}

impl Refusal {
    pub fn to_value(&self) -> Value {
        json!({"error": self.message, "code": self.code, "effect": self.effect, "data": self.data})
    }
}

type Res<T> = Result<T, Refusal>;

fn refuse(code: &'static str, message: impl Into<String>, data: Value) -> Refusal {
    Refusal {
        code,
        message: message.into(),
        data,
        effect: "not-applied",
    }
}

fn unknown(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        code,
        message: message.into(),
        data: Value::Null,
        effect: "unknown",
    }
}

/// The result of a worker, in the shape the mailbox and `herdr-app do` carry.
pub fn reply(result: Res<Value>) -> Value {
    result.unwrap_or_else(|refusal| refusal.to_value())
}

fn now_ms() -> u64 {
    agents::now_ms()
}

fn random_u64() -> u64 {
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn rpc_error(error: &anyhow::Error) -> String {
    format!("{error:#}")
}

fn machine_of(address: &str) -> Option<&str> {
    address.split_once('/').map(|(machine, _)| machine)
}

// ---- the document

fn empty_document(owner: Option<&Value>) -> Value {
    json!({"version": 1, "owner": owner.cloned().unwrap_or(Value::Null), "items": {}})
}

fn items(doc: &Value) -> impl Iterator<Item = (&String, &Value)> {
    doc["items"].as_object().into_iter().flatten()
}

fn read_document(core: &Core, name: &str) -> Res<(Value, u64)> {
    let current = core.call("doc.get", json!({"name": name})).map_err(|e| {
        refuse(
            "HERDR_PARK_FAILED",
            format!("Cannot read the parked bookmarks: {}", rpc_error(&e)),
            Value::Null,
        )
    })?;
    let version = current["version"].as_u64().ok_or_else(|| {
        refuse(
            "HERDR_PARK_FAILED",
            "The parked document has no version",
            Value::Null,
        )
    })?;
    let value = &current["value"];
    if value.is_null() {
        return Ok((empty_document(None), version));
    }
    if value["version"] != 1 || !value["items"].is_object() {
        return Err(refuse(
            "HERDR_PARK_FAILED",
            "The parked document is invalid; it was left untouched",
            Value::Null,
        ));
    }
    Ok((value.clone(), version))
}

/// Apply `change` to the owner's document with compare-and-set. `change` may run several times.
fn update<T>(
    core: &Core,
    name: &str,
    owner: Option<&Value>,
    mut change: impl FnMut(&mut Value) -> Res<T>,
) -> Res<T> {
    for _ in 0..CAS_ATTEMPTS {
        let (mut doc, version) = read_document(core, name)?;
        if let Some(owner) = owner {
            let previous = &doc["owner"];
            let mut owner = owner.clone();
            if owner.get("name").is_none()
                && previous["session"] == owner["session"]
                && let Some(name) = previous["name"].as_str()
            {
                owner["name"] = json!(name);
            }
            doc["owner"] = owner;
        }
        let out = change(&mut doc)?;
        match core.call(
            "doc.set",
            json!({"name": name, "version": version, "value": doc}),
        ) {
            Ok(_) => return Ok(out),
            Err(error) if hc::error_kind(&error) == Some("conflict") => continue,
            Err(error) => {
                return Err(unknown(
                    "HERDR_PARK_FAILED",
                    format!(
                        "The parked bookmarks may have changed: {}",
                        rpc_error(&error)
                    ),
                ));
            }
        }
    }
    Err(refuse(
        "HERDR_PARK_CONFLICT",
        "The parked bookmarks keep changing; nothing was done. Retry.",
        Value::Null,
    ))
}

fn owner_value(terminal: &str, session: &str, name: Option<&str>) -> Value {
    let mut owner = json!({
        "session": session, "terminal": terminal, "machine": machine_of(terminal).unwrap_or_default()
    });
    if let Some(name) = name {
        owner["name"] = json!(name);
    }
    owner
}

fn owner_display_name(terminal: &str, record: &Value) -> Option<String> {
    let pi = agents::pi_label(record).unwrap_or_default();
    let id = terminal.rsplit('/').next().unwrap_or(terminal);
    [
        &pi["sessionName"],
        &record["labels"]["herdr.helper-name"],
        &record["name"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|name| !name.is_empty() && *name != terminal && *name != id)
    .map(str::to_owned)
}

fn pi_session(record: &Value) -> Option<String> {
    agents::pi_label(record).and_then(|label| label["session"].as_str().map(str::to_owned))
}

fn alive(record: &Value) -> bool {
    matches!(record["state"].as_str(), Some("live" | "asleep" | "waking"))
}

pub(crate) fn running_owner_session(record: &Value) -> Option<String> {
    (alive(record) && !crate::descendants::record_gone(record))
        .then(|| pi_session(record))
        .flatten()
}
/// The terminal that runs `session` right now, if any, among the App's terminals.
fn running_session<'a>(live: &'a HashMap<String, Value>, session: &str) -> Option<&'a str> {
    let mut found: Vec<&String> = live
        .iter()
        .filter(|(_, record)| running_owner_session(record).as_deref() == Some(session))
        .map(|(address, _)| address)
        .collect();
    found.sort();
    found.first().map(|address| address.as_str())
}

// ---- items

fn view(item: &Value) -> Value {
    let mut out = json!({
        "id": item["id"], "name": item["name"], "state": item["state"], "relation": item["relation"],
        "parkedAt": item["parkedAt"], "task": item["task"], "child": item["child"],
    });
    if matches!(text(item, "state"), "restoring" | "restored-by-user")
        && let Some(terminal) = item["restore"]["terminal"].as_str()
    {
        out["terminal"] = json!(terminal);
    }
    if let Some(at) = item["restoredAt"].as_u64() {
        out["restoredAt"] = json!(at);
    }
    out
}

fn item_summary(item: &Value) -> Value {
    json!({"id": item["id"], "name": item["name"]})
}

/// A bookmark name unique among the owner's: `-2`, `-3` on a clash.
fn unique_name(doc: &Value, wanted: &str) -> String {
    let taken = |name: &str| items(doc).any(|(_, item)| item["name"] == name);
    if !taken(wanted) {
        return wanted.to_owned();
    }
    (2..)
        .map(|n| format!("{wanted}-{n}"))
        .find(|name| !taken(name))
        .expect("an unbounded range has a free name")
}

/// A fresh id; ids are checked against the owner's own document only, so they are random enough to be
/// unambiguous across owners in practice (a user lookup refuses an ambiguous one).
fn new_id(doc: &Value) -> String {
    loop {
        let id = format!("pk-{:08x}", random_u64() as u32);
        if doc["items"].get(&id).is_none() {
            return id;
        }
    }
}

/// Free slots: drop the oldest bookmarks a user already restored when the document is full.
fn prune_restored(doc: &mut Value, now: u64, force: bool) {
    let Some(map) = doc["items"].as_object_mut() else {
        return;
    };
    let mut gone: Vec<(String, u64)> = map
        .iter()
        .filter(|(_, item)| item["state"] == "restored-by-user")
        .map(|(id, item)| (id.clone(), item["restoredAt"].as_u64().unwrap_or(0)))
        .filter(|(_, at)| force || now.saturating_sub(*at) > USER_RESTORE_KEEP_MS)
        .collect();
    gone.sort_by_key(|(_, at)| *at);
    for (id, _) in gone {
        if !force || map.len() >= ITEM_LIMIT {
            map.remove(&id);
        }
    }
}

// ---- the recorded command

struct Command {
    session_file: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
    depth: u64,
}

fn parse_command(command: &[String]) -> Command {
    let after = |flag: &str| {
        command
            .iter()
            .position(|part| part == flag)
            .and_then(|i| command.get(i + 1))
            .cloned()
    };
    Command {
        session_file: after("--session"),
        model: after("--model"),
        thinking: after("--thinking"),
        depth: after("--herdr-depth")
            .and_then(|depth| depth.parse().ok())
            .unwrap_or(0),
    }
}

/// An absolute POSIX, drive or UNC path of a Pi session file.
fn absolute_session_file(path: &str) -> bool {
    let bytes = path.as_bytes();
    let absolute = path.starts_with('/')
        || path.starts_with("\\\\")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'));
    absolute && path.ends_with(".jsonl")
}

/// The recovery record's environment without anything the record format may not hold.
fn recordable(env: &Value) -> Value {
    let kept: std::collections::BTreeMap<String, String> = env
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .filter(|(name, _)| crate::pi_install::recordable_env(name))
        .collect();
    json!(kept)
}

/// Whether a file and a folder exist on a machine, asked of its own Node so a remote path is not
/// guessed from here. The recorded command starts with that machine's Node.
fn exists(
    core: &Core,
    node: &str,
    on: Option<&str>,
    file: &str,
    folder: &str,
) -> Result<(bool, bool), String> {
    const SCRIPT: &str = "const fs=require('fs');const kind=p=>{try{return fs.statSync(p)}catch{return null}};\
        const [file,folder]=process.argv.slice(1);const f=kind(file),d=kind(folder);\
        process.stdout.write(JSON.stringify({file:!!f&&f.isFile(),folder:!folder||(!!d&&d.isDirectory())}))";
    let result = core
        .call_timeout(
            "machine.exec",
            json!({"on": on, "argv": [node, "-e", SCRIPT, file, folder], "timeout": 12}),
            Duration::from_secs(15),
        )
        .map_err(|e| rpc_error(&e))?;
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err("the machine did not answer a file check".into());
    }
    let out = base64::engine::general_purpose::STANDARD
        .decode(result["stdout"].as_str().unwrap_or_default())
        .map_err(|_| "the machine returned an unreadable file check".to_owned())?;
    let value: Value = serde_json::from_slice(&out)
        .map_err(|_| "the machine returned an unreadable file check".to_owned())?;
    Ok((value["file"] == true, value["folder"] == true))
}

const RECOVERY_FALLBACK_LIMIT: usize = 128 * 1024;

fn valid_recovery_fallback(value: &Value) -> bool {
    value.as_str().is_some_and(|fallback| {
        fallback.len() <= RECOVERY_FALLBACK_LIMIT && !fallback.contains('\0')
    })
}

/// Read only the private recovery plan referenced by this kept headless pane.
/// The result is data, never a command to execute: a fresh verified Pi runtime
/// is prepended after the plan and the saved session header agree with Core.
const HEADLESS_PLAN: &str = r#"
const fs = require('node:fs');
const path = require('node:path');
const [file, terminal, session, folder] = process.argv.slice(1);
try {
  if (!path.isAbsolute(file) || !path.isAbsolute(folder)) throw Error();
  const planFd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  let plan;
  try {
    const stat = fs.fstatSync(planFd);
    if (!stat.isFile() || stat.uid !== process.getuid() || (stat.mode & 0o077) || stat.size > 1024 * 1024) throw Error();
    plan = JSON.parse(fs.readFileSync(planFd, 'utf8'));
  } finally { fs.closeSync(planFd); }
  if (plan.version !== 2 || plan.headless !== true || plan.terminal !== terminal || plan.sessionId !== session ||
      plan.cwd !== folder || typeof plan.sessionFile !== 'string' || !path.isAbsolute(plan.sessionFile) ||
      !plan.sessionFile.endsWith('.jsonl') || !Array.isArray(plan.resumeArgs) || plan.resumeArgs.length > 256 ||
      !plan.resumeArgs.every(arg => typeof arg === 'string' && !arg.includes('\0') && arg.length <= 65536)) throw Error();
  const args = plan.resumeArgs;
  const sessions = args.flatMap((arg, index) => arg === '--session' ? [index] : []);
  if (sessions.length !== 1 || args[sessions[0] + 1] !== plan.sessionFile) throw Error();
  if (fs.realpathSync(plan.sessionFile) !== plan.sessionFile) throw Error();
  const fd = fs.openSync(plan.sessionFile, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  let first;
  try { if (!fs.fstatSync(fd).isFile()) throw Error(); const buf = Buffer.alloc(65536); const n = fs.readSync(fd, buf, 0, buf.length, 0); first = buf.subarray(0, n).toString('utf8').split('\n')[0]; }
  finally { fs.closeSync(fd); }
  const header = JSON.parse(first);
  if (header.type !== 'session' || header.id !== session || typeof header.cwd !== 'string' ||
      fs.realpathSync(header.cwd) !== fs.realpathSync(folder)) throw Error();
  process.stdout.write(JSON.stringify({ args }));
} catch { process.exitCode = 1; }
"#;

/// Read only the private recovery plan referenced by a kept visible GUI v2 pane.
/// It has the same file and session checks as a headless plan, but its direct Pi
/// arguments and profile replace the GUI v2 command only after they are verified.
const VISIBLE_PLAN: &str = r#"
const fs = require('node:fs');
const path = require('node:path');
const [file, terminal, session, folder, recordedRuntime] = process.argv.slice(1);
try {
  if (!path.isAbsolute(file) || !path.isAbsolute(folder)) throw Error();
  const planFd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  let plan;
  try {
    const stat = fs.fstatSync(planFd);
    if (!stat.isFile() || stat.uid !== process.getuid() || (stat.mode & 0o077) || stat.size > 1024 * 1024) throw Error();
    plan = JSON.parse(fs.readFileSync(planFd, 'utf8'));
  } finally { fs.closeSync(planFd); }
  const agentDir = plan.env && plan.env.PI_CODING_AGENT_DIR;
  if (plan.version !== 2 || plan.headless !== undefined || plan.terminal !== terminal || plan.sessionId !== session ||
      plan.cwd !== folder || typeof plan.sessionFile !== 'string' || !path.isAbsolute(plan.sessionFile) ||
      !plan.sessionFile.endsWith('.jsonl') || typeof plan.entry !== 'string' || !path.isAbsolute(plan.entry) ||
      typeof agentDir !== 'string' || !path.isAbsolute(agentDir) || agentDir.includes('\0') ||
      !Array.isArray(plan.args) || plan.args.length > 256 ||
      !plan.args.every(arg => typeof arg === 'string' && !arg.includes('\0') && arg.length <= 65536)) throw Error();
  const args = plan.args;
  const sessions = args.flatMap((arg, index) => arg === '--session' ? [index] : []);
  if (sessions.length !== 1 || args[sessions[0] + 1] !== plan.sessionFile) throw Error();
  if (fs.realpathSync(plan.sessionFile) !== plan.sessionFile) throw Error();
  if (typeof recordedRuntime !== 'string' || !path.isAbsolute(recordedRuntime) ||
      !recordedRuntime.endsWith('/src/rpc-pane-runtime.ts') || !fs.statSync(recordedRuntime).isFile()) throw Error();
  const packageRoot = path.join(agentDir, 'pierdr-packages', 'pi-stereo-view');
  if (fs.lstatSync(packageRoot, { throwIfNoEntry: false })) {
    const manifest = JSON.parse(fs.readFileSync(path.join(packageRoot, 'package.json'), 'utf8'));
    const pin = manifest.pierdrManaged;
    if (!pin || pin.owner !== 'pierdr/curated-package-v1' || typeof pin.revision !== 'string' || !/^[a-f0-9]{40}$/.test(pin.revision)) throw Error();
    const selected = path.join(packageRoot, 'revisions', pin.revision, 'src');
    const contract = JSON.parse(fs.readFileSync(path.join(selected, 'rpc-switch-contract.json'), 'utf8'));
    if (contract.version !== 1 || fs.realpathSync(path.join(selected, 'rpc-pane-runtime.ts')) !== fs.realpathSync(recordedRuntime)) throw Error();
  } else if (fs.realpathSync(recordedRuntime) !== recordedRuntime) throw Error();
  const fd = fs.openSync(plan.sessionFile, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  let first;
  try { if (!fs.fstatSync(fd).isFile()) throw Error(); const buf = Buffer.alloc(65536); const n = fs.readSync(fd, buf, 0, buf.length, 0); first = buf.subarray(0, n).toString('utf8').split('\n')[0]; }
  finally { fs.closeSync(fd); }
  const header = JSON.parse(first);
  if (header.type !== 'session' || header.id !== session || typeof header.cwd !== 'string' ||
      fs.realpathSync(header.cwd) !== fs.realpathSync(folder)) throw Error();
  process.stdout.write(JSON.stringify({ args, profile: agentDir }));
} catch { process.exitCode = 1; }
"#;

fn verified_plan(
    core: &Core,
    machine: Option<&str>,
    runtime: &[String],
    script: &str,
    file: &str,
    terminal: &str,
    session: &str,
    folder: &str,
    recorded_runtime: &str,
    kind: &str,
) -> Result<Value, String> {
    let result = core.call_timeout("machine.exec", json!({
        "on": machine, "argv": [runtime[0], "-e", script, file, terminal, session, folder, recorded_runtime], "timeout": 12,
    }), Duration::from_secs(15)).map_err(|error| rpc_error(&error))?;
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err(format!(
            "the private {kind} recovery plan or saved session could not be verified"
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(result["stdout"].as_str().unwrap_or_default())
        .map_err(|_| format!("invalid {kind} recovery response"))?;
    if bytes.len() > 128 * 1024 {
        return Err(format!("{kind} recovery response exceeds its transport bound"));
    }
    serde_json::from_slice(&bytes).map_err(|_| format!("invalid {kind} recovery response"))
}

fn recovery_command(runtime: &[String], plan: &Value, kind: &str) -> Result<Vec<String>, String> {
    let args = plan["args"]
        .as_array()
        .ok_or_else(|| format!("invalid {kind} recovery arguments"))?;
    let mut command = runtime.to_vec();
    for arg in args {
        command.push(
            arg.as_str()
                .ok_or_else(|| format!("invalid {kind} recovery argument"))?
                .to_owned(),
        );
    }
    if !command.iter().any(|arg| arg == "--herdr-workflow-recovery") {
        command.push("--herdr-workflow-recovery".into());
    }
    Ok(command)
}

fn headless_recovery_command(
    core: &Core,
    address: &str,
    record: &Value,
    session: &str,
    runtime: &[String],
) -> Result<(Vec<String>, Value), String> {
    if runtime.len() != 2 || record["labels"]["herdr.rpc.headless"] != "true" {
        return Err("the headless recovery target is invalid".into());
    }
    let (machine, terminal) = address
        .split_once('/')
        .map_or((None, address), |(machine, terminal)| {
            (Some(machine), terminal)
        });
    if record["state"] == "live" && agents::rpc_pane(record).is_none() {
        return Err("the broker and Pi session are not connected".into());
    }
    let command = record["recovery"]["command"]
        .as_array()
        .ok_or("no recovery command")?;
    if command.len() != 6
        || !command.iter().all(Value::is_string)
        || command[2] != "recover"
        || command[4] != "headless"
        || !valid_recovery_fallback(&command[5])
        || command[1].as_str().is_none_or(|value| {
            !value.starts_with('/') || !value.ends_with("/src/rpc-pane-runtime.ts")
        })
    {
        return Err("the recorded command is not a headless pane recovery".into());
    }
    // The fallback is only for the runtime's TUI reopen; the verified plan is
    // the sole source of this bookmark's direct Pi command and profile.
    let file = command[3]
        .as_str()
        .ok_or("invalid headless recovery plan")?;
    let folder = record["recovery"]["folder"]
        .as_str()
        .ok_or("no recovery folder")?;
    // The route and effective profile are published together after each recovery.
    // Sleeping panes retain the last route, bound to the same Pi identity.
    let pi = agents::pi_label(record).ok_or("Pi identity unavailable")?;
    let route: Value = serde_json::from_str(
        record["labels"]["herdr.rpc"]
            .as_str()
            .ok_or("the headless route is missing")?,
    )
    .map_err(|_| "the headless route is invalid")?;
    let profile = route["agentDir"]
        .as_str()
        .filter(|value| value.starts_with('/') && !value.contains('\0'))
        .ok_or("the headless Pi profile is unavailable; wake the agent and try again")?;
    if route["version"] != 1
        || route["session"] != session
        || route["session"] != pi["session"]
        || !route["owner"].is_u64()
        || route["owner"] != pi["rpcOwner"]
        || route["pid"] != pi["pid"]
    {
        return Err("the headless route identity does not match the Pi session".into());
    }
    let profile = json!(profile);
    let plan = verified_plan(
        core,
        machine,
        runtime,
        HEADLESS_PLAN,
        file,
        terminal,
        session,
        folder,
        "",
        "headless",
    )?;
    let command = recovery_command(runtime, &plan, "headless")?;
    Ok((command, profile))
}

fn visible_recovery_command(
    core: &Core,
    address: &str,
    record: &Value,
    session: &str,
    runtime: &[String],
) -> Result<(Vec<String>, Value), String> {
    if runtime.len() != 2
        || record["labels"]["herdr.view"] != "gui-v2"
        || record["labels"]["herdr.rpc.headless"] == "true"
    {
        return Err("the visible GUI v2 recovery target is invalid".into());
    }
    let (machine, terminal) = address
        .split_once('/')
        .map_or((None, address), |(machine, terminal)| {
            (Some(machine), terminal)
        });
    if record["state"] == "live" && agents::rpc_pane(record).is_none() {
        return Err("the broker and Pi session are not connected".into());
    }
    let command = record["recovery"]["command"]
        .as_array()
        .ok_or("no recovery command")?;
    if command.len() != 6
        || !command.iter().all(Value::is_string)
        || command[2] != "recover"
        || !matches!(command[4].as_str(), Some("tui" | "gui"))
        || !valid_recovery_fallback(&command[5])
        || command[1].as_str().is_none_or(|value| {
            !value.starts_with('/') || !value.ends_with("/src/rpc-pane-runtime.ts")
        })
    {
        return Err("the recorded command is not a visible GUI v2 pane recovery".into());
    }
    // The fallback is never read or chosen; only the verified plan and its
    // saved session may supply the direct Pi command.
    let file = command[3]
        .as_str()
        .ok_or("invalid visible recovery plan")?;
    let folder = record["recovery"]["folder"]
        .as_str()
        .ok_or("no recovery folder")?;
    let pi = agents::pi_label(record).ok_or("Pi identity unavailable")?;
    let route: Value = serde_json::from_str(
        record["labels"]["herdr.rpc"]
            .as_str()
            .ok_or("the visible route is missing")?,
    )
    .map_err(|_| "the visible route is invalid")?;
    if route["version"] != 1
        || route["session"] != session
        || route["session"] != pi["session"]
        || !route["owner"].is_u64()
        || route["owner"] != pi["rpcOwner"]
        || route["pid"] != pi["pid"]
    {
        return Err("the visible route identity does not match the Pi session".into());
    }
    let plan = verified_plan(
        core,
        machine,
        runtime,
        VISIBLE_PLAN,
        file,
        terminal,
        session,
        folder,
        command[1].as_str().unwrap_or_default(),
        "visible pane",
    )?;
    let profile = plan["profile"]
        .as_str()
        .filter(|value| value.starts_with('/') && !value.contains('\0'))
        .ok_or("the visible Pi profile is invalid")?;
    let command = recovery_command(runtime, &plan, "visible pane")?;
    Ok((command, json!(profile)))
}

/// Compare on the target Core, not in the App process: only the Core's
/// environment is inherited by a new direct terminal. Return no profile paths.
const MATCH_AGENT_DIR: &str = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { expected, override } = JSON.parse(fs.readFileSync(0, 'utf8'));
const configured = override ?? process.env.PI_CODING_AGENT_DIR;
const actual = configured ? path.resolve(configured === '~' ? os.homedir() : configured.startsWith('~/') || configured.startsWith('~\\') ? path.join(os.homedir(), configured.slice(2)) : configured) : path.join(os.homedir(), '.pi', 'agent');
process.stdout.write(JSON.stringify({matches: expected === actual}));
"#;

/// Mirror Pi's argument scan: the last flag before `--` overrides the environment.
pub(crate) fn agent_dir_argument(command: &[String]) -> Result<Option<&String>, String> {
    let mut args = command.iter();
    let mut selected = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        if arg == "--agent-dir" {
            selected = Some(
                args.next()
                    .filter(|value| !value.is_empty())
                    .ok_or("The parked agent's --agent-dir is missing its value")?,
            );
        }
    }
    Ok(selected)
}

fn matches_agent_dir(
    core: &Core,
    node: &str,
    machine: Option<&str>,
    folder: &str,
    expected: &Value,
    saved_override: Option<&String>,
) -> Result<bool, String> {
    if !expected.as_str().is_some_and(|s| s.starts_with('/')) {
        return Err("the recorded Pi profile is invalid".into());
    }
    let input = base64::engine::general_purpose::STANDARD
        .encode(json!({"expected": expected, "override": saved_override}).to_string());
    let cwd = (!folder.is_empty()).then_some(folder);
    let result = core.call_timeout("machine.exec", json!({
        "on": machine, "cwd": cwd, "argv": [node, "-e", MATCH_AGENT_DIR], "input": input, "timeout": 12,
    }), Duration::from_secs(15)).map_err(|error| rpc_error(&error))?;
    if result["timed_out"] == true || result["code"].as_i64() != Some(0) {
        return Err("the target Core did not confirm its Pi profile".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(result["stdout"].as_str().unwrap_or_default())
        .map_err(|_| "invalid Pi profile response")?;
    let reply: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid Pi profile response")?;
    reply["matches"]
        .as_bool()
        .ok_or_else(|| "invalid Pi profile response".into())
}

/// The Node/Pi runtime of a machine, resolved the way a launch does.
pub type Runtime<'a> = &'a dyn Fn(Option<&str>) -> Result<Vec<String>, String>;

// ---- park

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The `closing` item is written and the terminal still runs.
    WrittenAhead,
    /// The terminal is killed and the item is still `closing`.
    Killed,
}

pub struct Context<'a> {
    pub core: &'a Core,
    pub live: &'a HashMap<String, Value>,
    pub runtime: Runtime<'a>,
}

fn valid_park_args(args: &Value) -> Res<(&str, u64, &str, u64)> {
    let invalid = |what: &str| {
        refuse(
            "HERDR_PARK_INVALID",
            format!("agent.park needs {what}"),
            Value::Null,
        )
    };
    let terminal = args["terminal"]
        .as_str()
        .filter(|t| agents::exact_address(t))
        .ok_or_else(|| invalid("an exact terminal id such as t7 or machine/t7"))?;
    let pid = args["pid"]
        .as_u64()
        .ok_or_else(|| invalid("the agent's pid"))?;
    let session = args["session"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("the agent's session"))?;
    let revision = args["revision"]
        .as_u64()
        .ok_or_else(|| invalid("the owner revision"))?;
    Ok((terminal, pid, session, revision))
}

/// Unfinished work that blocks parking; a non-waking task binding is saved in the session.
fn pending_items(snapshot: &Value) -> Vec<Value> {
    let now = now_ms();
    snapshot["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["endedAt"].is_null())
        .filter(|item| !(item["kind"] == "task" && item["wakes"] == false))
        .map(|item| {
            let mut out = json!({"kind": item["kind"], "summary": item["summary"]});
            if let Some(started) = item["startedAt"].as_u64() {
                out["ageMs"] = json!(now.saturating_sub(started));
            }
            out
        })
        .collect()
}

fn working(reason: &str, items: Vec<Value>) -> Refusal {
    refuse(
        "HERDR_PARK_WORKING",
        format!("The agent is not idle ({reason}); nothing was closed."),
        json!({"reason": reason, "items": items}),
    )
}

/// The checks that prove the child idle, from its core record and a fresh snapshot from its Pi.
fn require_idle(
    ctx: &Context,
    address: &str,
    record: &Value,
    identity: &Value,
    placement: Option<&Value>,
) -> Res<()> {
    let asleep = record["state"] == "asleep";
    let live_word = record["status"]["state"]
        .as_str()
        .or_else(|| record["status"].as_str());
    if asleep {
        // Nothing runs: its hold was released with its Pi, and there is no Pi to ask.
        return Ok(());
    }
    let snapshot = match agents::request(
        ctx.core,
        "agent.inspect",
        &json!({"terminal":address,"pid":identity["pid"],"session":identity["session"],"lines":0}),
        placement,
        None,
        agents::ClosedBy::User,
        &Value::Null,
    ) {
        Ok(result) => result["inspection"].clone(),
        Err(_) => Value::Null,
    };
    let items = if snapshot.is_object() {
        pending_items(&snapshot)
    } else {
        Vec::new()
    };
    if live_word == Some("working") {
        return Err(working("turn", items));
    }
    if snapshot.is_null() {
        return Err(working("unreadable", items));
    }
    if snapshot["busy"] == true {
        return Err(working("busy", items));
    }
    if snapshot["pendingQuestion"].is_string() {
        return Err(working("question", items));
    }
    if !items.is_empty() || snapshot["pendingOmitted"].as_u64().unwrap_or(0) > 0 {
        return Err(working("pending", items));
    }
    if record["hold"] == true {
        return Err(working("hold", items));
    }
    Ok(())
}

fn blocking_nodes(tree: &Value) -> Vec<Value> {
    tree["descendants"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let state = match (node["state"].as_str()?, node["exited"] == true) {
                ("finished", _) => return None,
                ("live", true) => "pi-gone",
                (state, _) => state,
            };
            Some(json!({
                "terminal": node["terminal"], "name": node["name"], "state": state,
                "status": node["status"], "depth": node["depth"], "relation": node["relation"],
            }))
        })
        .collect()
}

/// Close the caller's own idle helper for good and keep a bookmark of it.
pub fn park(ctx: &Context, caller: &Caller, args: &Value, placement: Option<&Value>, placement_current: &dyn Fn() -> bool) -> Res<Value> {
    park_with(ctx, caller, args, placement, placement_current, &mut |_| false)
}

/// `park` with a hook after each durable step; a hook that returns true stops there, as a crash would.
pub fn park_with(
    ctx: &Context,
    caller: &Caller,
    args: &Value,
    placement: Option<&Value>,
    placement_current: &dyn Fn() -> bool,
    hook: &mut dyn FnMut(Step) -> bool,
) -> Res<Value> {
    let (address, pid, session, revision) = valid_park_args(args)?;
    park_impl(
        ctx,
        ParkAuthority::Agent(caller),
        address,
        Some(pid),
        session,
        revision,
        placement,
        placement_current,
        hook,
    )
}

pub(crate) fn park_selection(
    ctx: &Context,
    selection: &Selection,
    placement: Option<&Value>,
    placement_current: &dyn Fn() -> bool,
) -> Res<Value> {
    park_impl(
        ctx,
        ParkAuthority::User {
            owner: &selection.owner,
            placement_current,
        },
        &selection.target.terminal,
        None,
        &selection.target.session,
        selection.revision,
        placement,
        placement_current,
        &mut |_| false,
    )
}

fn check_ownership(
    core: &Core,
    authority: &ParkAuthority<'_>,
    address: &str,
    record: &Value,
    revision: u64,
) -> Res<&'static str> {
    // Authority: the recorded owner at this revision, and a helper that is not tamed or the user's.
    let key = crate::helper_relations::root(address, record)
        .and_then(|root| crate::helper_relations::DocKey::from_root(&root))
        .map_err(|e| refuse("HERDR_PARK_FAILED", e, Value::Null))?;
    let ownership = core.call("doc.get", key.args()).map_err(|e| {
        refuse(
            "HERDR_PARK_FAILED",
            format!("Cannot read who owns {address}: {}", rpc_error(&e)),
            Value::Null,
        )
    })?;
    let resolved = crate::helper_relations::resolve(address, record, &ownership)
        .map_err(|e| refuse("HERDR_PARK_FAILED", e, Value::Null))?;
    if resolved["pending"] == true {
        return Err(refuse(
            "HERDR_PARK_STALE",
            "The agent has not published its Pi identity yet.",
            json!({"reason": "starting"}),
        ));
    }
    let relation = resolved["kind"].as_str();
    if resolved["owner"].is_null() || !matches!(relation, Some("subagent" | "replica")) {
        let relation = (relation == Some("tamed")).then_some("tamed");
        return Err(refuse(
            "HERDR_PARK_NOT_HELPER",
            "Only a sub-agent or replica you started can be parked, not a claimed or user-started agent.",
            json!({"relation": relation}),
        ));
    }
    let (owner_terminal, owner_session) = authority.owner();
    let recorded_owner =
        json!({"terminal": resolved["owner"], "session": resolved["ownerSession"]});
    if resolved["ownerSession"] != owner_session
        || (authority.is_user() && resolved["owner"] != owner_terminal)
        || crate::helper_relations::revision(&ownership) != revision
    {
        return Err(refuse(
            "HERDR_PARK_NOT_OWNER",
            "You are not this agent's owner at that revision.",
            json!({"owner": recorded_owner}),
        ));
    }
    Ok(if relation == Some("replica") {
        "replica"
    } else {
        "subagent"
    })
}

fn unavailable() -> Refusal {
    refuse(
        "HERDR_PARK_UNAVAILABLE",
        "The required Core park capabilities are unavailable.",
        Value::Null,
    )
}

fn require_park_support(core: &Core, address: &str, owner: &str) -> Res<()> {
    if !storage_supported(core) || !core.supports(hc::RECOVERY_RECORD) {
        return Err(unavailable());
    }
    if machine_of(address).is_none() && machine_of(owner).is_none() {
        return Ok(());
    }
    let listing = core
        .call("machine.list", json!({}))
        .map_err(|_| unavailable())?;
    for terminal in [address, owner] {
        let Some(alias) = machine_of(terminal) else {
            continue;
        };
        let matching = listing["machines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|peer| peer["name"] == alias);
        let peers: Vec<_> = matching.collect();
        if peers.len() != 1
            || !peer_can_park(peers[0])
            || core.hello["core"]["id"] == alias
            || core.hello["core"]["name"] == alias
        {
            return Err(unavailable());
        }
    }
    Ok(())
}

fn stale_identity(message: impl Into<String>) -> Refusal {
    refuse("HERDR_PARK_STALE", message, json!({"reason":"identity"}))
}

fn selected_record(core: &Core, address: &str) -> Res<Value> {
    let record = core
        .call("terminal.get", json!({"terminal":address}))
        .map_err(|_| stale_identity(format!("Cannot verify the selected terminal {address}.")))?;
    if record["address"] != address {
        return Err(stale_identity(
            "Core did not return the exact selected address.",
        ));
    }
    Ok(record)
}

fn check_selected_owner(core: &Core, address: &str, session: &str) -> Res<Value> {
    let record = selected_record(core, address)?;
    let identity =
        json!({"pid":agents::pi_label(&record).map(|p| p["pid"].clone()),"session":session});
    if record["state"] == "asleep" {
        agents::validate_sleeping_identity(&record, &identity).map(|_| ())
    } else {
        agents::validate_identity(&record, &identity)
    }
    .map_err(stale_identity)?;
    Ok(record)
}

fn lookup_caller_name(core: &Core, caller: &Caller) -> Option<String> {
    let record = selected_record(core, caller.terminal).ok()?;
    let identity = json!({"pid":caller.pid, "session":caller.session});
    agents::validate_identity(&record, &identity).ok()?;
    owner_display_name(caller.terminal, &record)
}

fn check_descendants(ctx: &Context, address: &str, fresh: bool) -> Res<()> {
    let failure = || {
        refuse(
            "HERDR_PARK_FAILED",
            format!("Cannot verify what {address} owns."),
            Value::Null,
        )
    };
    let tree = if fresh {
        let listing = ctx
            .core
            .call("terminal.list", json!({"all":true}))
            .map_err(|_| failure())?;
        let mut live: HashMap<String, Value> = listing["terminals"]
            .as_array()
            .ok_or_else(failure)?
            .iter()
            .filter_map(|record| Some((record["address"].as_str()?.to_owned(), record.clone())))
            .collect();
        if !live.contains_key(address) {
            return Err(failure());
        }
        // Core lists peers on a best-effort basis. A previously observed live Pi
        // missing from the list still needs verification, not silent omission.
        for (terminal, _) in ctx
            .live
            .iter()
            .filter(|(_, record)| alive(record) && crate::descendants::candidate(record))
        {
            if !live.contains_key(terminal) {
                match ctx.core.call("terminal.get", json!({"terminal":terminal})) {
                    Ok(current) if current["address"] == terminal.as_str() => {
                        live.insert(terminal.clone(), current);
                    }
                    Err(error) if hc::error_kind(&error) == Some("not_found") => {}
                    _ => return Err(failure()),
                }
            }
        }
        let candidates: Vec<String> = live
            .iter()
            .filter(|(_, record)| alive(record) && crate::descendants::candidate(record))
            .map(|(terminal, _)| terminal.clone())
            .collect();
        let resolved =
            crate::helper_relations::Cache::default().read(ctx.core, &candidates, &HashMap::new());
        if candidates.iter().any(|terminal| {
            let item = &resolved[terminal];
            item.get("owner").is_none() || item["pending"] == true || !item["error"].is_null()
        }) {
            return Err(failure());
        }
        crate::descendants::build(&live, &resolved, Some(address))
    } else {
        crate::descendants::compute(ctx.core, ctx.live, Some(address))
    }
    .map_err(|_| failure())?;
    let nodes = blocking_nodes(&tree);
    if !nodes.is_empty() {
        return Err(refuse(
            "HERDR_PARK_DESCENDANTS",
            format!(
                "{address} still owns {} agent(s); nothing was closed.",
                nodes.len()
            ),
            json!({"nodes":nodes}),
        ));
    }
    Ok(())
}

fn park_impl(
    ctx: &Context,
    authority: ParkAuthority<'_>,
    address: &str,
    pid: Option<u64>,
    session: &str,
    revision: u64,
    placement: Option<&Value>,
    placement_current: &dyn Fn() -> bool,
    hook: &mut dyn FnMut(Step) -> bool,
) -> Res<Value> {
    let (owner_terminal, owner_session) = authority.owner();
    let name = doc_name(owner_session);
    let selected_owner_name = if authority.is_user() {
        require_park_support(ctx.core, address, owner_terminal)?;
        let record = check_selected_owner(ctx.core, owner_terminal, owner_session)?;
        owner_display_name(owner_terminal, &record)
    } else {
        None
    };
    let _park = park_claim(ctx.core, &name).ok_or_else(|| {
        refuse(
            "HERDR_PARK_CONFLICT",
            "A park or reconciliation is in progress; retry.",
            Value::Null,
        )
    })?;
    // A repeated park of the same terminal and session returns its item: safe after an unknown outcome.
    reconcile_locked(ctx.core, &name, ctx.live, true);
    let (doc, _) = read_document(ctx.core, &name)?;
    if let Some((_, item)) = items(&doc).find(|(_, item)| {
        matches!(text(item, "state"), "closing" | "parked")
            && item["terminal"] == address
            && item["child"]["session"] == session
    }) {
        if item["state"] == "closing" {
            return Err(unknown(
                "HERDR_PARK_FAILED",
                "The earlier park has not settled; read the parked list before retrying.",
            ));
        }
        return Ok(park_reply(item, None, true));
    }

    let gone = |e: &anyhow::Error| {
        refuse(
            "HERDR_PARK_STALE",
            format!("Cannot inspect {address}: {}", rpc_error(e)),
            json!({"reason": "gone"}),
        )
    };
    let record = ctx
        .core
        .call("terminal.get", json!({"terminal": address}))
        .map_err(|e| gone(&e))?;
    if record["address"].as_str().is_none_or(|actual| {
        actual != address && actual != address.rsplit('/').next().unwrap_or(address)
    }) {
        return Err(refuse(
            "HERDR_PARK_STALE",
            "The selector resolved through a display name. Use the stable terminal id.",
            json!({"reason": "address"}),
        ));
    }
    if authority.is_user() && record["address"] != address {
        return Err(stale_identity(
            "Core did not return the exact selected address.",
        ));
    }
    let pid = pid
        .or_else(|| agents::pi_label(&record).and_then(|label| label["pid"].as_u64()))
        .ok_or_else(|| stale_identity("The selected target no longer has a Pi identity."))?;
    let identity = json!({"pid": pid, "session": session});
    let identified = if record["state"] == "asleep" {
        agents::validate_sleeping_identity(&record, &identity).map(|_| ())
    } else {
        agents::validate_identity(&record, &identity)
    };
    identified.map_err(|message| {
        let reason = if message.contains("No current Pi identity") {
            "pi-gone"
        } else {
            "identity"
        };
        refuse("HERDR_PARK_STALE", message, json!({"reason": reason}))
    })?;

    let relation = check_ownership(ctx.core, &authority, address, &record, revision)?;

    // A paneless helper has no tab to protect; any existing tab must be dedicated.
    let paneless = placement.is_none();
    if !paneless && agents::require_dedicated(placement).is_err() {
        return Err(refuse(
            "HERDR_PARK_SPLIT_TAB",
            "The agent's tab holds other panes; only an agent in its own tab can be parked.",
            Value::Null,
        ));
    }

    check_descendants(ctx, address, authority.is_user())?;
    require_idle(ctx, address, &record, &identity, placement)?;

    // The recovery record must reopen the same Pi session.
    let machine = machine_of(address);
    let not_reopenable = |reason: String| {
        refuse(
            "HERDR_PARK_NOT_REOPENABLE",
            "This agent cannot be reopened faithfully; delete it instead.",
            json!({"reason": reason}),
        )
    };
    let recovery = record["recovery"]
        .as_object()
        .ok_or_else(|| not_reopenable("no recovery record".into()))?;
    let command: Vec<String> = recovery
        .get("command")
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let runtime = (ctx.runtime)(machine)
        .map_err(|e| not_reopenable(format!("the Pi runtime could not be verified: {e}")))?;
    let (command, recovery_profile) = if crate::pi_install::is_direct_pi(&command) {
        (command, None)
    } else if record["labels"]["herdr.rpc.headless"] == "true" {
        let (command, profile) =
            headless_recovery_command(ctx.core, address, &record, session, &runtime)
                .map_err(not_reopenable)?;
        (command, Some(profile))
    } else if record["labels"]["herdr.view"] == "gui-v2" {
        let (command, profile) =
            visible_recovery_command(ctx.core, address, &record, session, &runtime)
                .map_err(not_reopenable)?;
        (command, Some(profile))
    } else {
        return Err(not_reopenable(
            "the recovery record is not a direct Pi or verified pane recovery".into(),
        ));
    };
    let parsed = parse_command(&command);
    let file = parsed
        .session_file
        .filter(|file| absolute_session_file(file))
        .ok_or_else(|| not_reopenable("no absolute --session file".into()))?;
    let folder = recovery
        .get("folder")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match exists(ctx.core, &command[0], machine, &file, &folder) {
        Ok((true, true)) => {}
        Ok((false, _)) => return Err(not_reopenable("the session file is missing".into())),
        Ok((_, false)) => return Err(not_reopenable("the folder is missing".into())),
        Err(e) => return Err(not_reopenable(e)),
    }

    // Write ahead.
    let owner_name = match &authority {
        ParkAuthority::Agent(caller) => lookup_caller_name(ctx.core, caller),
        ParkAuthority::User { .. } => selected_owner_name,
    };
    let owner = owner_value(owner_terminal, owner_session, owner_name.as_deref());
    let labels = &record["labels"];
    let agent_name = labels["herdr.helper-name"]
        .as_str()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| record["name"].as_str().filter(|n| !n.is_empty()))
        .unwrap_or(address)
        .to_owned();
    let task: String = labels["herdr.launch-assignment"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(TASK_CHARS)
        .collect();
    let status = agents::summary(address, &record, None)["status"]
        .as_str()
        .map(str::to_owned);
    let now = now_ms();
    let id = std::cell::RefCell::new(String::new());
    update(ctx.core, &name, Some(&owner), |doc| {
        prune_restored(doc, now, false);
        if items(doc).count() >= ITEM_LIMIT {
            prune_restored(doc, now, true);
        }
        if items(doc).count() >= ITEM_LIMIT {
            return Err(refuse(
                "HERDR_PARK_FULL",
                format!("You already hold {ITEM_LIMIT} parked agents; forget one first."),
                json!({"limit": ITEM_LIMIT, "items": items(doc).map(|(_, item)| item_summary(item)).collect::<Vec<_>>()}),
            ));
        }
        let new = new_id(doc);
        let mut item = json!({
            "id": new, "name": unique_name(doc, &agent_name), "state": "closing", "relation": relation, "parkedAt": now,
            "headless": crate::helper_relations::is_headless(&record),
            "userFocus": record["labels"]["herdr.helper-user-focus"] == "true",
            "parkedBy": if authority.is_user() { json!({"user":true}) } else { json!({"terminal":owner_terminal,"session":owner_session}) },
            "child": {
                "session": session, "sessionFile": file, "folder": folder, "machine": machine.unwrap_or_default(),
                "model": parsed.model, "thinking": parsed.thinking, "depth": parsed.depth,
            },
            "recover": {"command": command, "folder": recovery.get("folder"), "env": recordable(recovery.get("env").unwrap_or(&Value::Null))},
            "task": task, "lastStatus": status, "terminal": address,
        });
        if let Some(profile) = &recovery_profile {
            item["headlessProfile"] = json!(profile);
        }
        *id.borrow_mut() = new.clone();
        doc["items"][&new] = item;
        Ok(())
    })?;
    let id = id.into_inner();
    if hook(Step::WrittenAhead) {
        return Err(unknown(
            "HERDR_PARK_FAILED",
            "stopped after the write-ahead (test)",
        ));
    }

    // Recheck, then close exactly as agent.remove does. The local gate prevents
    // concurrent ownership mutations through this App during the final checks.
    let mut gate = None;
    let preclose = (|| {
        if let ParkAuthority::User {
            placement_current, ..
        } = &authority
        {
            gate = Some(crate::ownership_transfer::GATE.try_lock().map_err(|_| {
                refuse(
                    "HERDR_PARK_CONFLICT",
                    "Another ownership change is in progress.",
                    Value::Null,
                )
            })?);
            check_descendants(ctx, address, true)?;
            let current = selected_record(ctx.core, address)?;
            if current["state"] == "asleep" {
                agents::validate_sleeping_identity(&current, &identity).map(|_| ())
            } else {
                agents::validate_identity(&current, &identity)
            }
            .map_err(stale_identity)?;
            if current["recovery"] != record["recovery"] {
                return Err(stale_identity(
                    "The selected target's recovery record changed.",
                ));
            }
            require_idle(ctx, address, &current, &identity, placement)?;
            check_selected_owner(ctx.core, owner_terminal, owner_session)?;
            check_ownership(ctx.core, &authority, address, &current, revision)?;
            if !placement_current() {
                return Err(refuse(
                    "HERDR_PARK_SPLIT_TAB",
                    "The agent's tab changed; try again.",
                    Value::Null,
                ));
            }
        }
        // The extracted plan belongs to this exact recovery record. An agent's
        // caller, like a user selection, must not park a replacement process.
        if record["labels"]["herdr.rpc.headless"] == "true"
            || record["labels"]["herdr.view"] == "gui-v2"
        {
            let current = ctx
                .core
                .call("terminal.get", json!({"terminal": address}))
                .map_err(|error| {
                    stale_identity(format!(
                        "Cannot recheck the selected target: {}",
                        rpc_error(&error)
                    ))
                })?;
            if current["state"] == "asleep" {
                agents::validate_sleeping_identity(&current, &identity).map(|_| ())
            } else {
                agents::validate_identity(&current, &identity)
            }
            .map_err(stale_identity)?;
            if current["recovery"] != record["recovery"]
                || current["labels"]["herdr.rpc"] != record["labels"]["herdr.rpc"]
            {
                return Err(stale_identity(
                    "The selected target's recovery record changed.",
                ));
            }
        }
        let current = ctx.core.terminal_get(address, &["state", "status", "hold"]);
        if !current.as_ref().is_ok_and(|now| {
            now["state"] == "asleep"
                || (now["hold"] != true
                    && now["status"]["state"]
                        .as_str()
                        .or_else(|| now["status"].as_str())
                        != Some("working"))
        }) {
            return Err(working("turn", Vec::new()));
        }
        Ok(())
    })();
    if let Err(failure) = preclose {
        drop_item(ctx.core, &name, &id)?;
        return Err(failure);
    }
    let args = json!({"terminal": address, "pid": pid, "session": session});
    let closed_by = if authority.is_user() {
        agents::ClosedBy::User
    } else {
        agents::ClosedBy::Agent { terminal: owner_terminal, session: owner_session }
    };
    let placement_changed = std::cell::Cell::new(false);
    let closed = if paneless {
        agents::remove_parked(ctx.core, &args, closed_by, || {
            if placement_current() {
                Ok(())
            } else {
                placement_changed.set(true);
                Err("The agent's placement changed; try again.".into())
            }
        })
    } else {
        agents::request(ctx.core, "agent.remove", &args, placement, None, closed_by, &Value::Null)
    };
    drop(gate);
    let removal = match closed {
        Err(_) if placement_changed.get() => {
            drop_item(ctx.core, &name, &id)?;
            return Err(refuse("HERDR_PARK_SPLIT_TAB", "The agent's placement changed; try again.", Value::Null));
        }
        Ok(removal) => removal,
        Err(message) => {
            // Still running: the park never happened. Otherwise reconciliation settles it.
            if authority.is_user() {
                return Err(unknown(
                    "HERDR_PARK_FAILED",
                    format!("The agent's close was not confirmed: {message}"),
                ));
            }
            let running = ctx
                .core
                .terminal_get(address, &["state"])
                .is_ok_and(|now| alive(&now));
            if running {
                drop_item(ctx.core, &name, &id)?;
                return Err(refuse(
                    "HERDR_PARK_FAILED",
                    format!("The agent could not be closed: {message}"),
                    Value::Null,
                ));
            }
            return Err(unknown(
                "HERDR_PARK_FAILED",
                format!("The agent may have been closed: {message}"),
            ));
        }
    };
    if hook(Step::Killed) {
        return Err(unknown(
            "HERDR_PARK_FAILED",
            "stopped after the kill (test)",
        ));
    }

    // Commit. A failure here leaves `closing` for reconciliation to promote: the terminal is gone.
    let committed = update(ctx.core, &name, None, |doc| {
        if let Some(item) = doc["items"]
            .get_mut(&id)
            .filter(|item| item["state"] == "closing")
        {
            item["state"] = json!("parked");
        }
        Ok(())
    });
    if let Err(error) = committed {
        tracing::warn!("cannot commit parked bookmark {id}: {}", error.message);
    }
    let (doc, _) = read_document(ctx.core, &name).map_err(|e| unknown(e.code, e.message))?;
    let item = doc["items"]
        .get(&id)
        .filter(|item| item["state"] == "parked")
        .ok_or_else(|| {
            unknown(
                "HERDR_PARK_FAILED",
                "The agent closed but its bookmark is not confirmed.",
            )
        })?;
    Ok(park_reply(item, removal.get("exit"), false))
}

fn park_reply(item: &Value, exit: Option<&Value>, repeated: bool) -> Value {
    let mut reply = json!({
        "outcome": "parked", "bookmark": item["id"], "name": item["name"], "terminal": item["terminal"],
        "session": item["child"]["session"], "sessionFile": item["child"]["sessionFile"], "relation": item["relation"],
    });
    if let Some(exit) = exit {
        reply["exit"] = exit.clone();
    }
    if repeated {
        reply["repeated"] = json!(true);
    }
    reply
}

fn drop_item(core: &Core, name: &str, id: &str) -> Res<()> {
    update(core, name, None, |doc| {
        if let Some(map) = doc["items"].as_object_mut() {
            map.remove(id);
        }
        Ok(())
    })
}

// ---- reconciliation

/// Settle what a crash or an interrupted restore left in one document. Best effort: whatever cannot be
/// decided now stays for the next read.
pub fn reconcile_document(core: &Core, name: &str, live: &HashMap<String, Value>) {
    reconcile_with(core, name, live, true);
}

/// `settle_restores` is false when the caller has no view of the running terminals (App start): a restore
/// can only be confirmed or put back by someone who can see them.
fn reconcile_with(core: &Core, name: &str, live: &HashMap<String, Value>, settle_restores: bool) {
    let Some(_park) = park_claim(core, name) else {
        return;
    };
    reconcile_locked(core, name, live, settle_restores);
}

fn reconcile_locked(core: &Core, name: &str, live: &HashMap<String, Value>, settle_restores: bool) {
    let Ok((doc, _)) = read_document(core, name) else {
        return;
    };
    let now = now_ms();
    let mut promote: Vec<String> = Vec::new();
    let mut drop: Vec<String> = Vec::new();
    let mut put_back: Vec<String> = Vec::new();
    let mut user_restored = Vec::new();
    for (id, item) in items(&doc) {
        match text(item, "state") {
            "closing" => {
                let Some(terminal) = item["terminal"].as_str() else {
                    continue;
                };
                match core.terminal_get(terminal, &["state"]) {
                    Ok(record) if alive(&record) => drop.push(id.clone()),
                    Ok(_) => promote.push(id.clone()),
                    Err(error) if hc::error_kind(&error) == Some("not_found") => {
                        promote.push(id.clone())
                    }
                    Err(_) => {}
                }
            }
            "restoring" if settle_restores => {
                let session = text(&item["child"], "session");
                if let Some(terminal) = running_session(live, session) {
                    if item["restore"]["byUser"] == true {
                        user_restored.push((id.clone(), terminal.to_owned()));
                    } else {
                        drop.push(id.clone());
                    }
                } else if now.saturating_sub(item["restore"]["startedAt"].as_u64().unwrap_or(0))
                    > RESTORE_STALE_MS
                {
                    put_back.push(id.clone());
                }
            }
            "restored-by-user" => {
                if now.saturating_sub(item["restoredAt"].as_u64().unwrap_or(0))
                    > USER_RESTORE_KEEP_MS
                {
                    drop.push(id.clone());
                }
            }
            _ => {}
        }
    }
    if promote.is_empty() && drop.is_empty() && put_back.is_empty() && user_restored.is_empty() {
        return;
    }
    let original = doc;
    let result = update(core, name, None, |doc| {
        for id in &promote {
            if let Some(item) = doc["items"]
                .get_mut(id)
                .filter(|item| item["state"] == "closing")
            {
                item["state"] = json!("parked");
            }
        }
        for (id, terminal) in &user_restored {
            if let Some(item) = doc["items"]
                .get_mut(id)
                .filter(|item| **item == original["items"][id])
            {
                item["state"] = json!("restored-by-user");
                item["restore"]["terminal"] = json!(terminal);
                item["restoredAt"] = json!(now);
            }
        }
        for id in &put_back {
            if let Some(item) = doc["items"]
                .get_mut(id)
                .filter(|item| **item == original["items"][id])
            {
                item["state"] = json!("parked");
                item.as_object_mut().map(|fields| fields.remove("restore"));
            }
        }
        if let Some(map) = doc["items"].as_object_mut() {
            for id in &drop {
                if map.get(id) == original["items"].get(id) {
                    map.remove(id);
                }
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        tracing::warn!("cannot reconcile parked bookmarks: {}", error.message);
    }
}

/// Every owner's document, at App start and when the user lists them.
fn document_names(core: &Core) -> Res<Vec<String>> {
    let listing = core
        .call("doc.list", json!({"prefix":"hp."}))
        .map_err(|e| {
            refuse(
                "HERDR_PARK_FAILED",
                format!("Cannot list parked bookmarks: {}", rpc_error(&e)),
                Value::Null,
            )
        })?;
    let docs = listing["docs"].as_array().ok_or_else(|| {
        refuse(
            "HERDR_PARK_FAILED",
            "Core returned an invalid parked document list.",
            Value::Null,
        )
    })?;
    Ok(docs
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .filter(|name| is_doc_name(name))
        .map(str::to_owned)
        .collect())
}

/// App start: settle every owner's interrupted parks.
pub fn reconcile_all(core: &Core, live: &HashMap<String, Value>) {
    for name in document_names(core).unwrap_or_default() {
        reconcile_with(core, &name, live, false);
    }
}

// ---- list and forget

fn owner_closed(live: &HashMap<String, Value>, doc: &Value) -> bool {
    doc["owner"]["session"]
        .as_str()
        .is_none_or(|session| running_session(live, session).is_none())
}

/// The bookmarks of the caller, or for the user (no caller) of one owner session or all.
pub fn list(
    core: &Core,
    caller: Option<&Caller>,
    args: &Value,
    live: &HashMap<String, Value>,
) -> Res<Value> {
    let names = match (caller, args["owner"].as_str()) {
        (Some(_), Some(_)) => {
            return Err(refuse(
                "HERDR_PARK_INVALID",
                "A Pi sees only its own bookmarks; owner is for the user.",
                Value::Null,
            ));
        }
        (Some(caller), None) => vec![doc_name(caller.session)],
        (None, Some(session)) => vec![doc_name(session)],
        (None, None) => document_names(core)?,
    };
    let mut out = Vec::new();
    for name in names {
        reconcile_document(core, &name, live);
        let (doc, _) = read_document(core, &name)?;
        let closed = owner_closed(live, &doc);
        for (_, item) in items(&doc).filter(|(_, item)| text(item, "state") != "closing") {
            let mut shown = view(item);
            if caller.is_none() {
                shown["owner"] = doc["owner"].clone();
                shown["ownerClosed"] = json!(closed);
            }
            out.push(shown);
        }
    }
    out.sort_by(|a, b| {
        a["parkedAt"]
            .as_u64()
            .cmp(&b["parkedAt"].as_u64())
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    Ok(json!({"items": out}))
}

/// The document holding `id`: the caller's own, or for the user the only one that has it.
fn locate(core: &Core, caller: Option<&Caller>, id: &str) -> Res<(String, Value)> {
    let unknown_id = || {
        refuse(
            "HERDR_PARK_UNKNOWN",
            format!("No parked agent {id:?} of yours."),
            json!({"id": id}),
        )
    };
    let names = match caller {
        Some(caller) => vec![doc_name(caller.session)],
        None => document_names(core)?,
    };
    let mut found = None;
    for name in names {
        let (doc, _) = read_document(core, &name)?;
        if doc["items"].get(id).is_some() {
            if found.is_some() {
                return Err(refuse(
                    "HERDR_PARK_UNKNOWN",
                    format!("Parked id {id:?} is ambiguous."),
                    json!({"id": id}),
                ));
            }
            found = Some((name, doc));
        }
    }
    found.ok_or_else(unknown_id)
}

pub fn forget(
    core: &Core,
    caller: Option<&Caller>,
    args: &Value,
    live: &HashMap<String, Value>,
) -> Res<Value> {
    let id = args["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            refuse(
                "HERDR_PARK_INVALID",
                "agent.parked.forget needs id",
                Value::Null,
            )
        })?;
    let (name, _) = locate(core, caller, id)?;
    reconcile_document(core, &name, live);
    update(core, &name, None, |doc| {
        let item = doc["items"].get(id).ok_or_else(|| {
            refuse(
                "HERDR_PARK_UNKNOWN",
                format!("No parked agent {id:?} of yours."),
                json!({"id": id}),
            )
        })?;
        if item["state"] == "closing" {
            return Err(refuse(
                "HERDR_PARK_CONFLICT",
                "The park is still in progress.",
                Value::Null,
            ));
        }
        if item["state"] == "restoring" {
            return Err(restore_busy(&item["restore"]["requestId"]));
        }
        let removed = json!({"outcome": "forgotten", "id": id, "name": item["name"]});
        doc["items"].as_object_mut().map(|map| map.remove(id));
        Ok(removed)
    })
}

// ---- restore

/// Everything the window needs to launch, and the worker to finish, one restore.
#[derive(Debug)]
pub struct Prepared {
    pub doc: String,
    pub id: String,
    pub request_id: String,
    pub name: String,
    pub relation: String,
    /// The bookmark was headless, or its restorer is: the restored agent is headless too.
    pub headless: bool,
    /// The original subagent explicitly requested access to the user.
    pub user_focus: bool,
    /// A GUI helper's direct RPC transport is independent of its access policy.
    pub gui_v2_transport: bool,
    pub task: String,
    pub session: String,
    pub session_file: String,
    pub folder: String,
    pub machine: Option<String>,
    pub command: Vec<String>,
    /// Launch variables captured with a verified headless recovery plan.
    pub recovery_env: Option<std::collections::BTreeMap<String, String>>,
    /// The first task, already tagged with its sender.
    pub message: Option<String>,
    /// The caller's terminal and session when an agent restores; None when the user does.
    pub owner: Option<(String, String)>,
    /// The terminal an earlier call of the same request already started.
    pub started: Option<String>,
    previous_launch: Value,
}

fn restore_busy(request_id: &Value) -> Refusal {
    refuse(
        "HERDR_PARK_BUSY",
        "A restore of this agent is in progress.",
        json!({"requestId": request_id}),
    )
}

/// One line for a message sender, as `hc send` writes it.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn hc_tag(terminal: &str, name: Option<&str>, message: &str) -> String {
    let name = one_line(name.unwrap_or_default());
    let sender = if name.is_empty() || name == terminal {
        terminal.to_owned()
    } else {
        format!("{terminal} {name}")
    };
    format!("<hc from=\"{}\">{message}</hc>", sender.replace('"', "'"))
}

pub fn prepare_restore(ctx: &Context, caller: Option<&Caller>, args: &Value) -> Res<Prepared> {
    let invalid = |what: &str| {
        refuse(
            "HERDR_PARK_INVALID",
            format!("agent.restore needs {what}"),
            Value::Null,
        )
    };
    let id = args["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| invalid("id"))?;
    let request_id = match args["requestId"]
        .as_str()
        .filter(|r| !r.is_empty() && r.len() <= 200)
    {
        Some(request) => request.to_owned(),
        None if caller.is_none() && args["requestId"].is_null() => {
            format!("user-{:016x}", random_u64())
        }
        None => return Err(invalid("requestId")),
    };
    let message = match &args["message"] {
        Value::Null => None,
        Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
        Value::String(_) => None,
        _ => return Err(invalid("message to be text")),
    };
    let (name, _) = locate(ctx.core, caller, id)?;
    reconcile_document(ctx.core, &name, ctx.live);
    let (doc, _) = read_document(ctx.core, &name)?;
    let item = doc["items"].get(id).cloned().ok_or_else(|| {
        refuse(
            "HERDR_PARK_UNKNOWN",
            format!("No parked agent {id:?} of yours."),
            json!({"id": id}),
        )
    })?;
    let session = text(&item["child"], "session").to_owned();

    // The session may already run: one this call started earlier is the answer; anything else refuses.
    let running = running_session(ctx.live, &session).map(str::to_owned);
    let mut started = None;
    match text(&item, "state") {
        "restored-by-user"
            if caller.is_none() && item["restore"]["requestId"] == request_id.as_str() =>
        {
            started = item["restore"]["terminal"].as_str().map(str::to_owned);
            if started.is_none() {
                return Err(restore_busy(&item["restore"]["requestId"]));
            }
        }
        "restored-by-user" => {
            return Err(refuse(
                "HERDR_PARK_RESTORED_BY_USER",
                "The user already restored this agent; claim it with tame.",
                json!({"terminal": item["restore"]["terminal"]}),
            ));
        }
        "restoring" => {
            if item["restore"]["requestId"] != request_id.as_str()
                || (item["restore"]["byUser"] == true) != caller.is_none()
            {
                return Err(restore_busy(&item["restore"]["requestId"]));
            }
            started = item["restore"]["terminal"].as_str().map(str::to_owned);
            if started.is_none() {
                // The first caller owns the launch even before it can record the new terminal.
                return Err(restore_busy(&item["restore"]["requestId"]));
            }
        }
        "parked" => {}
        _ => {
            return Err(refuse(
                "HERDR_PARK_CONFLICT",
                "This bookmark is still being settled; retry.",
                Value::Null,
            ));
        }
    }
    if let Some(terminal) = running.filter(|terminal| started.as_deref() != Some(terminal)) {
        return Err(refuse(
            "HERDR_PARK_SESSION_OPEN",
            format!("This session already runs in {terminal}."),
            json!({"terminal": terminal}),
        ));
    }

    let machine = item["child"]["machine"]
        .as_str()
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    let unavailable = |reason: &str, detail: String| {
        refuse(
            "HERDR_PARK_UNAVAILABLE",
            format!("Cannot restore: {detail}"),
            json!({"reason": reason, "detail": detail}),
        )
    };
    if let Some(machine) = &machine {
        let catalog = hc::machine_catalog(ctx.core).map_err(|e| unavailable("machine", e))?;
        let connected = catalog["machines"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m["name"] == machine.as_str() && m["state"] == "connected");
        if !connected {
            return Err(unavailable(
                "machine",
                format!("the machine {machine} is not connected"),
            ));
        }
    }
    // Only the verified headless bookmark format captures an environment we
    // can restore; older and TUI bookmarks retain their existing behavior.
    let recovery_env = if item.get("headlessProfile").is_some() {
        let env = item["recover"].get("env").ok_or_else(|| {
            unavailable(
                "environment",
                "the saved launch environment is missing".into(),
            )
        })?;
        hc::restore_env(Some(env)).map_err(|error| unavailable("environment", error))?
    } else {
        None
    };
    let mut command: Vec<String> = item["recover"]["command"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    let runtime = (ctx.runtime)(machine.as_deref()).map_err(|e| {
        refuse(
            "HERDR_PARK_LAUNCH_FAILED",
            format!("Cannot start Pi with the Herdr integration: {e}"),
            Value::Null,
        )
    })?;
    if command.len() < 2 {
        return Err(unavailable(
            "file",
            "the bookmark has no recorded Pi command".into(),
        ));
    }
    // A Pi update can move its entry point; the rest of the recorded command stays as it was.
    if runtime.len() == 2 && command[..2] != runtime[..] {
        command.splice(0..2, runtime.iter().cloned());
    }
    if started.is_none() {
        let file = text(&item["child"], "sessionFile");
        let folder = text(&item["child"], "folder");
        match exists(ctx.core, &command[0], machine.as_deref(), file, folder) {
            Ok((true, true)) => {}
            Ok((false, _)) => {
                return Err(unavailable(
                    "file",
                    format!("the session file {file} is gone"),
                ));
            }
            Ok((_, false)) => {
                return Err(unavailable(
                    "folder",
                    format!("the folder {folder} is gone"),
                ));
            }
            Err(e) => return Err(unavailable("machine", e)),
        }
    }
    // Only a new headless bookmark with a profile recorded in its verified
    // plan can prove this value. Older records did not capture inherited env.
    if started.is_none()
        && let Some(profile) = item.get("headlessProfile")
    {
        let folder = text(&item["child"], "folder");
        // Resolve the effective profile on the target, with the saved override
        // that terminal.run will apply, rather than the Core environment alone.
        let saved_override = agent_dir_argument(&command)
            .map_err(|error| unavailable("headless-profile", error))?
            .or_else(|| {
                recovery_env
                    .as_ref()
                    .and_then(|env| env.get("PI_CODING_AGENT_DIR"))
            });
        match matches_agent_dir(
            ctx.core,
            &command[0],
            machine.as_deref(),
            folder,
            profile,
            saved_override,
        ) {
            Ok(true) => {}
            Ok(false) => {
                return Err(unavailable(
                    "profile",
                    "the target Core's Pi profile differs from this bookmark".into(),
                ));
            }
            Err(error) => return Err(unavailable("profile", error)),
        }
    }
    let now = now_ms();
    if started.is_none() {
        update(ctx.core, &name, None, |doc| {
            let item = doc["items"].get_mut(id).ok_or_else(|| {
                refuse(
                    "HERDR_PARK_UNKNOWN",
                    format!("No parked agent {id:?} of yours."),
                    json!({"id": id}),
                )
            })?;
            match text(item, "state") {
                "parked" => {}
                "restoring" => return Err(restore_busy(&item["restore"]["requestId"])),
                "restored-by-user" => {
                    return Err(refuse(
                        "HERDR_PARK_RESTORED_BY_USER",
                        "The user already restored this agent; claim it with tame.",
                        json!({"terminal": item["restore"]["terminal"]}),
                    ));
                }
                _ => {
                    return Err(refuse(
                        "HERDR_PARK_CONFLICT",
                        "This bookmark changed; retry.",
                        Value::Null,
                    ));
                }
            }
            item["state"] = json!("restoring");
            item["restore"] =
                json!({"requestId": request_id, "startedAt": now, "byUser": caller.is_none()});
            Ok(())
        })?;
    }
    let tagged = message.map(|text| match caller {
        Some(caller) => {
            let from = ctx.live.get(caller.terminal).and_then(|record| record["name"].as_str());
            hc_tag(caller.terminal, from, &format!("You were parked and are restored by your owner; your conversation is unchanged.\n\n{text}"))
        }
        None => text,
    });
    // Old paneless placement was independent of Pi's user-facing capability.
    // Missing capability data defaults to visible so questions remain discoverable.
    let headless = item["headless"] == true
        || item["recover"]["env"][crate::helper_relations::HEADLESS_ENV] == "1"
        || caller.is_some_and(|caller| {
            ctx.live.get(caller.terminal).is_some_and(crate::helper_relations::is_headless)
        });
    let user_focus = !headless && (item["userFocus"] == true
        || matches!(text(&item, "relation"), "subagent" | "replica"));
    Ok(Prepared {
        doc: name,
        id: id.to_owned(),
        request_id,
        name: text(&item, "name").to_owned(),
        relation: text(&item, "relation").to_owned(),
        headless,
        user_focus,
        gui_v2_transport: caller.is_some_and(|caller| {
            ctx.live.get(caller.terminal).is_some_and(crate::helper_relations::uses_gui_v2)
        }),
        task: text(&item, "task").to_owned(),
        session,
        session_file: text(&item["child"], "sessionFile").to_owned(),
        folder: text(&item["child"], "folder").to_owned(),
        machine,
        command,
        message: tagged,
        recovery_env,
        owner: caller.map(|caller| (caller.terminal.to_owned(), caller.session.to_owned())),
        started,
        previous_launch: item["restore"].clone(),
    })
}

/// The `space.new` arguments of a restore: the recorded command verbatim, in a new unfocused space
/// named after the agent. A taken terminal name gets `-2` from the launch itself.
pub fn launch_args(prepared: &Prepared) -> Value {
    let mut args = json!({
        "name": prepared.name, "tab": prepared.name, "folder": prepared.folder, "argv": prepared.command,
        "focus": false, "machine": prepared.machine.clone().unwrap_or_default(),
    });
    if let Some(message) = &prepared.message {
        args["task"] = json!(message);
    }
    args
}

/// The owner a launch binds: the verified caller and the bookmark's relation, with the original
/// assignment kept as the launch label. A user's headless restore carries only its launch metadata.
pub fn launch_owner(prepared: &Prepared) -> Option<Value> {
    let mut owner = match prepared.owner.as_ref() {
        Some((terminal, session)) => {
            json!({"terminal": terminal, "session": session, "relation": prepared.relation, "assignment": prepared.task})
        }
        // A user restore carries launch marks without an ownership binding.
        None if prepared.headless || prepared.user_focus => json!({}),
        None => return None,
    };
    if prepared.headless {
        owner["headless"] = json!(true);
    }
    if prepared.gui_v2_transport {
        owner["guiV2Transport"] = json!(true);
    }
    if prepared.user_focus && !prepared.headless {
        owner["userFocus"] = json!(true);
    }
    if let Some(env) = &prepared.recovery_env {
        owner["restoreEnv"] = json!(env);
    }
    Some(owner)
}

/// After the launch: settle the item and wait briefly for the new Pi to publish its session.
pub fn finish_restore(
    core: &Core,
    prepared: &Prepared,
    launched: &Value,
    wait: Duration,
) -> Res<Value> {
    if let Some(error) = launched["error"].as_str() {
        if prepared.started.is_none() {
            let result = update(core, &prepared.doc, None, |doc| {
                if let Some(item) = doc["items"].get_mut(&prepared.id).filter(|item| {
                    item["state"] == "restoring"
                        && item["restore"]["requestId"] == prepared.request_id.as_str()
                }) {
                    item["state"] = json!("parked");
                    item.as_object_mut().map(|fields| fields.remove("restore"));
                }
                Ok(())
            });
            if let Err(failure) = result {
                tracing::warn!(
                    "cannot put parked bookmark {} back: {}",
                    prepared.id,
                    failure.message
                );
            }
        }
        return Err(refuse(
            "HERDR_PARK_LAUNCH_FAILED",
            format!("The agent could not be restarted: {error}"),
            Value::Null,
        ));
    }
    let terminal = launched["terminal"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| prepared.started.clone())
        .ok_or_else(|| unknown("HERDR_PARK_FAILED", "The launch returned no terminal."))?;
    let by_user = prepared.owner.is_none();
    let now = now_ms();
    let marked = update(core, &prepared.doc, None, |doc| {
        if let Some(item) = doc["items"].get_mut(&prepared.id).filter(|item| {
            item["state"] == "restoring"
                && item["restore"]["requestId"] == prepared.request_id.as_str()
        }) {
            item["restore"]["terminal"] = json!(terminal);
            if prepared.started.is_none() {
                item["restore"]["space"] = launched["space"].clone();
                item["restore"]["tab"] = launched["tab"].clone();
            }
            if by_user {
                item["state"] = json!("restored-by-user");
                item["restoredAt"] = json!(now);
            }
        }
        Ok(())
    });
    if let Err(failure) = marked {
        tracing::warn!(
            "cannot record restored bookmark {}: {}",
            prepared.id,
            failure.message
        );
    }
    let mut confirmed = by_user;
    if !by_user {
        let deadline = std::time::Instant::now() + wait;
        loop {
            let published = core
                .terminal_get(&terminal, &["labels", "state"])
                .ok()
                .filter(alive)
                .and_then(|record| pi_session(&record));
            if published.as_deref() == Some(prepared.session.as_str()) {
                confirmed = true;
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if confirmed {
            let _ = drop_item(core, &prepared.doc, &prepared.id);
        }
    }
    let placement = if prepared.started.is_some() {
        &prepared.previous_launch
    } else {
        launched
    };
    let mut reply = json!({
        "outcome": "restored", "terminal": terminal,
        "name": prepared.name, "bookmark": prepared.id, "session": prepared.session,
        "sessionFile": prepared.session_file, "relation": prepared.relation, "confirmed": confirmed,
    });
    for key in ["space", "tab"] {
        if let Some(value) = placement.get(key).filter(|value| !value.is_null()) {
            reply[key] = value.clone();
        }
    }
    Ok(reply)
}

#[cfg(test)]
mod tests;
