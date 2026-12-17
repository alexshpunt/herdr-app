//! Fenced discovery and one-shot cancellation of a GUI v2 startup.
//! The caller owns the pane/Core epoch and must never replay an unconfirmed request.
use super::{ForceTuiFailure, exact_address, rpc_pane};
use crate::hc::Core;
use base64::Engine as _;
use serde_json::{Value, json};
use std::time::Duration;

const FIELDS: &[&str] = &[
    "address",
    "state",
    "pid",
    "keep",
    "recovery",
    "labels",
    "argv",
    "exit_fallback",
];
const CHANGED: &str = "The Pi startup changed. No switch was sent.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StartupTarget {
    address: String,
    terminal: String,
    owner: u64,
    session: String,
    plan: String,
    plan_file: String,
    escape: String,
    attempt: String,
    revision: u64,
    last_attempt_ms: Option<u64>,
    command: Value,
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
            }
        })
}

/// Validate the public route shape without contacting or trusting its socket.
fn route_owner(raw: &str) -> Option<u64> {
    let route: Value = serde_json::from_str(raw).ok()?;
    let safe_pid = |value: &Value| {
        value
            .as_u64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
    };
    let owner = safe_pid(&route["owner"])?;
    let pid = safe_pid(&route["pid"])?;
    let session = route["session"].as_str()?;
    let directory = route["socket"]
        .as_str()?
        .strip_prefix("/tmp/pi-rpc-preview-")?
        .strip_suffix("/s")?;
    (route["version"] == 1
        && owner != pid
        && uuid(session)
        && directory.len() == 6
        && directory.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then_some(owner)
}
/// Accept only the complete bare command or the Core-authorized managed login
/// envelope, never a matching subsequence of an arbitrary command.
fn recover_tail<'a>(record: &'a Value) -> Option<&'a [Value]> {
    let command = record["recovery"]["command"].as_array()?;
    if command.iter().any(|part| !part.is_string()) {
        return None;
    }
    let tail = match command.len() {
        6 => &command[..],
        9 => {
            let argv = record["argv"].as_array()?;
            if record["exit_fallback"]["env_policy"] != "login"
                || argv.len() < 3
                || argv[..3] != command[..3]
                || command[0] != "/bin/sh"
                || !command[1]
                    .as_str()
                    .is_some_and(|s| s.starts_with('/') && s.ends_with("/login-exec.sh"))
                || !command[2].as_str().is_some_and(|s| s.starts_with('/'))
            {
                return None;
            }
            &command[3..]
        }
        _ => return None,
    };
    if !tail[0].as_str().is_some_and(|s| s.starts_with('/'))
        || !tail[1]
            .as_str()
            .is_some_and(|s| s.starts_with('/') && s.ends_with("/rpc-pane-runtime.ts"))
        || tail[2] != "recover"
        || !matches!(tail[4].as_str(), Some("tui" | "gui"))
    {
        return None;
    }
    Some(tail)
}
fn capture(address: &str, session: &str, record: &Value) -> Option<StartupTarget> {
    if !exact_address(address) || !uuid(session) {
        return None;
    }
    let (_, terminal) = address
        .split_once('/')
        .map_or((None, address), |(m, t)| (Some(m), t));
    if !matches!(record["address"].as_str(), Some(a) if a == address || a == terminal)
        || record["state"] != "live"
        || record["keep"] != true
    {
        return None;
    }
    let owner = record["pid"].as_u64().filter(|n| *n > 0)?;
    let recovery = &record["recovery"];
    if !matches!(
        recovery["state"].as_str(),
        Some("armed" | "launching" | "running")
    ) {
        return None;
    }
    let revision = recovery["revision"].as_u64()?;
    let last_attempt = recovery.get("last_attempt_ms")?;
    let last_attempt_ms = if last_attempt.is_null() {
        None
    } else {
        Some(last_attempt.as_u64()?)
    };
    let command = recover_tail(record)?;
    let path = command[3].as_str()?;
    if !path.starts_with('/') {
        return None;
    }
    let filename = path.rsplit('/').next()?;
    let plan = filename
        .strip_prefix(&format!("{terminal}-"))?
        .strip_suffix(".json")?;
    if !uuid(plan) {
        return None;
    }
    let descriptor: Value =
        serde_json::from_str(record["labels"]["herdr.rpc.startup"].as_str()?).ok()?;
    let escape = descriptor["escape"].as_str()?;
    let directory = escape
        .strip_prefix("/tmp/pi-rpc-preview-")?
        .strip_suffix("/e")?;
    let attempt = descriptor["attempt"].as_str()?;
    if descriptor["version"] != 2
        || descriptor["owner"].as_u64() != Some(owner)
        || descriptor["session"] != session
        || descriptor["plan"] != plan
        || !uuid(attempt)
        || directory.len() != 6
        || !directory.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    // A live Pi identity, when present for this root, must agree even before
    // its route is published. Labels from an unrelated old process are not proof.
    if let Some(pi) = super::pi_label(record)
        && (pi["pid"].as_u64() == Some(owner) || pi["rpcOwner"].as_u64() == Some(owner))
        && pi["session"] != session
    {
        return None;
    }
    // A previous root's well-formed route cannot authorize this startup. Ignore
    // it without using its socket; the current root's route must authenticate.
    if let Some(value) = record["labels"].get("herdr.rpc") {
        let raw = value.as_str()?;
        if !raw.is_empty() && route_owner(raw)? == owner {
            let route = rpc_pane(record)?;
            if route["session"] != session
                || route["socket"] != format!("{}/s", escape.strip_suffix("/e")?)
            {
                return None;
            }
        }
    }
    let transition = record["labels"]["herdr.rpc.transition"]
        .as_str()
        .unwrap_or("");
    if !transition.is_empty() && transition != "Opening GUI v2…" {
        return None;
    }
    Some(StartupTarget {
        address: address.into(),
        terminal: terminal.into(),
        owner,
        session: session.into(),
        plan: plan.into(),
        plan_file: path.into(),
        escape: escape.into(),
        attempt: attempt.into(),
        revision,
        last_attempt_ms,
        command: recovery["command"].clone(),
    })
}

/// Verify only the Core-referenced private plan, on its own machine. No plan or
/// session contents are returned to the App.
const VERIFY_PLAN: &str = r#"
const fs = require('node:fs');
const path = require('node:path');
const [file, terminal, session, escape] = process.argv.slice(1);
try {
  const socketDir = fs.lstatSync(path.dirname(escape));
  const socket = fs.lstatSync(escape);
  if (!socketDir.isDirectory() || socketDir.isSymbolicLink() || socketDir.uid !== process.getuid() || (socketDir.mode & 0o077) ||
      !socket.isSocket() || socket.isSymbolicLink() || socket.uid !== process.getuid() || (socket.mode & 0o077)) throw Error();
  const dir = path.dirname(file);
  if (!path.isAbsolute(file) || path.normalize(file) !== file ||
      !dir.endsWith('/herdr-orchestration/pane-recovery') || fs.realpathSync(dir) !== dir) throw Error();
  const d = fs.lstatSync(dir);
  if (!d.isDirectory() || d.isSymbolicLink() || d.uid !== process.getuid() || (d.mode & 0o077)) throw Error();
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    const s = fs.fstatSync(fd);
    if (!s.isFile() || s.uid !== process.getuid() || (s.mode & 0o077) || s.size > 1024 * 1024) throw Error();
    const plan = JSON.parse(fs.readFileSync(fd, 'utf8'));
    if (![1, 2].includes(plan.version) || plan.terminal !== terminal || plan.sessionId !== session ||
        (plan.headless !== undefined && plan.headless !== false)) throw Error();
  } finally { fs.closeSync(fd); }
} catch { process.exitCode = 1; }
"#;

fn verify_plan(core: &Core, target: &StartupTarget) -> Result<(), ForceTuiFailure> {
    let machine = target.address.split_once('/').map(|(m, _)| m);
    let node = crate::pi_install::recovery_node(machine).ok_or(ForceTuiFailure::NotSent(
        "The App could not verify Node.js on this Pi’s machine. No switch was sent.",
    ))?;
    let result = core.call_timeout(
        "machine.exec",
        json!({"on":machine,"argv":[node,"-e",VERIFY_PLAN,"--",target.plan_file,target.terminal,target.session,target.escape],"timeout":4}),
        Duration::from_secs(6),
    ).map_err(|_| ForceTuiFailure::NotSent("Couldn't verify the saved Pi session. No switch was sent."))?;
    if result["timed_out"] == true || result["code"] != 0 {
        return Err(ForceTuiFailure::NotSent(
            "Couldn't verify the saved Pi session. No switch was sent.",
        ));
    }
    Ok(())
}
impl StartupTarget {
    pub(crate) fn session(&self) -> &str {
        &self.session
    }

    /// The supervisor execs the TUI in the same root after releasing the writer.
    pub(crate) fn returned_pi(&self, record: &Value) -> bool {
        let pi = super::pi_label(record);
        record["state"] == "live"
            && record["pid"].as_u64() == Some(self.owner)
            && record["labels"]["herdr.view"] == "tui"
            && !record["labels"]["herdr.rpc"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            && !record["labels"]["herdr.rpc.transition"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            && pi.as_ref().is_some_and(|pi| {
                pi["pid"].as_u64() == Some(self.owner) && pi["session"] == self.session
            })
    }
    /// Acquire from Core, not the event projection (which omits recovery metadata).
    pub(crate) fn read(
        core: &Core,
        address: &str,
        expected_session: &str,
    ) -> Result<Self, ForceTuiFailure> {
        let record = core
            .terminal_get_timeout(address, FIELDS, Duration::from_secs(3))
            .map_err(|_| {
                ForceTuiFailure::NotSent("Couldn't verify the Pi startup. No switch was sent.")
            })?;
        let target =
            capture(address, expected_session, &record).ok_or(ForceTuiFailure::NotSent(CHANGED))?;
        verify_plan(core, &target)?;
        let current = core
            .terminal_get_timeout(address, FIELDS, Duration::from_secs(3))
            .map_err(|_| {
                ForceTuiFailure::NotSent("Couldn't verify the Pi startup. No switch was sent.")
            })?;
        if capture(address, expected_session, &current).as_ref() != Some(&target) {
            return Err(ForceTuiFailure::NotSent(CHANGED));
        }
        Ok(target)
    }
}

// Verify the private path on the terminal's machine immediately before connect.
// A pre-connect failure is known not sent; any failure after connect is unknown.
const STARTUP_CLIENT: &str = r#"
const fs = require('node:fs');
const net = require('node:net');
const path = process.argv[1];
try {
  const dir = fs.lstatSync(require('node:path').dirname(path));
  const sock = fs.lstatSync(path);
  const uid = process.getuid();
  if (!dir.isDirectory() || dir.isSymbolicLink() || dir.uid !== uid || (dir.mode & 0o077) ||
      !sock.isSocket() || sock.isSymbolicLink() || sock.uid !== uid || (sock.mode & 0o077)) process.exit(2);
} catch { process.exit(2); }
const socket = net.createConnection(path);
let reply = Buffer.alloc(0), finished = false, connected = false;
const finish = code => { if (finished) return; finished = true; clearTimeout(timer); process.exitCode = code; socket.destroy(); };
const timer = setTimeout(() => finish(3), 2500);
socket.on('connect', () => { connected = true; socket.write(process.argv[2]); });
socket.on('error', e => finish(!connected && (e.code === 'ENOENT' || e.code === 'ECONNREFUSED') ? 2 : 3));
socket.on('data', part => { if (reply.length + part.length > 1024) return finish(3); reply = Buffer.concat([reply, part]); });
socket.on('end', () => { process.stdout.write(reply); finish(0); });
socket.on('close', () => { if (!finished) finish(3); });
"#;

pub(crate) struct PreparedStartup {
    machine: Option<String>,
    node: String,
    escape: String,
    input: String,
}

/// The UI rechecks its reservation after this fresh Core read and before it
/// starts the one-shot dispatch. This phase never sends a cancel request.
pub(crate) fn prepare_startup(
    core: &Core,
    target: &StartupTarget,
) -> Result<PreparedStartup, ForceTuiFailure> {
    use ForceTuiFailure::NotSent;
    verify_plan(core, target)?;
    let record = core
        .terminal_get_timeout(&target.address, FIELDS, Duration::from_secs(3))
        .map_err(|_| NotSent("Couldn't verify the Pi startup. No switch was sent."))?;
    if capture(&target.address, &target.session, &record).as_ref() != Some(target) {
        return Err(NotSent(CHANGED));
    }
    let machine = target.address.split_once('/').map(|(m, _)| m);
    let node = crate::pi_install::recovery_node(machine).ok_or(NotSent(
        "The App could not verify Node.js on this Pi’s machine. No switch was sent.",
    ))?;
    let input = format!(
        "{}\n",
        json!({"op":"cancel-startup", "terminal":target.terminal, "plan":target.plan, "owner":target.owner, "session":target.session, "attempt":target.attempt})
    );
    if input.len() > 1024 {
        return Err(NotSent(CHANGED));
    }
    Ok(PreparedStartup {
        machine: machine.map(str::to_owned),
        node,
        escape: target.escape.clone(),
        input,
    })
}

/// Dispatch a prepared reservation once. An unconfirmed result must not be replayed.
pub(crate) fn dispatch_startup(
    core: &Core,
    prepared: PreparedStartup,
) -> Result<(), ForceTuiFailure> {
    use ForceTuiFailure::{NotSent, Unconfirmed};
    let unknown = || {
        Unconfirmed(
            "Pi did not confirm the startup cancellation. Check the pane before taking further action.",
        )
    };
    let reply = core.call_timeout("machine.exec", json!({"on":prepared.machine,"argv":[prepared.node,"-e",STARTUP_CLIENT,"--",prepared.escape,prepared.input],"timeout":4}), Duration::from_secs(6)).map_err(|_| unknown())?;
    if reply["timed_out"] == true {
        return Err(unknown());
    }
    if reply["code"] == 2 {
        return Err(NotSent(
            "Pi's private startup socket is unavailable. No switch was sent.",
        ));
    }
    if reply["code"] != 0 {
        return Err(unknown());
    }
    let stdout = reply["stdout"]
        .as_str()
        .filter(|s| s.len() <= 1370)
        .ok_or_else(unknown)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(stdout)
        .map_err(|_| unknown())?;
    let line = bytes
        .strip_suffix(b"\n")
        .filter(|line| !line.contains(&b'\n'))
        .ok_or_else(unknown)?;
    match serde_json::from_slice::<Value>(line).ok() {
        Some(v) if v == json!({"outcome":"switching"}) => Ok(()),
        Some(v) if v == json!({"error":"The current Pi startup changed."}) => Err(NotSent(CHANGED)),
        _ => Err(unknown()),
    }
}

#[cfg(test)]
pub(crate) fn test_target(address: &str, session: &str) -> StartupTarget {
    let (_, terminal) = address.split_once('/').unwrap_or(("", address));
    let plan = "abcdefab-cdef-4abc-8def-abcdefabcdef";
    let record = json!({"address":terminal,"state":"live","keep":true,"pid":17,
        "recovery":{"revision":1,"last_attempt_ms":null,"state":"running",
            "command":["/usr/bin/node","/pkg/rpc-pane-runtime.ts","recover",format!("/tmp/herdr-orchestration/pane-recovery/{terminal}-{plan}.json"),"tui",""]},
        "labels":{"herdr.rpc.startup":json!({"version":2,"owner":17,"session":session,"plan":plan,
            "escape":"/tmp/pi-rpc-preview-Abc123/e","attempt":"01234567-89ab-4cde-8abc-0123456789ab"}).to_string()}});
    capture(address, session, &record).expect("valid test target")
}
#[cfg(test)]
mod tests {
    use super::*;
    const SESSION: &str = "12345678-1234-4234-8234-123456789abc";
    const PLAN: &str = "abcdefab-cdef-4abc-8def-abcdefabcdef";
    const ATTEMPT: &str = "01234567-89ab-4cde-8abc-0123456789ab";
    fn record() -> Value {
        json!({"address":"t1", "state":"live", "pid":123, "keep":true,
            "recovery":{"revision":1,"last_attempt_ms":42,"state":"running", "command":["/node","/package/rpc-pane-runtime.ts","recover",format!("/private/herdr-orchestration/pane-recovery/t1-{PLAN}.json"),"tui",""]},
            "labels":{"herdr.rpc.startup":json!({"version":2,"owner":123,"session":SESSION,"plan":PLAN,"escape":"/tmp/pi-rpc-preview-abc123/e","attempt":ATTEMPT}).to_string()}})
    }
    #[test]
    fn captures_only_fenced_current_plan_and_attempt() {
        let r = record();
        let target = capture("host/t1", SESSION, &r).unwrap();
        for (field, value) in [("revision", json!(2)), ("last_attempt_ms", json!(43))] {
            let mut changed = r.clone();
            changed["recovery"][field] = value;
            assert_ne!(
                capture("host/t1", SESSION, &changed).as_ref(),
                Some(&target)
            );
        }
        let mut changed = r.clone();
        changed["pid"] = json!(124);
        assert!(capture("host/t1", SESSION, &changed).is_none());
        let mut changed = r.clone();
        changed["recovery"]["command"][4] = json!("headless");
        assert!(capture("host/t1", SESSION, &changed).is_none());
        let mut changed = r.clone();
        changed["labels"]["herdr.rpc.transition"] = json!("Returning to Pi…");
        assert!(capture("host/t1", SESSION, &changed).is_none());
    }
    #[test]
    fn accepts_only_the_authorized_login_envelope_and_v2_capability() {
        let mut r = record();
        let bare = r["recovery"]["command"].as_array().unwrap().clone();
        let mut login = vec![
            json!("/bin/sh"),
            json!("/private/login-exec.sh"),
            json!("/bin/zsh"),
        ];
        login.extend(bare);
        r["recovery"]["command"] = json!(login);
        r["argv"] = json!(["/bin/sh", "/private/login-exec.sh", "/bin/zsh", "/node"]);
        r["exit_fallback"] = json!({"env_policy":"login"});
        assert!(capture("host/t1", SESSION, &r).is_some());
        let mut changed = r.clone();
        changed["argv"][1] = json!("/other/login-exec.sh");
        assert!(capture("host/t1", SESSION, &changed).is_none());
        changed = r.clone();
        changed["exit_fallback"]["env_policy"] = json!("inherit");
        assert!(capture("host/t1", SESSION, &changed).is_none());
        changed = r.clone();
        changed["recovery"]["command"][4] = json!("/other/runtime.ts");
        assert!(capture("host/t1", SESSION, &changed).is_none());
        let mut descriptor: Value =
            serde_json::from_str(r["labels"]["herdr.rpc.startup"].as_str().unwrap()).unwrap();
        descriptor["version"] = json!(1);
        r["labels"]["herdr.rpc.startup"] = json!(descriptor.to_string());
        assert!(capture("host/t1", SESSION, &r).is_none());
    }

    #[test]
    fn returned_tui_requires_same_root_and_saved_session() {
        let target = capture("host/t1", SESSION, &record()).unwrap();
        let mut r = json!({"state":"live", "pid":123, "labels":{
            "herdr.view":"tui", "herdr.pi":json!({"version":1,"pid":123,"session":SESSION}).to_string()}});
        assert!(target.returned_pi(&r));
        r["pid"] = json!(124);
        assert!(!target.returned_pi(&r));
        r["pid"] = json!(123);
        r["labels"]["herdr.pi"] =
            json!(json!({"version":1,"pid":123,"session":"another"}).to_string());
        assert!(!target.returned_pi(&r));
    }
    #[test]
    fn fresh_recovery_ignores_only_well_formed_foreign_owner_routes() {
        let mut r = record();
        let expected = capture("host/t1", SESSION, &r).unwrap();
        let foreign = json!({"version":1,"owner":122,"pid":455,"session":SESSION,"socket":"/tmp/pi-rpc-preview-old123/s"});
        r["labels"]["herdr.rpc"] = json!(foreign.to_string());
        assert_eq!(capture("host/t1", SESSION, &r), Some(expected.clone()));
        // Activation repeats capture after verifying the private plan.
        let mut other_session = foreign.clone();
        other_session["session"] = json!("87654321-4321-4321-8321-cba987654321");
        r["labels"]["herdr.rpc"] = json!(other_session.to_string());
        assert_eq!(capture("host/t1", SESSION, &r), Some(expected.clone()));
        assert_eq!(capture("host/t1", SESSION, &r), Some(expected.clone()));
        for (field, invalid) in [
            ("version", json!(2)),
            ("owner", json!(0)),
            ("owner", json!(9007199254740992_u64)),
            ("pid", json!(0)),
            ("pid", json!(9007199254740992_u64)),
            ("pid", json!(122)),
            ("session", json!("not-a-uuid")),
            ("socket", json!("/tmp/not-private/s")),
        ] {
            let mut bad = foreign.clone();
            bad[field] = invalid;
            r["labels"]["herdr.rpc"] = json!(bad.to_string());
            assert!(capture("host/t1", SESSION, &r).is_none(), "invalid {field}");
        }
        r["labels"]["herdr.rpc"] = json!("not-json");
        assert!(capture("host/t1", SESSION, &r).is_none());
        for malformed in [json!(null), json!(42), json!("null"), json!(" ")] {
            r["labels"]["herdr.rpc"] = malformed;
            assert!(capture("host/t1", SESSION, &r).is_none());
        }
        r["labels"]["herdr.rpc"] = json!("");
        assert_eq!(capture("host/t1", SESSION, &r), Some(expected));
        let mut replaced = record();
        replaced["pid"] = json!(124);
        assert!(capture("host/t1", SESSION, &replaced).is_none());
    }
    #[test]
    fn foreign_route_is_rechecked_before_preparing_only_current_socket() {
        let address = "foreign-recovery-peer/t1";
        let target = capture(address, SESSION, &record()).unwrap();
        let mut current = record();
        current["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":122,"pid":455,"session":SESSION,"socket":"/tmp/pi-rpc-preview-old123/s"}).to_string());
        crate::pi_install::set_recovery_node_for_test(
            Some("foreign-recovery-peer"),
            "/usr/bin/node",
        );
        let core = crate::hc::test_rpc(move |request| match request["method"].as_str() {
            Some("terminal.get") => Ok(current.clone()),
            Some("machine.exec") => Ok(json!({"code":0})),
            _ => panic!("Unexpected Core method"),
        });
        let prepared = prepare_startup(&core, &target).expect("fresh owner remains authorized");
        assert_eq!(prepared.escape, "/tmp/pi-rpc-preview-abc123/e");
        let request: Value = serde_json::from_str(&prepared.input).unwrap();
        assert_eq!(request["owner"], 123);
        assert_eq!(request["attempt"], ATTEMPT);
    }
    #[test]
    fn refuses_unmatched_or_unauthenticated_route() {
        let mut r = record();
        r["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":123,"pid":456,"session":SESSION,"socket":"/tmp/pi-rpc-preview-abc123/s"}).to_string());
        assert!(capture("host/t1", SESSION, &r).is_none());
        r["labels"]["herdr.pi"] =
            json!(json!({"version":1,"pid":456,"rpcOwner":123,"session":SESSION}).to_string());
        assert!(capture("host/t1", SESSION, &r).is_some());
        r["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":123,"pid":456,"session":SESSION,"socket":"/tmp/pi-rpc-preview-xyz123/s"}).to_string());
        assert!(capture("host/t1", SESSION, &r).is_none());
    }
}
