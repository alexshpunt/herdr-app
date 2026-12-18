//! Narrow, machine-aware transport for the Pi orchestration extension.
//! Never return raw core labels: other integrations store private routing data there.
use crate::hc::Core;
use base64::Engine as _;
use serde_json::{json, Value};
pub(crate) mod startup;

pub fn placement(model: &crate::model::Model, address: &str) -> Option<Value> {
    model.spaces.iter().find_map(|space| space.tabs.iter().find_map(|tab| {
        tab.root.terminals().iter().any(|pane| pane.terminal() == Some(address)).then(|| json!({
            "space":space.id,"tab":tab.id,"name":crate::model::Model::tab_name(space, tab),"dedicated":tab.root.panes().len() == 1,
        }))
    }))
}

pub fn require_dedicated(placement: Option<&Value>) -> Result<(), String> {
    if placement.is_none_or(|p| p["dedicated"] != true) {
        Err("Remove only an agent in its own single-pane tab; split tabs and unrelated panes are preserved.".into())
    } else {
        Ok(())
    }
}

/// A lifecycle event can remove the tab before the request or while a kill is
/// in flight. Accept an absent tab, but never close a replacement.
pub fn removal_tab(
    current: Option<&Value>,
    expected: Option<&Value>,
    expected_tab_exists: bool,
) -> Result<Option<String>, String> {
    if current.is_none() && !expected_tab_exists {
        return Ok(None);
    }
    if let Some(current) = current {
        if current["dedicated"] == true && expected.is_some_and(|old| old["tab"] == current["tab"])
        {
            if let Some(tab) = current["tab"].as_str() {
                return Ok(Some(tab.into()));
            }
        }
    }
    Err("The agent ended, but its tab changed during removal. The tab was retained.".into())
}
fn fallback_previous_pid(record: &Value) -> Option<u64> {
    record["exit_fallback_started"]["previous_pid"].as_u64()
}

fn label_json(record: &Value, key: &str) -> Option<Value> {
    serde_json::from_str(record["labels"][key].as_str()?).ok()
}

fn checked_pi_identity(label: Value) -> Option<Value> {
    (label["version"] == 1
        && label["pid"].as_u64().is_some()
        && label["session"].as_str().is_some_and(|s| !s.is_empty()))
    .then_some(label)
}

fn raw_pi_label(record: &Value) -> Option<Value> {
    checked_pi_identity(label_json(record, "herdr.pi")?)
}

fn was_pi_owner(label: &Value, pid: u64) -> bool {
    label["pid"].as_u64() == Some(pid) || label["rpcOwner"].as_u64() == Some(pid)
}

pub fn pi_label(record: &Value) -> Option<Value> {
    let pi = raw_pi_label(record)?;
    (!fallback_previous_pid(record).is_some_and(|pid| was_pi_owner(&pi, pid))).then_some(pi)
}

/// Retain the old Pi's placement without assigning its route to the shell.
/// A new foreground Pi inside the shell is independent of the retained one.
pub fn project_exit_fallback(record: &mut Value) {
    let Some(pid) = fallback_previous_pid(record) else { return };
    let exited_pi = raw_pi_label(record).filter(|label| was_pi_owner(label, pid));
    let retained = label_json(record, "herdr.retained-pi").and_then(checked_pi_identity)
        .filter(|label| label["pid"].as_u64() == Some(pid));
    if let Some(pi) = retained.as_ref().or(exited_pi.as_ref()) {
        record["dormant_pi_session"] = pi["session"].clone();
        record["dormant_pi_pid"] = pid.into();
    }

    let exited_rpc = label_json(record, "herdr.rpc").is_some_and(|route| route["owner"].as_u64() == Some(pid));
    let exited_stereo = label_json(record, "herdr.stereo.bridge").is_some_and(|bridge| bridge["pid"].as_u64() == Some(pid));
    let exited_project = label_json(record, "herdr.project").is_some_and(|project| project["pid"].as_u64() == Some(pid));
    if let Some(labels) = record["labels"].as_object_mut() {
        if exited_pi.is_some() {
            labels.remove("herdr.pi");
        }
        if exited_rpc || exited_pi.is_some() {
            labels.remove("herdr.rpc.transition");
            labels.remove("herdr.rpc.error");
            if labels.get("herdr.view").and_then(Value::as_str) == Some("gui-v2") {
                labels.remove("herdr.view");
            }
        }
        if exited_rpc {
            labels.remove("herdr.rpc");
        }
        if exited_stereo {
            labels.remove("herdr.stereo.bridge");
        }
        if exited_project {
            labels.remove("herdr.project");
        }
    }
}

fn report(record: &Value) -> &Value {
    if record["status"].is_object() {
        &record["status"]
    } else {
        &record["report"]
    }
}

fn sleeping_pi(record: &Value) -> bool {
    matches!(record["state"].as_str(), Some("asleep" | "waking")) && pi_label(record).is_some()
}

/// The private broker publishes this only after the direct Pi child has loaded
/// its matching session and the managed agent IPC.
pub fn rpc_pane(record: &Value) -> Option<Value> {
    let pi = pi_label(record)?;
    let route: Value = serde_json::from_str(record["labels"]["herdr.rpc"].as_str()?).ok()?;
    let socket = route["socket"].as_str()?.strip_prefix("/tmp/pi-rpc-preview-")?.strip_suffix("/s")?;
    (record["state"] == "live"
        && route["version"] == 1
        && route["owner"].is_u64() && route["owner"] == record["pid"]
        && pi["rpcOwner"] == route["owner"]
        && route["pid"] == pi["pid"] && route["session"] == pi["session"]
        && socket.len() == 6 && socket.bytes().all(|c| c.is_ascii_alphanumeric()))
    .then_some(route)
}

/// A one-shot client on the terminal's machine. No shell is involved, and no
/// client or renderer state is needed on the App machine.
const TUI_ESCAPE_CLIENT: &str = r#"
const net = require('node:net');
const socket = net.createConnection(process.argv[1]);
let reply = Buffer.alloc(0);
let finished = false;
let connected = false;
const finish = (code) => {
  finished = true;
  clearTimeout(timer);
  process.exitCode = code;
  socket.destroy();
};
const timer = setTimeout(() => finish(3), 2500);
socket.on('connect', () => { connected = true; socket.write(process.argv[2]); });
socket.on('error', (error) => finish(!connected && (error.code === 'ENOENT' || error.code === 'ECONNREFUSED') ? 2 : 3));
socket.on('data', (part) => {
  if (reply.length + part.length > 1024) return finish(3);
  reply = Buffer.concat([reply, part]);
});
socket.on('end', () => { process.stdout.write(reply); finish(0); });
socket.on('close', () => { if (!finished) finish(3); });
"#;

/// Whether the caller can offer a fresh confirmation without risking a second
/// force request while the first might still be taking effect.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ForceTuiFailure {
    NotSent(&'static str),
    Unconfirmed(&'static str),
}

impl ForceTuiFailure {
    pub(crate) fn message(&self) -> &'static str {
        match *self {
            Self::NotSent(message) | Self::Unconfirmed(message) => message,
        }
    }

    pub(crate) fn can_retry(&self) -> bool {
        matches!(self, Self::NotSent(_))
    }
}

pub(crate) fn force_rpc_tui(core: &Core, address: &str, expected: &Value) -> Result<(), ForceTuiFailure> {
    use ForceTuiFailure::{NotSent, Unconfirmed};

    if !exact_address(address) {
        return Err(NotSent("The terminal identity is unavailable. No switch was sent."));
    }
    let changed = NotSent("The Pi pane changed. No switch was sent.");
    let record = core.terminal_get_timeout(address, &["address", "state", "pid", "labels"], std::time::Duration::from_secs(3))
        .map_err(|_| NotSent("Couldn't verify the Pi pane. No switch was sent."))?;
    let (machine, id) = address.split_once('/').map_or((None, address), |(machine, id)| (Some(machine), id));
    if !matches!(record["address"].as_str(), Some(actual) if actual == address || actual == id)
        || rpc_pane(&record).as_ref() != Some(expected)
        || record["labels"]["herdr.rpc.transition"].as_str().is_some_and(|s| !s.is_empty())
    {
        return Err(changed);
    }
    let node = crate::pi_install::recovery_node(machine)
        .ok_or(NotSent("The App could not verify Node.js on this Pi’s machine. No switch was sent."))?;
    let socket = expected["socket"].as_str().and_then(|socket| socket.strip_suffix("/s"))
        .ok_or(NotSent("The Pi pane changed. No switch was sent."))?;
    let input = format!("{}\n", json!({"op":"return-tui","owner":expected["owner"],"session":expected["session"]}));
    if input.len() > 1024 {
        return Err(NotSent("The Pi recovery identity is too large. No switch was sent."));
    }
    let unconfirmed = || Unconfirmed("Pi did not confirm Force TUI. Check whether the pane has switched before taking further action.");
    let reply = core.call_timeout("machine.exec", json!({
        "on":machine, "argv":[node,"-e",TUI_ESCAPE_CLIENT,"--",format!("{socket}/e"),input], "timeout":4
    }), std::time::Duration::from_secs(6)).map_err(|_| unconfirmed())?;
    if reply["timed_out"] == true { return Err(unconfirmed()); }
    if reply["code"] == 2 {
        return Err(NotSent("Pi's recovery socket is unavailable. Reload Stereo View or restart the saved session from the pane when available."));
    }
    if reply["code"] != 0 { return Err(unconfirmed()); }
    let stdout = reply["stdout"].as_str().filter(|s| s.len() <= 1370).ok_or_else(unconfirmed)?;
    let output = base64::engine::general_purpose::STANDARD.decode(stdout).map_err(|_| unconfirmed())?;
    let line = output.strip_suffix(b"\n").filter(|line| !line.contains(&b'\n')).ok_or_else(unconfirmed)?;
    match serde_json::from_slice::<Value>(line).ok() {
        Some(value) if value == json!({"outcome":"switching"}) => Ok(()),
        Some(value) if value == json!({"error":"The current Pi identity changed."}) => Err(changed),
        _ => Err(unconfirmed()),
    }
}

pub fn current_pi(record: &Value) -> bool {
    record["state"] == "live"
        && pi_label(record).is_some_and(|label| {
            label["pid"] == record["pid"] || label["pid"] == record["foreground"]["pid"] || rpc_pane(record).is_some()
        })
}

pub fn is_pi(record: &Value) -> bool {
    current_pi(record) || sleeping_pi(record)
        || (fallback_previous_pid(record).is_none() && report(record)["app"] == "pi")
}

const CLOSED_BY: &str = "herdr.closed_by";
const CLOSED_AT: &str = "herdr.closed_at";
const CLOSED_BY_TERMINAL: &str = "herdr.closed_by_terminal";

pub enum ClosedBy<'a> {
    User,
    Agent { terminal: &'a str, session: &'a str },
}

pub fn label_close(core: &Core, address: &str, by: ClosedBy<'_>) {
    let (by, terminal) = match by {
        ClosedBy::User => ("user".into(), ""),
        ClosedBy::Agent { terminal, session } => (format!("agent:{session}"), terminal),
    };
    let params = json!({"terminal":address,"labels":{
        CLOSED_BY: by,
        CLOSED_AT: now_ms().to_string(),
        CLOSED_BY_TERMINAL: terminal,
    }});
    // Older cores still close the tab if recording its attribution fails.
    if let Err(error) = core.terminal_label_timeout(params, std::time::Duration::from_secs(5)) {
        tracing::warn!("cannot record who closed {address}: {error:#}");
    }
}

/// Internal event projection, never a core label. Held only for the Pi that died.
pub const PI_CRASH: &str = "_herdr_pi_crash";

pub fn crash_signal(record: &Value, evidence: &Value) -> Option<i64> {
    let pi = pi_label(record)?;
    if !current_pi(record) && record["state"] == "live"
        && evidence["pid"] == pi["pid"] && evidence["session"] == pi["session"]
    {
        return evidence["signal"].as_i64();
    }
    None
}

fn exit_details(record: &Value) -> Option<Value> {
    if let Some(signal) = crash_signal(record, &record[PI_CRASH]) {
        return Some(json!({"kind":"signal","signal":signal}));
    }
    if record["state"] != "finished" {
        return None;
    }
    // A natural exit may race the close request. A label alone is not proof of a kill.
    match record["reason"].as_str()? {
        "killed" => {
            let at = record["labels"][CLOSED_AT].as_str()?.parse::<u64>().ok()?;
            let by = record["labels"][CLOSED_BY].as_str()?;
            if by == "user" {
                Some(json!({"kind":"user","at":at}))
            } else {
                let session = by.strip_prefix("agent:").filter(|s| !s.is_empty())?;
                let terminal = record["labels"][CLOSED_BY_TERMINAL].as_str().filter(|s| exact_address(s))?;
                Some(json!({"kind":"agent","at":at,"session":session,"terminal":terminal}))
            }
        }
        "exited" | "signaled" | "exit" => record["signal"].as_i64()
            .map(|signal| json!({"kind":"signal","signal":signal}))
            .or_else(|| record["exit_code"].as_i64().map(|code| json!({"kind":"code","code":code}))),
        _ => None,
    }
}

/// Facts used to resolve the fate and display of a pane after its stream ends.
pub const EXIT_FIELDS: &[&str] = &[
    "state", "reason", "exit_code", "signal", "pid", "labels", "cwd", "title",
];

/// A Pi that was its pane's own program and ended on its own (`/quit`, a crash, a
/// signal from outside) keeps its pane, so the person sees how it ended and closes
/// it themselves. Returns what the pane says about the exit. Helpers still close
/// with their program, and a kill (the person's Close, an agent's `delete`) closes
/// as before. A shell that outlived its Pi is not a Pi exit: its own pid differs
/// from the Pi label's.
pub fn kept_exit(record: &Value) -> Option<String> {
    if record["state"] != "finished" || !matches!(record["reason"].as_str(), Some("exited" | "signaled" | "exit")) {
        return None;
    }
    if record["labels"]["herdr.helper-owner"].as_str().is_some_and(|owner| !owner.is_empty()) {
        return None;
    }
    let pi = pi_label(record)?;
    if record["pid"].as_u64().is_none() || pi["pid"] != record["pid"] {
        return None;
    }
    Some(match (record["signal"].as_i64(), record["exit_code"].as_i64()) {
        (Some(signal), _) => format!("Pi stopped by signal {signal}"),
        (None, Some(code)) => format!("Pi exited with code {code}"),
        (None, None) => "Pi exited".to_owned(),
    })
}

pub fn summary(address: &str, record: &Value, placement: Option<&Value>) -> Value {
    let current = current_pi(record);
    let sleeping = sleeping_pi(record);
    let label = pi_label(record);
    let state = record["status"]
        .as_str()
        .or_else(|| report(record)["state"].as_str());
    let foreground = &record["foreground"];
    let exit = exit_details(record);
    let exited = exit.is_some() || record["state"]
        .as_str()
        .is_some_and(|state| !matches!(state, "live" | "asleep" | "waking"))
        || (!current
            && !sleeping
            && label.is_some()
            // The Pi's last report outlives it, so the status says nothing about whether it still runs.
            && foreground["pid"].is_number()
            && foreground["pid"] == record["pid"]);
    // An unlabelled shell may still be launching Pi (-lic or -NoExit -Command).
    // Its command line alone cannot prove that the first model attempt exited.
    // Keep proof of a successful startup after shell recovery. Clearing that
    // boundary could incorrectly relaunch a completed task on its fallback.
    let startup = label.as_ref().filter(|_| current || sleeping || exited);
    let mut value = json!({
        "terminal": address, "machine": address.split_once('/').map(|(m, _)| m),
        "state": record["state"], "status": state,
        "slept_at": record["slept_at"], "wake_error": record["wake_error"],
        "wake_attempt_id": record["wake_attempt_id"],
        "message": report(record)["msg"], "pid": if current || sleeping { &label.as_ref().unwrap()["pid"] } else { &foreground["pid"] },
        "session": label.as_ref().filter(|_| current || sleeping).map(|p| &p["session"]),
        "startup": startup.map(|p| &p["startup"]),
        "startupError": startup.map(|p| &p["error"]), "exited": exited, "identityCurrent": current,
        "name": record["name"],
    });
    if let Some(exit) = exit {
        value["exit"] = exit;
        if let Some(label) = label {
            value["pid"] = label["pid"].clone();
            value["session"] = label["session"].clone();
        }
    }
    if let Some(placement) = placement {
        for key in ["space", "tab", "name"] {
            value[key] = placement[key].clone();
        }
    }
    value
}

pub(crate) fn exact_address(address: &str) -> bool {
    let id = address.split_once('/').map_or(
        address,
        |(machine, id)| if machine.is_empty() { "" } else { id },
    );
    id.strip_prefix('t')
        .is_some_and(|tail| !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphanumeric()))
}
pub fn validate_identity(record: &Value, args: &Value) -> Result<(), String> {
    if !current_pi(record) {
        return Err("No current Pi identity in this terminal. Inspect it before acting.".into());
    }
    validate_pi_label(&pi_label(record).expect("checked current Pi"), args)
}

fn validate_pi_label(label: &Value, args: &Value) -> Result<(), String> {
    if args["pid"].as_u64().is_none()
        || args["pid"] != label["pid"]
        || args["session"].as_str().is_none()
        || args["session"] != label["session"]
    {
        return Err(
            "The agent PID or session changed. Inspect it and use the current identity.".into(),
        );
    }
    Ok(())
}

fn send_message<'a>(record: &Value, args: &'a Value) -> Result<&'a str, String> {
    if pi_label(record).is_some_and(|label| label["startup"] == "interrupted") {
        return Err("The agent was interrupted during startup. Inspect its recovered session before resuming or closing it.".into());
    }
    if pi_label(record).is_none_or(|label| label["startup"] != "started") {
        return Err(
            "The agent is still starting. Give its first message through create, not send.".into(),
        );
    }
    message_text(args)
}

fn message_text(args: &Value) -> Result<&str, String> {
    args["message"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "agent.send needs a non-empty message".into())
}

fn headless_message_text<'a>(record: &Value, args: &'a Value) -> Result<&'a str, String> {
    if pi_label(record).is_some_and(|label| label["startup"] == "interrupted") {
        return Err("The agent was interrupted during startup. Inspect its recovered session before sending.".into());
    }
    let text = message_text(args)?;
    if json!(text).to_string().len() > 256 * 1024 - 2048 {
        return Err("The headless message is too large; no message was sent.".into());
    }
    Ok(text)
}

fn send_params(address: &str, record: &Value, args: &Value, deadline: Option<u64>) -> Result<Value, String> {
    let mut envelope = json!({"message":send_message(record, args)?});
    if let Some(deadline) = deadline { envelope["deadline"] = json!(deadline); }
    exec_params(address, record, envelope, None)
}
fn exec_params(address: &str, record: &Value, envelope: Value, current_helper: Option<&str>) -> Result<Value, String> {
    let label = pi_label(record).ok_or("The Pi identity is unavailable")?;
    let route = |field: &str| -> Result<&str, String> {
        label[field]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "The Pi integration is unavailable; reload this Pi".into())
    };
    for field in ["socket", "token"] {
        route(field)?;
    }
    let input = serde_json::to_vec(&envelope).map_err(|error| error.to_string())?;
    if input.len() > 256 * 1024 - 1024 {
        return Err("The Pi follow-up message is too large".into());
    }
    let (machine, id) = address
        .split_once('/')
        .map_or((None, address), |(machine, id)| (Some(machine), id));
    let published_helper = route("request")?;
    let request_helper = current_helper.unwrap_or(published_helper);
    let mut args = json!({"on":machine,"argv":[route("node")?,request_helper,id,label["pid"].to_string(),label["session"].as_str().unwrap_or_default(),route("hc")?],"input":base64::engine::general_purpose::STANDARD.encode(input),"timeout":18});
    if envelope["action"] == "ownership-event" {
        args["argv"].as_array_mut().expect("exec argv").push(json!(address));
    }
    Ok(args)
}
fn inactive_snapshot() -> Value {
    json!({"busy":false,"failed":false,"events":[],"omitted":{"calls":0,"reasoning":0}})
}

fn sleeping_snapshot() -> Value {
    let mut snapshot = inactive_snapshot();
    snapshot["sleeping"] = json!(true);
    snapshot
}

fn screen_mode(args: &Value) -> Result<Option<bool>, String> {
    match args.get("screen") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(screen)) => Ok(Some(*screen)),
        _ => Err("screen must be a boolean".into()),
    }
}
pub(crate) fn supports_handoff_liveness(record: &Value) -> bool {
    current_pi(record) && pi_label(record).is_some_and(|label| label["handoffLiveness"] == 1)
}
const HANDOFF_HELPER_SILENCE: std::time::Duration = std::time::Duration::from_secs(10);
const HANDOFF_LINE_LIMIT: usize = 128 * 1024;

// Only complete protocol lines extend the deadline; partial output cannot keep a
// broken helper alive. A final reply is definitive without waiting for process exit.
fn read_handoff_stream(
    stream: &async_channel::Receiver<crate::hc::Stream>,
    silence: std::time::Duration,
    mut credit: impl FnMut(usize),
) -> Result<Value, String> {
    use std::time::{Duration, Instant};
    let mut deadline = Instant::now() + silence;
    let mut pending = Vec::new();
    let mut stage = "starting";
    loop {
        match stream.try_recv() {
            Ok(crate::hc::Stream::Data(bytes)) => {
                credit(bytes.len());
                pending.extend_from_slice(&bytes);
                while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                    if end > HANDOFF_LINE_LIMIT { return Err("Pi handoff transport: helper reply exceeds its bound".into()); }
                    let line: Value = serde_json::from_slice(&pending[..end])
                        .map_err(|_| "Pi handoff transport: invalid helper reply")?;
                    pending.drain(..=end);
                    if line.get("error").is_some() {
                        return Err("Pi handoff transport: helper returned an error".into());
                    }
                    if line["type"] == "heartbeat" {
                        stage = match line["stage"].as_str() {
                            Some("starting") => "starting", Some("identity") => "identity",
                            Some("sampling") => "sampling", Some("waiting") => "waiting",
                            _ => return Err("Pi handoff transport: invalid heartbeat".into()),
                        };
                        deadline = Instant::now() + silence;
                    } else {
                        let valid = match line["outcome"].as_str() {
                            Some("switching" | "failed" | "unknown") => true,
                            Some("refused") => line["code"].as_str().is_some_and(|code| !code.is_empty()),
                            Some("legacy-refused") => line["reason"].as_str().is_some_and(|reason| !reason.is_empty()),
                            _ => false,
                        };
                        if !valid {
                            return Err("Pi handoff transport: invalid helper result".into());
                        }
                        return Ok(line);
                    }
                }
                if pending.len() > HANDOFF_LINE_LIMIT { return Err("Pi handoff transport: helper reply exceeds its bound".into()); }
            }
            Ok(crate::hc::Stream::Closed(_)) => return Err("Pi handoff transport: helper exited without a reply".into()),
            Ok(crate::hc::Stream::Lost) | Err(async_channel::TryRecvError::Closed) => return Err("Pi handoff transport: connection lost".into()),
            Ok(crate::hc::Stream::InputRejected(_)) => return Err("Pi handoff transport: helper input rejected".into()),
            Err(async_channel::TryRecvError::Empty) => {
                if Instant::now() >= deadline {
                    return Ok(json!({"outcome":"unknown", "stage":"helper", "reasonCode":"helper-silent", "seconds":10, "helperStage":stage}));
                }
                std::thread::sleep(Duration::from_millis(20).min(deadline.saturating_duration_since(Instant::now())));
            }
        }
    }
}

/// A handoff has no total deadline, but a silent helper cannot leave it pending forever.
fn handoff_stream(core: &Core, params: &Value) -> Result<Value, String> {
    let argv: Vec<String> = serde_json::from_value(params["argv"].clone())
        .map_err(|_| "Pi handoff transport: invalid helper arguments")?;
    let input = base64::engine::general_purpose::STANDARD
        .decode(params["input"].as_str().unwrap_or_default())
        .map_err(|_| "Pi handoff transport: invalid helper input")?;
    let started = core.exec_stream(argv, None, params["on"].as_str())
        .map_err(|_| "Pi handoff transport: unable to start helper")?;
    let channel = started.channel;
    for chunk in input.chunks(64 * 1024) { core.input(channel, chunk); }
    core.close_input(channel);
    let answer = read_handoff_stream(&started.stream, HANDOFF_HELPER_SILENCE, |n| core.credit(channel, n));
    core.detach(channel);
    answer
}

/// A single broker send and read-only status polling, run on the Pi's machine.
/// Once a send may have reached the socket, every uncertain exit is reported
/// as unknown; a timeout never cancels a message already in the broker queue.
const HEADLESS_SEND_CLIENT: &str = r#"
const net = require('node:net');
const crypto = require('node:crypto');
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', chunk => { input += chunk; });
process.stdin.on('end', async () => {
  const {socket, text, deadline} = JSON.parse(input);
  const id = crypto.randomUUID();
  let attempted = false;
  const unknown = () => ({outcome: attempted ? 'unknown' : 'not-sent'});
  const request = (body) => new Promise(resolve => {
    if (Date.now() >= deadline) return resolve(unknown());
    const connection = net.createConnection(socket);
    let bytes = Buffer.alloc(0), done = false;
    const finish = reply => { if (done) return; done = true; clearTimeout(timer); connection.destroy(); resolve(reply); };
    const timer = setTimeout(() => finish(unknown()), Math.max(1, deadline - Date.now()));
    connection.on('connect', () => {
      if (Date.now() >= deadline) return finish(unknown());
      if (body.op === 'send') attempted = true;
      connection.write(JSON.stringify(body) + '\n');
    });
    connection.on('data', part => {
      if (bytes.length + part.length > 4096) return finish(unknown());
      bytes = Buffer.concat([bytes, part]);
      const end = bytes.indexOf(10);
      if (end < 0) return;
      try {
        const reply = JSON.parse(bytes.subarray(0, end).toString('utf8'));
        if (reply.v !== 1 || reply.id !== id || !['queued','submitted','refused','failed','unknown'].includes(reply.outcome) ||
            (['refused','failed'].includes(reply.outcome) && typeof reply.reason !== 'string')) return finish(unknown());
        finish(reply);
      } catch { finish(unknown()); }
    });
    connection.on('error', () => finish(unknown()));
    connection.on('close', () => finish(unknown()));
  });
  let reply = await request({v:1, op:'send', id, text, from:'app', deadline});
  while (reply.outcome === 'queued' && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, Math.min(100, Math.max(0, deadline - Date.now()))));
    reply = await request({v:1, op:'status', id});
  }
  if (reply.outcome === 'queued') reply = {outcome:'unknown'};
  process.stdout.write(JSON.stringify(reply));
});
"#;

fn headless_broker_message(core: &Core, address: &str, record: &Value, text: &str, deadline: u64) -> Result<(), String> {
    let deadline = deadline.min(now_ms().saturating_add(55_000));
    ensure_send_time(deadline)?;
    let route = rpc_pane(record).ok_or("The headless broker identity is unavailable; no message was sent.")?;
    let label = pi_label(record).ok_or("The Pi identity is unavailable; no message was sent.")?;
    let node = label["node"].as_str().filter(|s| !s.is_empty()).ok_or("The Pi runtime is unavailable; no message was sent.")?;
    let (machine, id) = address.split_once('/').map_or((None, address), |(machine, id)| (Some(machine), id));
    let current = core.terminal_get_timeout(address, &["address", "pid", "state", "foreground", "labels"], std::time::Duration::from_secs(3))
        .map_err(|_| "Cannot verify the headless helper; no message was sent.")?;
    if current["address"].as_str().is_none_or(|actual| actual != address && actual != id)
        || current["labels"]["herdr.rpc.headless"] != "true"
        || rpc_pane(&current).as_ref() != Some(&route)
        || validate_identity(&current, &label).is_err()
    {
        return Err("The headless helper changed; no message was sent. Inspect it again.".into());
    }
    ensure_send_time(deadline)?;
    let input = serde_json::to_vec(&json!({"socket":route["socket"], "text":text, "deadline":deadline})).map_err(|e| e.to_string())?;
    if input.len() > 256 * 1024 - 1024 { return Err("The headless message is too large; no message was sent.".into()); }
    let seconds = (deadline.saturating_sub(now_ms()).saturating_add(999) / 1000).max(1);
    let unknown = || "The headless broker did not confirm delivery. The message may still be queued or submitted; inspect the helper before resending.".to_owned();
    let observed = core.call_timeout("machine.exec", json!({
        "on":machine, "argv":[node,"-e",HEADLESS_SEND_CLIENT],
        "input":base64::engine::general_purpose::STANDARD.encode(input), "timeout":seconds.saturating_add(1),
    }), std::time::Duration::from_secs(seconds.saturating_add(3))).map_err(|_| unknown())?;
    if observed["timed_out"] == true || observed["code"] != 0 { return Err(unknown()); }
    let output = base64::engine::general_purpose::STANDARD.decode(observed["stdout"].as_str().unwrap_or_default()).map_err(|_| unknown())?;
    if output.len() > 4096 { return Err(unknown()); }
    let reply: Value = serde_json::from_slice(&output).map_err(|_| unknown())?;
    match reply["outcome"].as_str() {
        Some("submitted") => Ok(()),
        Some("not-sent") => Err("The headless broker could not be reached before the deadline; no message was sent.".into()),
        Some("refused") => Err(format!("The headless broker refused the message: {}. No message was sent.", reply["reason"].as_str().unwrap_or("unavailable").chars().take(500).collect::<String>())),
        Some("failed") => Err(format!("The headless broker reported a delivery failure: {}. Inspect the helper before resending.", reply["reason"].as_str().unwrap_or("unknown").chars().take(500).collect::<String>())),
        _ => Err(unknown()),
    }
}

pub(crate) fn pi_request(core: &Core, address: &str, record: &Value, mut envelope: Value) -> Result<Value, String> {
    let renaming = envelope["action"] == "rename";
    let ownership_event = envelope["action"] == "ownership-event";
    let rpc_send = envelope["action"] == "rpc-send" || envelope["action"] == "rpc-initial";
    if rpc_send && record["labels"]["herdr.rpc.headless"] == "true" {
        return Err("The headless broker message route is not available; the message was not sent.".into());
    }
    let rpc_stop = envelope["action"] == "rpc-stop";
    let capability = if renaming { "rename" } else if ownership_event { "ownershipEvents" } else if envelope["action"] == "rpc-initial" { "rpcInitial" } else if rpc_send { "rpcSend" } else { "inspect" };
    if !current_pi(record) || pi_label(record).is_none_or(|label| label[capability] != 1) {
        let reason = if renaming { "Pi rename is unavailable; reload this Pi with Herdr Workflow enabled" }
            else if rpc_send { "This Pi does not support GUI v2 message delivery. Reload it with the updated Herdr integration, or switch it to TUI." }
            else { "The Pi integration is unavailable; reload this Pi" };
        return Err(reason.into());
    }
    let handing_off = envelope["action"] == "pane-rpc";
    let handoff_liveness = handing_off && supports_handoff_liveness(record);
    if handing_off {
        if handoff_liveness {
            envelope["handoffLiveness"] = json!(1);
        } else if let Some(fields) = envelope.as_object_mut() {
            fields.remove("handoffLiveness");
        }
    }
    let current_helper = if handing_off {
        let machine = address.split_once('/').map(|(machine, _)| machine);
        // Keep the live Pi's identity and hc route, but use the App's current
        // reply decoder. An older immutable helper loses a definite refusal
        // on stderr, indistinguishable from an unconfirmed delivery.
        let Some(helper) = crate::pi_install::request_helper(machine) else {
            return Ok(json!({"outcome":"refused","code":"unavailable"}));
        };
        Some(helper)
    } else {
        None
    };
    if handoff_liveness && core.supports("exec_stream") {
        envelope["handoffStream"] = json!(1);
    } else if let Some(fields) = envelope.as_object_mut() {
        fields.remove("handoffStream");
    }
    let mut params = exec_params(address, record, envelope, current_helper.as_deref())?;
    if handoff_liveness && core.supports("exec_stream") {
        return handoff_stream(core, &params);
    }
    // Older cores lack streams. Their bounded exec has a 600-second ceiling;
    // this fallback cannot promise unlimited progress across that transport.
    let seconds = if handoff_liveness { 600 } else if ownership_event { 12 } else if renaming || rpc_send || handing_off || rpc_stop { 15 } else { 5 };
    params["timeout"] = json!(seconds);
    let unconfirmed = "Pi did not confirm the rename; check the session name before retrying";
    let observed = core
        .call_timeout("machine.exec", params, std::time::Duration::from_secs(seconds + 2))
        .map_err(|error| if renaming { unconfirmed.into() } else { format!("Pi session unavailable: {error:#}") })?;
    if renaming && observed["timed_out"] == true {
        return Err(unconfirmed.into());
    }
    if rpc_send && observed["timed_out"] == true {
        return Err("The GUI v2 message request timed out".into());
    }
    if observed["code"] != 0 || observed["timed_out"] == true {
        let reason = base64::engine::general_purpose::STANDARD
            .decode(observed["stderr"].as_str().unwrap_or_default()).unwrap_or_default();
        let reason = String::from_utf8_lossy(&reason);
        if rpc_send && reason.trim().is_empty() {
            return Err(format!("The GUI v2 message helper did not return a confirmation (exit {})", observed["code"]));
        }
        return Err(format!("Pi session unavailable: {}", reason.trim().chars().take(1000).collect::<String>()));
    }
    let output = base64::engine::general_purpose::STANDARD
        .decode(observed["stdout"].as_str().unwrap_or_default())
        .map_err(|_| "Invalid Pi session reply")?;
    if output.len() > 128 * 1024 { return Err("Pi session reply exceeds its transport bound".into()); }
    let confirmation: Value = serde_json::from_slice(&output).map_err(|_| "Invalid Pi session reply")?;
    if let Some(error) = confirmation["error"].as_str() { return Err(error.into()); }
    Ok(confirmation)
}
/// Submit the initial task once, after this kept terminal publishes its matching
/// headless RPC child. An uncertain reply is never retried: the caller retains
/// the terminal address and must inspect it before taking further action.
pub(crate) fn initial_rpc_message(core: &Core, address: &str, message: &str, deadline: Option<u64>) -> Result<(), String> {
    let deadline = deadline.unwrap_or(u64::MAX).min(now_ms().saturating_add(45_000));
    let mut root = None;
    loop {
        if now_ms() >= deadline {
            return Err("The headless helper did not become ready; the initial task was not sent.".into());
        }
        let record = core.terminal_get(address, &["pid", "state", "labels"])
            .map_err(|error| format!("Cannot inspect the new helper; the initial task was not sent: {error:#}"))?;
        if record["labels"]["herdr.rpc.headless"] != "true" {
            return Err("The new helper is not the expected headless RPC launch; the initial task was not sent.".into());
        }
        if record["state"] != "live" {
            return Err("The new helper exited before its initial task was sent.".into());
        }
        if let Some(pid) = record["pid"].as_u64() {
            if root.is_some_and(|previous| previous != pid) {
                return Err("The new helper changed process before its initial task was sent.".into());
            }
            root = Some(pid);
        }
        if rpc_pane(&record).is_some() {
            return headless_broker_message(core, address, &record, message, deadline);
        }
        if now_ms() >= deadline {
            return Err("The headless helper did not become ready; the initial task was not sent.".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
fn send_rpc_message(
    core: &Core,
    address: &str,
    record: &Value,
    args: &Value,
    label: &Value,
    deadline: u64,
) -> Result<Value, String> {
    if rpc_pane(record).is_none() {
        return Err("The GUI v2 connection changed. Inspect the agent before sending again.".into());
    }
    let message = send_message(record, args)?;
    let inspect = "Inspect the agent before resending.";
    let reply = pi_request(core, address, record, json!({
        "action": "rpc-send", "message": message, "deadline": deadline,
    }))
        .map_err(|error| format!("{error} {inspect}"))?;
    if reply["outcome"] != "submitted" {
        return Err(format!("Pi did not confirm GUI v2 message submission. {inspect}"));
    }
    Ok(json!({
        "terminal": address, "pid": label["pid"], "session": label["session"],
        "action": "agent.send", "outcome": "submitted",
    }))
}

fn pi_snapshot(core: &Core, address: &str, record: &Value) -> Result<Value, String> {
    let confirmation = pi_request(core, address, record, json!({"action":"inspect"}))?;
    let snapshot = &confirmation["snapshot"];
    if confirmation["outcome"] != "inspected"
        || !snapshot["busy"].is_boolean()
        || !snapshot["events"].is_array()
        || snapshot.to_string().len() > 48 * 1024
    {
        return Err("Invalid Pi timeline reply; reload this Pi".into());
    }
    Ok(snapshot.clone())
}
fn rename_name<'a>(record: &Value, args: &'a Value) -> Result<&'a str, String> {
    if matches!(record["state"].as_str(), Some("asleep" | "waking")) {
        return Err("This Pi is asleep or waking. Rename it once it is running.".into());
    }
    validate_identity(record, args)?;
    let name = args["name"]
        .as_str()
        .map(|name| name.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}'))
        .filter(|name| !name.is_empty() && name.encode_utf16().count() <= 256
            && !name.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')))
        .ok_or("Use a single-line Pi session name of at most 256 characters")?;
    Ok(name)
}

fn rename(core: &Core, address: &str, record: &Value, args: &Value) -> Result<Value, String> {
    let name = rename_name(record, args)?;
    let reply = pi_request(core, address, record, json!({"action":"rename", "name":name}))?;
    if reply["outcome"] != "renamed" || reply["name"] != name {
        return Err("Pi did not confirm the rename; check the session name before retrying".into());
    }
    Ok(json!({"terminal":address, "pid":args["pid"], "session":args["session"], "name":name, "outcome":"renamed"}))
}

fn history_envelope(args: &Value) -> Result<Value, String> {
    let mut envelope = json!({"action":"history"});
    for key in ["query", "caseSensitive", "before", "limit"] {
        let Some(value) = args.get(key) else { continue };
        let valid = match key {
            "query" => value.as_str().is_some_and(|s| s.encode_utf16().count() <= 200),
            "caseSensitive" => value.is_boolean(),
            "before" => value.as_u64().is_some_and(|n| n <= 9_007_199_254_740_991),
            "limit" => value.as_u64().is_some_and(|n| (1..=50).contains(&n)),
            _ => unreachable!(),
        };
        if !valid { return Err(format!("Invalid agent.history {key}")); }
        envelope[key] = value.clone();
    }
    Ok(envelope)
}
fn verify_inspected(core: &Core, address: &str, previous: &Value) -> Result<(), String> {
    let current = core
        .terminal_get(address, &["state", "labels", "pid", "foreground"])
        .map_err(|_| "Cannot verify the inspected terminal")?;
    if current_pi(previous) {
        validate_identity(&current, &pi_label(previous).unwrap())?;
    } else if sleeping_pi(previous) {
        validate_sleeping_identity(&current, &pi_label(previous).expect("sleeping Pi has a label"))?;
    } else if current_pi(&current)
        || current["pid"] != previous["pid"]
        || current["state"] != previous["state"]
    {
        return Err("The terminal changed during inspection; inspect it again".into());
    }
    Ok(())
}
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_millis().min(u64::MAX as u128) as u64
}

fn ensure_send_time(deadline: u64) -> Result<(), String> {
    if now_ms() >= deadline { Err("The send deadline expired; no message was sent".into()) } else { Ok(()) }
}

pub(crate) fn validate_sleeping_identity(record: &Value, args: &Value) -> Result<Value, String> {
    if !sleeping_pi(record) {
        return Err("The agent is no longer asleep; inspect it again".into());
    }
    let label = pi_label(record).expect("sleeping Pi has a label");
    if args["pid"].as_u64().is_none() || args["pid"] != label["pid"]
        || args["session"].as_str().is_none() || args["session"] != label["session"]
    {
        return Err("The agent PID or session changed. Inspect it and use the current identity.".into());
    }
    Ok(label)
}

fn resumed_pi(record: &Value, old: &Value) -> Result<bool, String> {
    let Some(label) = pi_label(record) else { return Ok(false) };
    if label["session"] != old["session"] {
        return Err("The agent session changed during wake; no message was sent".into());
    }
    Ok(current_pi(record) && label["startup"] == "started"
        && label["token"].as_str().is_some_and(|s| !s.is_empty())
        && label["token"] != old["token"])
}

fn wake_for_send(core: &Core, address: &str, record: &Value, args: &Value) -> Result<Value, String> {
    let old = validate_sleeping_identity(record, args)?;
    // Validate before waking: invalid input must not cause a lifecycle change.
    if record["labels"]["herdr.rpc.headless"] == "true" {
        headless_message_text(record, args)?;
    } else {
        send_params(address, record, args, None)?;
    }
    wake_pi(core, address, &old, "deadline")
}

pub(crate) fn wake_for_ownership(core: &Core, address: &str, record: &Value, args: &Value) -> Result<Value, String> {
    let old = validate_sleeping_identity(record, args)?;
    if old["ownershipEvents"] != 1 { return Err("The sleeping Pi does not support ownership notices".into()); }
    wake_pi(core, address, &old, "ownershipEvents")
}

fn wake_pi(core: &Core, address: &str, old: &Value, capability: &str) -> Result<Value, String> {
    core.call_timeout("terminal.wake", json!({"terminal":address}), std::time::Duration::from_secs(12))
        .map_err(|e| format!("Cannot wake {address}; no message was sent: {e:#}"))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let current = core.terminal_get_timeout(address, &["state", "labels", "pid", "foreground"], std::time::Duration::from_secs(2))
            .map_err(|e| format!("Cannot inspect {address} after wake; no message was sent: {e:#}"))?;
        if resumed_pi(&current, old)? {
            if pi_label(&current).is_none_or(|label| label[capability] != 1) {
                return Err("The resumed Pi does not support safe wake delivery; update its integration and inspect it again. No message was sent".into());
            }
            return Ok(current);
        }
        if !matches!(current["state"].as_str(), Some("live" | "waking")) {
            return Err("Wake did not produce a live Pi; no message was sent".into());
        }
        if std::time::Instant::now() >= deadline {
            return Err("The resumed Pi did not become ready; no message was sent".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A live terminal whose Pi has exited and that now runs something else, such as the shell.
fn left_to_shell(record: &Value) -> bool {
    record["state"] == "live"
        && !current_pi(record)
        && pi_label(record).is_some()
        && summary("", record, None)["exited"] == true
}

const PANELESS_HELPER: &str = "herdr.helper-paneless";

fn paneless_helper(record: &Value) -> bool {
    record["labels"][PANELESS_HELPER] == "true"
}

struct HelperClaim {
    key: crate::helper_relations::DocKey,
    doc: Value,
    session: String,
    released: bool,
}

/// Resolve the recorded owner of a saved paneless helper without treating its
/// stale Pi label as a live identity. The ownership document is authoritative;
/// an untouched launch label is accepted only while no document exists.
fn helper_claim(
    core: &Core,
    address: &str,
    record: &Value,
    args: &Value,
    by: &ClosedBy<'_>,
) -> Result<HelperClaim, String> {
    let (actor_terminal, actor_session) = match by {
        ClosedBy::Agent { terminal, session } => (*terminal, *session),
        ClosedBy::User => {
            return Err("Only the recorded owner agent can retire a saved paneless helper.".into());
        }
    };
    if !exact_address(actor_terminal) || actor_session.is_empty() {
        return Err("The owner identity is invalid; nothing was retired.".into());
    }
    let pi = pi_label(record)
        .ok_or("No retained Pi identity in this terminal. Inspect it before retiring it.")?;
    validate_pi_label(&pi, args)?;
    let session = pi["session"]
        .as_str()
        .filter(|session| !session.is_empty())
        .ok_or("No retained Pi session in this terminal. Inspect it before retiring it.")?
        .to_owned();
    let root = crate::helper_relations::root(address, record)?;
    let key = crate::helper_relations::DocKey::from_root(&root)?;
    let doc = core
        .call("doc.get", key.args())
        .map_err(|e| format!("Cannot read who owns {address}: {e:#}"))?;
    crate::helper_relations::validate_document(&doc)?;
    let stored = &doc["value"];
    let lineage = crate::helper_relations::label(record, "herdr.helper-root")?
        .filter(|lineage| pi["session"] == lineage["session"]);
    if let Some(lineage) = &lineage {
        if stored["version"] != 2
            || stored["active"] != address
            || stored["targetSession"] != lineage["session"]
            || stored["arrival"]["terminal"] != address
            || stored["arrival"]["operationId"] != lineage["operationId"]
        {
            return Err("Helper lineage is not the committed active route".into());
        }
    } else if stored["version"] == 2 && stored["active"] != address {
        return Err("The helper moved to another terminal".into());
    }
    if stored["version"] == 2 && !stored["pending"].is_null() {
        return Err(format!(
            "Helper {address} has a pending ownership handoff; it cannot be retired now."
        ));
    }
    let launch_kind = record["labels"]["herdr.relation"]
        .as_str()
        .filter(|kind| matches!(*kind, "subagent" | "replica"));
    let (owner, kind) = if stored.is_null() {
        let initial = crate::helper_relations::label(record, "herdr.helper-owner")?;
        if initial.as_ref().is_some_and(|owner| {
            owner["terminal"].as_str().is_none_or(str::is_empty)
                || owner["session"].as_str().is_none_or(str::is_empty)
        }) {
            return Err("invalid initial owner".into());
        }
        let initial = initial.filter(|_| {
            pi["helperSession"]
                .as_str()
                .is_none_or(|first| first == session)
        });
        (initial, launch_kind)
    } else if stored["targetSession"].as_str() != Some(session.as_str())
        || stored["owner"].is_null()
    {
        (None, None)
    } else {
        let kind = if stored["version"] == 1 {
            Some("tamed")
        } else {
            stored["relation"].as_str().or(launch_kind)
        };
        (Some(stored["owner"].clone()), kind)
    };
    let Some(owner) = owner else {
        let released = !stored.is_null()
            && stored["owner"].is_null()
            && stored["targetSession"].as_str() == Some(session.as_str());
        if released {
            return Ok(HelperClaim {
                key,
                doc,
                session,
                released: true,
            });
        }
        return Err(format!(
            "No recorded owner of {address} matches this Pi session; inspect it before retiring it."
        ));
    };
    if !matches!(kind, Some("subagent" | "replica")) {
        return Err(format!(
            "Only a sub-agent or replica owned by you can be retired, not a claimed or user-started agent."
        ));
    }
    if owner["terminal"].as_str() != Some(actor_terminal)
        || owner["session"].as_str() != Some(actor_session)
    {
        return Err(format!(
            "Only the recorded owner {}/{} can retire {address}; this request is from {}/{}.",
            owner["terminal"].as_str().unwrap_or("?"),
            owner["session"].as_str().unwrap_or("?"),
            actor_terminal,
            actor_session
        ));
    }
    Ok(HelperClaim {
        key,
        doc,
        session,
        released: false,
    })
}

fn release_ownership(
    core: &Core,
    key: &crate::helper_relations::DocKey,
    doc: &Value,
    session: &str,
) -> Result<(), String> {
    let base = doc["version"]
        .as_u64()
        .ok_or("The ownership document has no valid revision")?;
    let stored = &doc["value"];
    let next = if stored.is_null() {
        json!({"version":1,"targetSession":session,"owner":null,"relation":null})
    } else if stored["version"] == 1 {
        let mut next = json!({"version":1,"targetSession":session,"owner":null,"relation":null});
        if let Some(deliveries) = stored.get("ownershipDeliveries") {
            next["ownershipDeliveries"] = deliveries.clone();
        }
        next
    } else if stored["version"] == 2 {
        let revision = crate::helper_relations::revision(doc)
            .checked_add(1)
            .ok_or("Ownership revision exhausted")?;
        let mut next = stored.clone();
        next["targetSession"] = json!(session);
        next["owner"] = Value::Null;
        next["relation"] = Value::Null;
        next["ownerRevision"] = json!(revision);
        next
    } else {
        return Err("The ownership document has an unknown version".into());
    };
    let mut params = key.args();
    params["version"] = json!(base);
    params["value"] = next;
    let response = core.call_timeout(
        "doc.set",
        params,
        std::time::Duration::from_secs(10),
    );
    let after = core
        .call("doc.get", key.args())
        .map_err(|e| format!("Cannot confirm ownership release: {e:#}"))?;
    let confirmed = after["version"]
        .as_u64()
        .is_some_and(|version| version > base)
        && !after["value"].is_null()
        && after["value"]["owner"].is_null()
        && after["value"]["targetSession"].as_str() == Some(session);
    if confirmed {
        return Ok(());
    }
    let write = match response {
        Ok(reply) => format!("unexpected reply {reply}"),
        Err(error) => format!("{error:#}"),
    };
    Err(format!(
        "Ownership release was not confirmed (last attempt: {write}); inspect the helper before removing its worktree."
    ))
}

/// Handback evidence: the helper's Core record is finished with no scheduled
/// recovery and its ownership document explicitly has no owner.
pub(crate) fn retirement_confirmation(core: &Core, address: &str) -> Result<Value, String> {
    if !exact_address(address) {
        return Err("Use an exact terminal id when confirming retirement.".into());
    }
    let record = core
        .call("terminal.get", json!({"terminal":address}))
        .map_err(|e| format!("Cannot inspect {address}: {e:#}"))?;
    if record["address"].as_str().is_none_or(|actual| actual != address) {
        return Err("The selector resolved through a display name. Use the stable terminal id.".into());
    }
    if !paneless_helper(&record) || record["state"] != "finished" {
        return Err(format!(
            "{address} is not a finished saved paneless helper; retirement is not confirmed."
        ));
    }
    if !record["recovery"].is_null()
        || !record.get("recover").is_none_or(Value::is_null)
        || record["restartable"] == true
    {
        return Err(format!(
            "{address} still has a scheduled recovery record; retirement is not confirmed."
        ));
    }
    let pi = pi_label(&record).ok_or("No retained Pi identity for this helper")?;
    let session = pi["session"]
        .as_str()
        .filter(|session| !session.is_empty())
        .ok_or("No retained Pi session for this helper")?;
    let root = crate::helper_relations::root(address, &record)?;
    let key = crate::helper_relations::DocKey::from_root(&root)?;
    let doc = core
        .call("doc.get", key.args())
        .map_err(|e| format!("Cannot read who owns {address}: {e:#}"))?;
    crate::helper_relations::validate_document(&doc)?;
    if doc["value"].is_null()
        || !doc["value"]["owner"].is_null()
        || doc["value"]["targetSession"].as_str() != Some(session)
    {
        return Err(format!(
            "{address} still has a recorded owner; retirement is not confirmed."
        ));
    }
    if doc["value"]["version"] == 2 && !doc["value"]["pending"].is_null() {
        return Err(format!(
            "{address} has a pending ownership handoff; retirement is not confirmed."
        ));
    }
    let resolved = crate::helper_relations::resolve(address, &record, &doc)?;
    if resolved["pending"] == true
        || !resolved["owner"].is_null()
        || !resolved["ownerSession"].is_null()
        || !resolved["kind"].is_null()
    {
        return Err(format!(
            "{address} still resolves to an owner; retirement is not confirmed."
        ));
    }
    Ok(json!({
        "confirmed": true,
        "ownership": null,
        "scheduledRecovery": false,
        "state": "finished",
    }))
}

fn remove(
    core: &Core,
    address: &str,
    record: &Value,
    args: &Value,
    placement: Option<&Value>,
    closed_by: ClosedBy<'_>,
) -> Result<Value, String> {
    let finished = record["state"] == "finished";
    // An unplaced agent has no tab to close; placed agents must own their tab.
    if placement.is_some() {
        require_dedicated(placement)?;
    }
    let exit = if finished {
        let label = pi_label(record).ok_or("No current Pi identity in this terminal. Inspect it before acting.")?;
        validate_pi_label(&label, args)?;
        exit_details(record)
    } else {
        if record["state"] == "asleep" {
            validate_sleeping_identity(record, args)?;
        } else if placement.is_none()
            && paneless_helper(record)
            && record["state"] == "live"
            && !current_pi(record)
        {
            // The retained label matches the stale helper identity, but Core may
            // have relaunched recovery into a new process. left_to_shell and an
            // unconditional terminal.kill would then use that stale identity to
            // close a live recovered process. No stock operation fences this, so
            // refuse without touching ownership, keep or recovery.
            let _ = helper_claim(core, address, record, args, &closed_by)?;
            return Err(if record["pid"].is_null() {
                format!(
                    "Cannot safely retire saved paneless helper {address}: its Core recovery record may still launch a program and this Core cannot atomically fence that launch. No ownership, keep flag or recovery record was changed; inspect it before removing its worktree."
                )
            } else {
                format!(
                    "Cannot safely retire live paneless helper {address}: its running process does not match the retained Pi identity, so a stale identity cannot authorize a kill. No ownership, keep flag or recovery record was changed; inspect the current identity before acting."
                )
            });
        } else if left_to_shell(record) {
            // The Pi exited and the terminal runs the shell it left; the caller proves it
            // knows the ended identity. Without this its tab could only be closed by hand.
            validate_pi_label(&pi_label(record).expect("checked ended Pi"), args)?;
        } else {
            validate_identity(record, args)?;
        }
        label_close(core, address, closed_by);
        let killed = core
            .call_timeout("terminal.kill", json!({"terminal":address}), std::time::Duration::from_secs(20))
            .map_err(|e| format!("agent.remove: {e:#}"))?;
        if killed["state"] == "live" {
            return Err("The terminal is still live; its tab was retained.".into());
        }
        exit_details(&killed)
    };
    let mut retirement = None;
    if finished
        && placement.is_none()
        && paneless_helper(record)
        && matches!(&closed_by, ClosedBy::Agent { .. })
    {
        if !record["recovery"].is_null()
            || !record.get("recover").is_none_or(Value::is_null)
            || record["restartable"] == true
        {
            return Err(format!(
                "Saved paneless helper {address} still has a Core recovery record; retirement is not confirmed and its ownership was left unchanged."
            ));
        }
        let claim = helper_claim(core, address, record, args, &closed_by)?;
        if !claim.released {
            release_ownership(core, &claim.key, &claim.doc, &claim.session)?;
        }
        retirement = Some(retirement_confirmation(core, address)?);
    }
    let mut result = json!({
        "terminal":address,"pid":args["pid"],"session":args["session"],"action":"agent.remove","outcome":"removed"
    });
    if let Some(exit) = exit {
        result["exit"] = exit;
    }
    if let Some(retirement) = retirement {
        result["retirement"] = retirement;
    }
    Ok(result)
}

/// Park-only removal of an agent that has no window placement. Unlike ordinary
/// agent.remove, this must never remove a terminal that has returned to a shell.
/// The caller checks the window again immediately before the close is initiated.
pub(crate) fn remove_parked(
    core: &Core,
    args: &Value,
    closed_by: ClosedBy<'_>,
    check_paneless: impl FnOnce() -> Result<(), String>,
) -> Result<Value, String> {
    let address = args["terminal"]
        .as_str()
        .filter(|s| exact_address(s))
        .ok_or("Use an exact terminal id such as t7 or machine/t7, not a display name")?;
    let record = core.call("terminal.get", json!({"terminal":address}))
        .map_err(|e| format!("Cannot inspect {address}: {e:#}"))?;
    let id = address.rsplit('/').next().unwrap_or(address);
    if record["address"].as_str().is_none_or(|actual| actual != address && actual != id) {
        return Err("The selector resolved through a display name. Use the stable terminal id from agent.list.".into());
    }
    let finished = record["state"] == "finished";
    if finished {
        validate_pi_label(&pi_label(&record).ok_or("No current Pi identity in this terminal. Inspect it before acting.")?, args)?;
    } else if record["state"] == "asleep" {
        validate_sleeping_identity(&record, args)?;
    } else {
        validate_identity(&record, args)?;
    }
    check_paneless()?;
    let exit = if finished {
        exit_details(&record)
    } else {
        label_close(core, address, closed_by);
        let killed = core.call_timeout("terminal.kill", json!({"terminal":address}), std::time::Duration::from_secs(20))
            .map_err(|e| format!("agent.remove: {e:#}"))?;
        if killed["state"] == "live" {
            return Err("The terminal is still live; its tab was retained.".into());
        }
        exit_details(&killed)
    };
    let mut result = json!({
        "terminal":address,"pid":args["pid"],"session":args["session"],"action":"agent.remove","outcome":"removed"
    });
    if let Some(exit) = exit { result["exit"] = exit; }
    Ok(result)
}
/// Runs on a worker. Re-read before mutations rather than trusting the window cache.
pub fn request(
    core: &Core,
    action: &str,
    args: &Value,
    placement: Option<&Value>,
    deadline: Option<u64>,
    closed_by: ClosedBy<'_>,
    cached_crash: &Value,
) -> Result<Value, String> {
    let address = args["terminal"]
        .as_str()
        .filter(|s| exact_address(s))
        .ok_or("Use an exact terminal id such as t7 or machine/t7, not a display name")?;
    let mut record = core
        .call("terminal.get", json!({"terminal":address}))
        .map_err(|e| format!("Cannot inspect {address}: {e:#}"))?;
    if crash_signal(&record, cached_crash).is_some() {
        record[PI_CRASH] = cached_crash.clone();
    }
    let id = address.rsplit('/').next().unwrap_or(address);
    if record["address"]
        .as_str()
        .is_none_or(|actual| actual != address && actual != id)
    {
        return Err("The selector resolved through a display name. Use the stable terminal id from agent.list.".into());
    }
    if action == "agent.inspect" {
        let lines = args
            .get("lines")
            .map(|n| {
                n.as_u64()
                    .filter(|n| *n <= 400)
                    .ok_or("lines must be an integer from 0 through 400")
            })
            .transpose()?
            .unwrap_or(80);
        let mode = screen_mode(args)?;
        let mut result = summary(address, &record, placement);
        if mode == Some(false) {
            return Ok(result);
        }
        if mode.is_none() {
            if result["exit"].is_object() {
                result["source"] = json!("exit");
                result["inspection"] = inactive_snapshot();
                return Ok(result);
            }
            if sleeping_pi(&record) {
                verify_inspected(core, address, &record)?;
                result["source"] = json!("sleeping");
                result["inspection"] = sleeping_snapshot();
                return Ok(result);
            }
            let snapshot = pi_snapshot(core, address, &record)?;
            verify_inspected(core, address, &record)?;
            result["status"] = json!(if snapshot["pendingQuestion"].is_string() { "blocked" } else if snapshot["busy"] == true { "working" } else if snapshot["failed"] == true { "error" } else { "idle" });
            result["source"] = json!("pi");
            result["inspection"] = snapshot;
            return Ok(result);
        }
        let read = core.call("terminal.read", json!({"terminal":address,"lines":lines}))
            .map_err(|e| format!("Cannot read {address}: {e:#}"))?;
        verify_inspected(core, address, &record)?;
        result["source"] = json!("screen");
        result["screen"] = read["text"].clone();
        result["screenComplete"] = read["complete"].clone();
        result["screenHow"] = read["how"].clone();
        result["screenWhy"] = read["why"].clone();
        return Ok(result);
    }
    if action == "agent.history" {
        let envelope = history_envelope(args)?;
        let confirmation = pi_request(core, address, &record, envelope.clone())?;
        let key = if envelope.get("query").is_some() { "matches" } else { "items" };
        if confirmation["outcome"] != "history" || !confirmation[key].is_array() || confirmation[key].to_string().len() > 120 * 1024 {
            return Err("Invalid Pi history reply".into());
        }
        verify_inspected(core, address, &record)?;
        let label = pi_label(&record).ok_or("Pi identity unavailable")?;
        let mut result = json!({"terminal":address,"pid":label["pid"],"session":label["session"]});
        result[key] = confirmation[key].clone();
        return Ok(result);
    }
    if action == "agent.rename" {
        return rename(core, address, &record, args);
    }
    if action == "agent.remove" {
        return remove(core, address, &record, args, placement, closed_by);
    }
    if action == "agent.send" {
        if let Some(deadline) = deadline { ensure_send_time(deadline)?; }
    }
    let record = if action == "agent.send" && sleeping_pi(&record) {
        // These checks do not attempt wake and retain their ordinary refusal semantics.
        validate_sleeping_identity(&record, args)?;
        if record["labels"]["herdr.rpc.headless"] == "true" {
            headless_message_text(&record, args)?;
        } else {
            send_params(address, &record, args, None)?;
        }
        match wake_for_send(core, address, &record, args) {
            Ok(record) => record,
            Err(error) => return Ok(json!({"error":error,"code":"HERDR_WAKE_FAILED","effect":"message-not-sent"})),
        }
    } else {
        validate_identity(&record, args)?;
        record
    };
    if action == "agent.stop" && rpc_pane(&record).is_some() {
        let reply = pi_request(core, address, &record, json!({"action":"rpc-stop"}))?;
        return Ok(json!({"terminal":address,"pid":args["pid"],"session":args["session"],"action":action,"outcome":reply["outcome"],"key":reply["key"]}));
    }
    let params = match action {
        "agent.send" => {
            let deadline = deadline.unwrap_or_else(|| now_ms().saturating_add(55_000));
            ensure_send_time(deadline)?;
            if record["labels"]["herdr.rpc.headless"] == "true" {
                let message = headless_message_text(&record, args)?;
                headless_broker_message(core, address, &record, message, deadline)?;
                let label = pi_label(&record).expect("validated Pi identity");
                return Ok(json!({"terminal":address,"pid":label["pid"],"session":label["session"],"action":"agent.send","outcome":"submitted"}));
            }
            if let Some(label) = pi_label(&record).filter(|label| label["rpcOwner"].is_u64()) {
                return send_rpc_message(core, address, &record, args, &label, deadline);
            }
            ("machine.exec", send_params(address, &record, args, Some(deadline))?)
        }
        "agent.stop" => (
            "terminal.interrupt",
            json!({"terminal":address,"timeout":10}),
        ),
        _ => return Err(format!("Unknown agent action {action}")),
    };
    let observed = core
        .call_timeout(params.0, params.1, std::time::Duration::from_secs(20))
        .map_err(|e| format!("{action}: {e:#}"))?;
    let mut result =
        json!({"terminal":address,"pid":args["pid"],"session":args["session"],"action":action});
    match action {
        "agent.send" => {
            if observed["code"].as_i64() != Some(0) || observed["timed_out"] == true {
                return Err("Pi did not confirm follow-up submission. Inspect the agent before resending; the message may already have been submitted.".into());
            }
            let output = base64::engine::general_purpose::STANDARD
                .decode(observed["stdout"].as_str().unwrap_or_default())
                .map_err(|_| {
                    "Pi returned an invalid message confirmation; inspect before resending"
                })?;
            let confirmation: Value = serde_json::from_slice(&output)
                .map_err(|_| "Pi returned no message confirmation; inspect before resending")?;
            if confirmation["outcome"] != "submitted" {
                return Err(
                    "Pi did not confirm message submission; inspect before resending".into(),
                );
            }
            if let Some(label) = pi_label(&record) {
                result["pid"] = label["pid"].clone();
                result["session"] = label["session"].clone();
            }
            result["outcome"] = json!("submitted");
        }
        "agent.stop" => {
            for key in ["outcome", "key"] {
                result[key] = observed[key].clone();
            }
        }
        _ => unreachable!(),
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> Value {
        json!({"address":"remote/t1","state":"live","pid":1,"foreground":{"pid":7,"argv":["pi"]},"status":{"state":"working","app":"pi","msg":"Task"},"labels":{"herdr.pi":json!({"version":1,"pid":7,"session":"s1","startup":"started"}).to_string(),"private":"secret"}})
    }
    const MANAGED_RECOVERY_NODE: &str = "/fixture/managed/bin/node";
    #[test]
    fn handoff_liveness_requires_a_live_matching_pi_with_the_capability() {
        let mut pi = record();
        assert!(!supports_handoff_liveness(&pi));
        pi["labels"]["herdr.pi"] = json!({"version":1,"pid":7,"session":"s1","handoffLiveness":1}).to_string().into();
        assert!(supports_handoff_liveness(&pi));
        pi["foreground"]["pid"] = json!(8);
        assert!(!supports_handoff_liveness(&pi));
        pi["foreground"]["pid"] = json!(7);
        pi["state"] = json!("exited");
        assert!(!supports_handoff_liveness(&pi));
    }
    fn rpc_recovery_record(machine: &str) -> Value {
        let mut pi = record();
        pi["address"] = json!(format!("{machine}/t1"));
        pi["labels"]["herdr.pi"] = json!({"version":1,"pid":7,"session":"s1","rpcOwner":1,"node":"/fixture/untrusted/published-command"}).to_string().into();
        pi["labels"]["herdr.rpc"] = json!({"version":1,"pid":7,"owner":1,"session":"s1","socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string().into();
        pi
    }

    fn recovery_install_receipt(rpc: &Value, machine: &str) -> Option<Value> {
        if rpc["method"] != "machine.exec" || rpc["params"]["argv"][1] != "--input-type=commonjs" {
            return None;
        }
        assert_eq!(rpc["params"]["on"], machine);
        let receipt = json!({
            "state":"ready", "path":"/fixture/managed/extension", "revision":"a".repeat(64),
            "node":MANAGED_RECOVERY_NODE, "launchError":"No Pi CLI on PATH"
        });
        let output = format!("herdr-pi-install:{receipt}\n");
        Some(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(output)}))
    }

    #[test]
    fn handoff_stream_sends_input_then_reads_the_correlated_helper_result() {
        let response = json!({"outcome":"unknown", "stage":"startup", "reasonCode":"stalled", "seconds":10});
        let (core, received) = crate::hc::test_exec_stream(format!("{{\"type\":\"heartbeat\",\"stage\":\"waiting\"}}\n{response}\n").into_bytes());
        let input = br#"{"action":"pane-rpc","resultVersion":3}"#;
        let params = json!({"argv":["node", "request.mjs"],
                            "input":base64::engine::general_purpose::STANDARD.encode(input)});
        assert_eq!(handoff_stream(&core, &params).unwrap(), response);
        assert_eq!(received.recv().unwrap(), input);
    }

    #[test]
    fn handoff_stream_validates_final_results() {
        use std::time::Duration;
        for response in [json!({"error":"fixture"}), json!({"outcome":"switching","error":"fixture"}), json!({}), json!({"outcome":"unsupported"}), json!({"outcome":"refused"}), json!({"outcome":"refused","code":""}), json!({"outcome":"legacy-refused"})] {
            let (send, receive) = async_channel::unbounded();
            send.send_blocking(crate::hc::Stream::Data(format!("{response}\n").into_bytes())).unwrap();
            assert!(read_handoff_stream(&receive, Duration::from_secs(1), |_| {}).is_err(), "accepted {response}");
        }
        for response in [json!({"outcome":"switching"}), json!({"outcome":"refused","code":"unavailable"}), json!({"outcome":"failed"}), json!({"outcome":"unknown"}), json!({"outcome":"legacy-refused","reason":"fixture"})] {
            let (send, receive) = async_channel::unbounded();
            send.send_blocking(crate::hc::Stream::Data(format!("{response}\n").into_bytes())).unwrap();
            assert_eq!(read_handoff_stream(&receive, Duration::from_secs(1), |_| {}).unwrap(), response);
        }
    }

    #[test]
    fn handoff_stream_reads_queued_final_even_after_deadline() {
        use std::time::Duration;
        let (send, receive) = async_channel::unbounded();
        send.send_blocking(crate::hc::Stream::Data(b"{\"outcome\":".to_vec())).unwrap();
        send.send_blocking(crate::hc::Stream::Data(b"\"switching\"}\n".to_vec())).unwrap();
        assert_eq!(read_handoff_stream(&receive, Duration::ZERO, |_| {}).unwrap(), json!({"outcome":"switching"}));
    }

    #[test]
    fn handoff_stream_times_out_before_first_heartbeat_and_after_a_stage() {
        use std::time::Duration;
        let (send, receive) = async_channel::unbounded();
        let result = read_handoff_stream(&receive, Duration::from_millis(30), |_| {}).unwrap();
        assert_eq!(result, json!({"outcome":"unknown","stage":"helper","reasonCode":"helper-silent","seconds":10,"helperStage":"starting"}));
        send.send_blocking(crate::hc::Stream::Data(b"{\"type\":\"heartbeat\",\"stage\":\"sampling\"}\n".to_vec())).unwrap();
        let result = read_handoff_stream(&receive, Duration::from_millis(30), |_| {}).unwrap();
        assert_eq!(result, json!({"outcome":"unknown","stage":"helper","reasonCode":"helper-silent","seconds":10,"helperStage":"sampling"}));
    }

    #[test]
    fn handoff_stream_accepts_split_lines_and_many_heartbeats_without_total_deadline() {
        use std::time::Duration;
        let (send, receive) = async_channel::unbounded();
        let worker = std::thread::spawn(move || {
            for _ in 0..5 {
                send.send_blocking(crate::hc::Stream::Data(b"{\"type\":\"heartbeat\",\"stage\":".to_vec())).unwrap();
                send.send_blocking(crate::hc::Stream::Data(b"\"waiting\"}\n".to_vec())).unwrap();
                std::thread::sleep(Duration::from_millis(15));
            }
            send.send_blocking(crate::hc::Stream::Data(b"{\"outcome\":\"switching\"}\n".to_vec())).unwrap();
        });
        let result = read_handoff_stream(&receive, Duration::from_millis(50), |_| {}).unwrap();
        worker.join().unwrap();
        assert_eq!(result, json!({"outcome":"switching"}));
    }

    #[test]
    fn pane_handoff_uses_the_installed_helper_for_a_pinned_pi_route() {
        let machine = "pane-handoff-pinned-pi";
        let address = format!("{machine}/t1");
        let current = "/fixture/herdr-orchestration-revisions/current/request.mjs";
        let published = "/fixture/herdr-orchestration-revisions/published-203/request.mjs";
        let mut pi = record();
        pi["address"] = json!(address);
        pi["labels"]["herdr.pi"] = json!({
            "version":1,"pid":7,"session":"s1","inspect":1,"node":"/fixture/pi/bin/node",
            "request":published,"hc":"/fixture/pi/bin/hc","socket":"/fixture/pi.sock","token":"fixture"
        }).to_string().into();
        let reply = json!({"outcome":"legacy-refused","reason":"fixture legacy refusal"});
        let (send, received) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            assert_eq!(rpc["method"], "machine.exec");
            let args = &rpc["params"];
            assert_eq!(args["on"], machine);
            let output = if args["argv"][1] == "--input-type=commonjs" {
                format!("herdr-pi-install:{}\n", json!({
                    "state":"ready","path":"/fixture/extension","revision":"a".repeat(64),"request":current
                }))
            } else {
                send.send(args.clone()).unwrap();
                "{\"outcome\":\"legacy-refused\",\"reason\":\"fixture legacy refusal\"}\n".to_owned()
            };
            Ok(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(output)}))
        });
        let envelope = json!({"action":"pane-rpc","resultVersion":3,"attemptId":"fixture-attempt"});
        assert_eq!(pi_request(&core, &address, &pi, envelope.clone()).unwrap(), json!({"outcome":"refused","code":"unavailable"}));
        assert!(received.try_recv().is_err(), "never submit through the old helper while the App helper is unavailable");
        crate::pi_install::ensure(&core, Some(machine)).unwrap();
        assert_eq!(pi_request(&core, &address, &pi, envelope.clone()).unwrap(), reply);
        let sent = received.try_recv().unwrap();
        assert_eq!(sent["argv"], json!(["/fixture/pi/bin/node",current,"t1","7","s1","/fixture/pi/bin/hc"]));
        let input = base64::engine::general_purpose::STANDARD.decode(sent["input"].as_str().unwrap()).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&input).unwrap(), envelope);
        assert_eq!(sent["timeout"], 15, "legacy Pi keeps the old deadline");
        assert!(received.try_recv().is_err(), "submit once");

        let mut label = pi_label(&pi).unwrap();
        label["handoffLiveness"] = json!(1);
        pi["labels"]["herdr.pi"] = label.to_string().into();
        assert_eq!(pi_request(&core, &address, &pi, envelope.clone()).unwrap(), reply);
        let sent = received.try_recv().unwrap();
        assert_eq!(sent["timeout"], 600, "older cores have a 600-second exec ceiling");
        let input = base64::engine::general_purpose::STANDARD.decode(sent["input"].as_str().unwrap()).unwrap();
        let mut expected = envelope;
        expected["handoffLiveness"] = json!(1);
        assert_eq!(serde_json::from_slice::<Value>(&input).unwrap(), expected);
        assert!(received.try_recv().is_err(), "submit once for the capable Pi too");
    }

    #[test]
    fn force_rpc_tui_checks_current_identity_then_requires_one_same_machine_ack() {
        let machine = "force-tui-current";
        let address = format!("{machine}/t1");
        let terminal = rpc_recovery_record(machine);
        let route = rpc_pane(&terminal).unwrap();
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            if let Some(receipt) = recovery_install_receipt(rpc, machine) {
                return Ok(receipt);
            }
            calls.send(rpc.clone()).unwrap();
            match rpc["method"].as_str().unwrap() {
                "terminal.get" => Ok(terminal.clone()),
                "machine.exec" => Ok(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(b"{\"outcome\":\"switching\"}\n")})),
                _ => panic!("unexpected RPC"),
            }
        });
        crate::pi_install::ensure(&core, Some(machine)).unwrap();
        assert_eq!(force_rpc_tui(&core, &address, &route), Ok(()));
        let requests: Vec<_> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["method"], "terminal.get");
        assert_eq!(requests[0]["params"]["terminal"], address);
        assert_eq!(requests[1]["method"], "machine.exec");
        assert_eq!(requests[1]["params"]["on"], machine);
        let args = &requests[1]["params"]["argv"];
        assert_eq!(args[0], MANAGED_RECOVERY_NODE, "never execute a path supplied by the Pi label");
        assert_eq!(args[4], "/tmp/pi-rpc-preview-Abc123/e");
        let line = args[5].as_str().unwrap().strip_suffix('\n').unwrap();
        assert_eq!(serde_json::from_str::<Value>(line).unwrap(), json!({"op":"return-tui","owner":1,"session":"s1"}));
        let mut stale = route;
        stale["session"] = json!("stale");
        assert!(force_rpc_tui(&core, &address, &stale).unwrap_err().message().contains("changed"));
        assert_eq!(seen.try_iter().map(|rpc| rpc["method"].clone()).collect::<Vec<_>>(), ["terminal.get"]);
    }

    #[test]
    fn force_rpc_tui_without_a_runtime_verified_for_this_machine_sends_nothing() {
        let known = "force-tui-known";
        let unknown = "force-tui-unknown";
        let terminal = rpc_recovery_record(unknown);
        let route = rpc_pane(&terminal).unwrap();
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            if let Some(receipt) = recovery_install_receipt(rpc, known) {
                return Ok(receipt);
            }
            calls.send(rpc["method"].clone()).unwrap();
            Ok(terminal.clone())
        });
        crate::pi_install::ensure(&core, Some(known)).unwrap();
        assert!(force_rpc_tui(&core, &format!("{unknown}/t1"), &route).is_err());
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get"]);
    }

    #[test]
    fn force_rpc_tui_does_not_retry_or_accept_an_unknown_outcome() {
        let machine = "force-tui-no-retry";
        let address = format!("{machine}/t1");
        for (code, timed_out, stdout, can_retry) in [
            (2, false, "", true),
            (2, true, "", false),
            (0, true, "{\"outcome\":\"switching\"}\n", false),
            (0, false, "{\"outcome\":\"switching\"}", false),
            (0, false, "{\"outcome\":\"switching\"}\n{}\n", false),
            (0, false, "{\"outcome\":\"switching\",\"extra\":true}\n", false),
            (0, false, "{\"error\":\"The current Pi identity changed.\"}\n", true),
        ] {
            let terminal = rpc_recovery_record(machine);
            let route = rpc_pane(&terminal).unwrap();
            let (calls, seen) = std::sync::mpsc::channel();
            let core = crate::hc::test_rpc(move |rpc| {
                if let Some(receipt) = recovery_install_receipt(rpc, machine) {
                    return Ok(receipt);
                }
                if rpc["method"] == "terminal.get" { return Ok(terminal.clone()); }
                assert_eq!(rpc["method"], "machine.exec");
                calls.send(()).unwrap();
                Ok(json!({"code":code,"timed_out":timed_out,"stdout":base64::engine::general_purpose::STANDARD.encode(stdout)}))
            });
            crate::pi_install::ensure(&core, Some(machine)).unwrap();
            let error = force_rpc_tui(&core, &address, &route).unwrap_err();
            assert_eq!(error.can_retry(), can_retry, "unexpected delivery certainty for {code}/{timed_out}/{stdout}");
            assert_eq!(seen.try_iter().count(), 1);
        }
    }

    #[test]
    fn a_replacement_shell_retains_the_saved_session_without_exposing_a_pi_route() {
        let mut shell = record();
        shell["pid"] = json!(113);
        shell["foreground"] = Value::Null;
        shell["status"] = Value::Null;
        shell["argv"] = json!(["/bin/bash", "-li"]);
        shell["exit_fallback_started"] = json!({"previous_pid":7,"exit":{"code":null,"signal":9}});
        shell["labels"]["herdr.rpc.transition"] = json!("Waiting for Pi");
        shell["labels"]["herdr.space"] = json!("project");
        assert!(pi_label(&shell).is_none());
        assert!(!is_pi(&shell));
        project_exit_fallback(&mut shell);
        assert_eq!(shell["dormant_pi_session"], "s1");
        assert_eq!(shell["labels"]["herdr.space"], "project");
        assert!(shell["labels"].get("herdr.pi").is_none());
        assert!(shell["labels"].get("herdr.rpc.transition").is_none());
    }

    #[test]
    fn fallback_shell_retains_the_original_session_when_restarted_or_running_another_pi() {
        let mut shell = record();
        shell["pid"] = json!(113);
        shell["foreground"] = Value::Null;
        shell["status"] = Value::Null;
        shell["exit_fallback_started"] = json!({"previous_pid":7,"exit":{"code":0,"signal":null}});
        shell["labels"]["herdr.retained-pi"] = json!(json!({"version":1,"pid":7,"session":"s1"}).to_string());
        shell["labels"]["herdr.right-click"] = json!("program");
        shell["labels"]["herdr.rpc"] = json!(json!({"owner":7,"pid":9}).to_string());
        shell["labels"]["herdr.stereo.bridge"] = json!(json!({"v":1,"pid":7}).to_string());

        // Reconnecting gets the raw Core record again, with another shell PID.
        let mut restarted = shell.clone();
        restarted["pid"] = json!(114);
        restarted["foreground"] = json!({"pid":7});
        assert!(validate_identity(&restarted, &json!({"pid":7,"session":"s1"})).is_err());
        project_exit_fallback(&mut restarted);
        assert_eq!(restarted["dormant_pi_session"], "s1");
        assert_eq!(restarted["dormant_pi_pid"], 7);
        assert!(restarted["labels"].get("herdr.pi").is_none());
        assert!(restarted["labels"].get("herdr.rpc").is_none());
        assert!(restarted["labels"].get("herdr.stereo.bridge").is_none());
        assert_eq!(restarted["labels"]["herdr.right-click"], "program");

        shell["foreground"] = json!({"pid":8,"argv":["pi"]});
        shell["status"] = json!({"app":"pi","state":"idle"});
        shell["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":8,"session":"s2","startup":"started"}).to_string());
        shell["labels"]["herdr.stereo.bridge"] = json!(json!({"v":1,"pid":8}).to_string());
        let next = json!({"pid":8,"session":"s2"});
        assert!(validate_identity(&shell, &next).is_ok());
        project_exit_fallback(&mut shell);
        assert_eq!(shell["dormant_pi_session"], "s1");
        assert_eq!(shell["dormant_pi_pid"], 7);
        assert!(shell["labels"].get("herdr.rpc").is_none());
        assert!(shell["labels"].get("herdr.stereo.bridge").is_some());
        assert!(is_pi(&shell));
        assert!(validate_identity(&shell, &next).is_ok());
        assert_eq!(summary("t1", &shell, None)["session"], "s2");
    }

    #[test]
    fn a_recovery_without_an_exit_fallback_still_owns_its_session() {
        let mut waking = record();
        waking["pid"] = json!(7);
        waking["state"] = json!("asleep");
        waking["labels"]["herdr.retained-pi"] = json!(json!({"version":1,"pid":7,"session":"s1"}).to_string());
        assert!(validate_sleeping_identity(&waking, &json!({"pid":7,"session":"s1"})).is_ok());
        project_exit_fallback(&mut waking);
        assert!(waking.get("dormant_pi_session").is_none());
    }

    #[test]
    fn rename_refuses_stale_sleeping_and_invalid_targets() {
        let target = record();
        let args = json!({"pid":7,"session":"s1","name":"  Café 漢字 🎉  "});
        assert_eq!(rename_name(&target, &args).unwrap(), "Café 漢字 🎉");
        for (field, invalid) in [
            ("pid", json!(1)),
            ("session", json!("s2")),
            ("name", json!("")),
            ("name", json!("a\nb")),
            ("name", json!("a\u{001b}[0mb")),
            ("name", json!("😀".repeat(129))),
        ] {
            let mut request = args.clone();
            request[field] = invalid;
            assert!(rename_name(&target, &request).is_err(), "{field}");
        }
        for state in ["asleep", "waking", "finished"] {
            let mut inactive = target.clone();
            inactive["state"] = json!(state);
            assert!(rename_name(&inactive, &args).is_err(), "{state}");
        }
    }

    #[test]
    fn only_a_finished_root_pi_is_kept_for_its_exit() {
        let mut r = record();
        r["pid"] = json!(7);
        r["reason"] = json!("exited");
        r["exit_code"] = json!(23);
        assert!(kept_exit(&r).is_none(), "a live shell can have an exit reason");
        r["state"] = json!("finished");
        assert_eq!(kept_exit(&r).as_deref(), Some("Pi exited with code 23"));
        r["reason"] = json!("signaled");
        r["signal"] = json!(9);
        assert_eq!(kept_exit(&r).as_deref(), Some("Pi stopped by signal 9"));
        r["reason"] = json!("killed");
        assert!(kept_exit(&r).is_none(), "an explicit kill still closes");
        r["reason"] = json!("exited");
        r["labels"]["herdr.helper-owner"] = json!("owner");
        assert!(kept_exit(&r).is_none(), "helpers still close");
        r["labels"]["herdr.helper-owner"] = Value::Null;
        r["pid"] = json!(1);
        assert!(kept_exit(&r).is_none(), "Pi was not the pane's own program");
    }

    #[test]
    fn exit_metadata_requires_the_core_to_confirm_how_the_terminal_ended() {
        let mut r = record();
        r["labels"][CLOSED_BY] = json!("user");
        r["labels"][CLOSED_AT] = json!("1234");
        assert!(summary("remote/t1", &r, None).get("exit").is_none());

        r["state"] = json!("finished");
        r["reason"] = json!("killed");
        assert_eq!(summary("remote/t1", &r, None)["exit"], json!({"kind":"user","at":1234}));
        r["labels"][CLOSED_BY] = json!("agent:parent-session");
        r["labels"][CLOSED_BY_TERMINAL] = json!("remote/t2");
        assert_eq!(summary("remote/t1", &r, None)["exit"], json!({
            "kind":"agent","at":1234,"session":"parent-session","terminal":"remote/t2",
        }));

        r["reason"] = json!("exited");
        r["exit_code"] = json!(0);
        assert_eq!(summary("remote/t1", &r, None)["exit"], json!({"kind":"code","code":0}));
        r["signal"] = json!(9);
        assert_eq!(summary("remote/t1", &r, None)["exit"], json!({"kind":"signal","signal":9}));
        r["reason"] = json!("killed");
        r["labels"][CLOSED_BY] = Value::Null;
        assert!(summary("remote/t1", &r, None).get("exit").is_none());
    }

    #[test]
    fn remove_confirms_finished_pi_with_or_without_its_tab() {
        let mut finished = record();
        finished["state"] = json!("finished");
        finished["reason"] = json!("exited");
        finished["exit_code"] = json!(0);
        let core = crate::hc::test_rpc(move |rpc| {
            assert_eq!(rpc["method"], "terminal.get", "a finished Pi must not be killed or relabelled");
            assert_eq!(rpc["params"]["terminal"], "remote/t1");
            Ok(finished.clone())
        });
        let dedicated = json!({"tab":"tb1","dedicated":true});
        let remove = |args: &Value, placement: Option<&Value>| {
            request(&core, "agent.remove", args, placement, None, ClosedBy::User, &Value::Null)
        };
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        for placement in [Some(&dedicated), None] {
            let result = remove(&identity, placement).unwrap();
            assert_eq!(result, json!({
                "terminal":"remote/t1","pid":7,"session":"s1","action":"agent.remove",
                "outcome":"removed","exit":{"kind":"code","code":0}
            }));
            assert_eq!(
                removal_tab(placement, placement, placement.is_some()).unwrap().as_deref(),
                placement.map(|_| "tb1")
            );
            for stale in [json!({"terminal":"remote/t1","pid":8,"session":"s1"}), json!({"terminal":"remote/t1","pid":7,"session":"s2"})] {
                assert!(remove(&stale, placement).is_err());
            }
        }
        let split = json!({"tab":"tb1","dedicated":false});
        assert!(remove(&identity, Some(&split)).is_err());
        assert!(removal_tab(Some(&dedicated), None, false).is_err(), "never close a newly placed tab");
    }

    #[test]
    fn remove_ends_an_unplaced_live_or_asleep_pi_without_closing_a_tab() {
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        for state in ["live", "asleep"] {
            let mut pi = record();
            pi["state"] = json!(state);
            let (calls, seen) = std::sync::mpsc::channel();
            let core = crate::hc::test_rpc(move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send((method.to_owned(), rpc["params"]["terminal"].clone())).unwrap();
                match method {
                    "terminal.get" => Ok(pi.clone()),
                    "terminal.label" => Ok(Value::Null),
                    "terminal.kill" => Ok(json!({"state":"finished","reason":"killed"})),
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            });
            let split = json!({"tab":"shared","dedicated":false});
            assert!(request(&core, "agent.remove", &identity, Some(&split), None, ClosedBy::User, &Value::Null).is_err());
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), [("terminal.get".into(), json!("remote/t1"))]);
            let result = request(&core, "agent.remove", &identity, None, None, ClosedBy::User, &Value::Null).unwrap();
            assert_eq!(result["outcome"], "removed");
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), [
                ("terminal.get".into(), json!("remote/t1")),
                ("terminal.label".into(), json!("remote/t1")),
                ("terminal.kill".into(), json!("remote/t1")),
            ]);
            assert_eq!(removal_tab(None, None, false).unwrap(), None);
        }
    }

    #[test]
    fn a_kept_then_parked_agent_can_be_removed_without_closing_other_tabs() {
        use crate::model::{Model, Tab};

        let mut model = Model::default();
        model.add_space("sp1", "work", "/work", Tab::new("owner", "owner", "owner-pane", "remote/t2"));
        model.add_tab("sp1", Tab::new("helper", "helper", "helper-pane", "remote/t1"));
        assert_eq!(placement(&model, "remote/t1").unwrap()["dedicated"], true);

        model.remove_pane("helper-pane");
        assert!(placement(&model, "remote/t1").is_none());
        let owner = placement(&model, "remote/t2").unwrap();
        let core = crate::hc::test_rpc(|rpc| match rpc["method"].as_str().unwrap() {
            "terminal.get" => Ok(record()),
            "terminal.label" => Ok(Value::Null),
            "terminal.kill" => {
                assert_eq!(rpc["params"]["terminal"], "remote/t1");
                Ok(json!({"state":"finished","reason":"killed"}))
            }
            _ => Err(json!({"message":"unexpected RPC"})),
        });
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let place = placement(&model, "remote/t1");
        let result = request(&core, "agent.remove", &identity, place.as_ref(), None, ClosedBy::User, &Value::Null).unwrap();
        assert_eq!(result["outcome"], "removed");
        assert_eq!(removal_tab(place.as_ref(), place.as_ref(), false).unwrap(), None);
        assert_eq!(placement(&model, "remote/t2"), Some(owner));
    }

    #[test]
    fn parked_removal_checks_identity_and_placement_before_killing() {
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        for state in ["live", "asleep", "finished"] {
            let mut pi = record();
            pi["state"] = json!(state);
            let (calls, seen) = std::sync::mpsc::channel();
            let core = crate::hc::test_rpc(move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                match method {
                    "terminal.get" => Ok(pi.clone()),
                    "terminal.label" => Ok(Value::Null),
                    "terminal.kill" => Ok(json!({"state":"finished","reason":"killed"})),
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            });
            let mut stale = identity.clone();
            stale["session"] = json!("other");
            assert!(remove_parked(&core, &stale, ClosedBy::User, || panic!("stale identity")).is_err());
            assert!(remove_parked(&core, &identity, ClosedBy::User, || Err("placed".into())).is_err());
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.get"]);
            assert_eq!(remove_parked(&core, &identity, ClosedBy::User, || Ok(())).unwrap()["outcome"], "removed");
            let expected = if state == "finished" { vec!["terminal.get"] } else { vec!["terminal.get", "terminal.label", "terminal.kill"] };
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn parked_removal_never_kills_a_shell_or_retries_an_unknown_kill() {
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let mut shell = record();
        shell["foreground"] = json!({"pid":1,"argv":["bash"]});
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            calls.send(rpc["method"].as_str().unwrap().to_owned()).unwrap();
            Ok(shell.clone())
        });
        assert!(remove_parked(&core, &identity, ClosedBy::User, || panic!("not a live Pi")).is_err());
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get"]);

        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(record()),
                "terminal.label" => Ok(Value::Null),
                "terminal.kill" => Err(json!({"message":"result unavailable"})),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        assert!(remove_parked(&core, &identity, ClosedBy::User, || Ok(())).is_err());
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.label", "terminal.kill"]);
    }
    #[test]
    fn a_force_killed_pi_left_in_its_shell_is_exited_whatever_its_last_report_said() {
        // The Pi (pid 7) died; the shell (pid 1) is back in the foreground, and the status is the Pi's last.
        let mut shell = record();
        shell["foreground"] = json!({"pid":1,"argv":["bash"]});
        assert_eq!(shell["status"]["state"], "working");
        assert_eq!(summary("remote/t1", &shell, None)["exited"], true);
        // While the Pi holds the foreground it is not exited.
        assert_eq!(summary("remote/t1", &record(), None)["exited"], false);
    }

    #[test]
    fn remove_ends_a_live_terminal_whose_pi_exited_for_the_ended_identity_only() {
        let mut shell = record();
        shell["foreground"] = json!({"pid":1,"argv":["bash"]});
        shell["status"] = Value::Null;
        assert!(left_to_shell(&shell));
        assert!(!left_to_shell(&record()), "a running Pi still needs its current identity");
        let dedicated = json!({"tab":"tb1","dedicated":true});
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(shell.clone()),
                "terminal.label" => Ok(Value::Null),
                "terminal.kill" => Ok(json!({"state":"finished","reason":"killed"})),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        let remove = |args: Value| request(&core, "agent.remove", &args, Some(&dedicated), None, ClosedBy::User, &Value::Null);
        for stale in [json!({"terminal":"remote/t1","pid":8,"session":"s1"}), json!({"terminal":"remote/t1","pid":7,"session":"s2"})] {
            assert!(remove(stale).is_err());
        }
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.get"], "a stale identity must not kill");
        let result = remove(json!({"terminal":"remote/t1","pid":7,"session":"s1"})).unwrap();
        assert_eq!(result["outcome"], "removed");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.label", "terminal.kill"]);
    }

    #[test]
    fn remove_does_not_confirm_or_repeat_an_unconfirmed_kill() {
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let dedicated = json!({"tab":"tb1","dedicated":true});
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(record()),
                "terminal.label" => Ok(Value::Null),
                "terminal.kill" => Err(json!({"message":"result unavailable"})),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        assert!(request(&core, "agent.remove", &identity, Some(&dedicated), None, ClosedBy::User, &Value::Null).is_err());
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.label", "terminal.kill"]);
    }

    fn paneless_record(state: &str) -> Value {
        let mut value = json!({
            "address":"remote/t1",
            "state":state,
            "pid":if state == "finished" { json!(7) } else { Value::Null },
            "keep":true,
            "hold":true,
            "restartable":state != "finished",
            "reason":if state == "finished" { json!("exited") } else { json!("exited_early") },
            "exit_code":if state == "finished" { json!(0) } else { Value::Null },
            "labels":{
                "herdr.helper-paneless":"true",
                "herdr.helper-owner":json!({"terminal":"remote/t2","session":"owner-s"}).to_string(),
                "herdr.relation":"subagent",
                "herdr.pi":json!({"version":1,"pid":7,"session":"s1","helperSession":"s1","startup":"started"}).to_string()
            }
        });
        if state != "finished" {
            value["recovery"] = json!({
                "command":["node","pi.js","--session","s1.jsonl"],
                "folder":"/missing/worktree",
                "env":{},
                "revision":7,
                "state":"failed",
                "attempts":3,
                "last_attempt_ms":1_000_000u64,
                "next_attempt_ms":1_060_000u64,
                "stable_since_ms":null,
                "error":{"kind":"folder_missing","message":"the folder does not exist","exit_code":null,"signal":null,"ms":1_000_000u64}
            });
            value["recover"] = json!(["node","pi.js","--session","s1.jsonl"]);
        } else {
            value["recovery"] = Value::Null;
        }
        value
    }

    fn owner_by<'a>(terminal: &'a str, session: &'a str) -> ClosedBy<'a> {
        ClosedBy::Agent { terminal, session }
    }

    #[test]
    fn an_owner_retires_a_finished_paneless_helper_and_confirms_ownership_and_recovery_are_gone() {
        let record = paneless_record("finished");
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":0,"value":null})));
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc({
            let record = record.clone();
            let doc = doc.clone();
            move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                match method {
                    "terminal.get" => Ok(record.clone()),
                    "doc.get" => Ok(doc.lock().unwrap().clone()),
                    "doc.set" => {
                        let mut current = doc.lock().unwrap();
                        assert_eq!(rpc["params"]["version"], current["version"]);
                        assert_eq!(rpc["params"]["value"]["owner"], Value::Null);
                        assert_eq!(rpc["params"]["value"]["relation"], Value::Null);
                        assert_eq!(rpc["params"]["value"]["targetSession"], "s1");
                        let version = current["version"].as_u64().unwrap() + 1;
                        *current = json!({"version":version,"value":rpc["params"]["value"]});
                        Ok(json!({"version":version}))
                    }
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            }
        });
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let by = owner_by("remote/t2", "owner-s");
        let result = request(&core, "agent.remove", &identity, None, None, by, &Value::Null).unwrap();
        assert_eq!(result["outcome"], "removed");
        assert_eq!(result["retirement"], json!({
            "confirmed":true,"ownership":null,"scheduledRecovery":false,"state":"finished"
        }));
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            ["terminal.get","doc.get","doc.set","doc.get","terminal.get","doc.get"]
        );
        assert_eq!(doc.lock().unwrap()["value"]["owner"], Value::Null);

        // A repeated request is idempotent once the explicit release is recorded.
        let again = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2","owner-s"), &Value::Null).unwrap();
        assert_eq!(again["retirement"]["confirmed"], true);
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            ["terminal.get","doc.get","terminal.get","doc.get"]
        );
    }

    #[test]
    fn paneless_retirement_requires_the_exact_recorded_owner_terminal_and_session() {
        let record = paneless_record("finished");
        let stored = json!({
            "version":2,"targetSession":"s1","owner":{"terminal":"remote/t2","session":"owner-s"},
            "relation":"subagent","launchRelation":"subagent","active":"remote/t1",
            "ownerRevision":4,"pending":null,"arrival":null
        });
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":22,"value":stored})));
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc({
            let record = record.clone();
            let doc = doc.clone();
            move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                match method {
                    "terminal.get" => Ok(record.clone()),
                    "doc.get" => Ok(doc.lock().unwrap().clone()),
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            }
        });
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        for (terminal, session) in [("remote/t3", "owner-s"), ("remote/t2", "other-s")] {
            let error = request(&core, "agent.remove", &identity, None, None, owner_by(terminal, session), &Value::Null).unwrap_err();
            assert!(error.contains("Only the recorded owner"), "{error}");
        }
        assert!(request(&core, "agent.remove", &identity, None, None, ClosedBy::User, &Value::Null).is_ok());
        assert_eq!(
            seen.try_iter().collect::<Vec<_>>(),
            ["terminal.get","doc.get","terminal.get","doc.get","terminal.get"]
        );
        assert_eq!(doc.lock().unwrap()["value"]["owner"]["terminal"], "remote/t2");
    }

    #[test]
    fn a_live_paneless_recovery_record_is_refused_without_killing_or_clearing_it() {
        let record = paneless_record("live");
        let stored = json!({
            "version":2,"targetSession":"s1","owner":{"terminal":"remote/t2","session":"owner-s"},
            "relation":"subagent","launchRelation":"subagent","active":"remote/t1",
            "ownerRevision":4,"pending":null,"arrival":null
        });
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":22,"value":stored})));
        let (calls, seen) = std::sync::mpsc::channel();
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let make_core = |record: Value| {
            let doc = doc.clone();
            let calls = calls.clone();
            crate::hc::test_rpc(move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                match method {
                    "terminal.get" => Ok(record.clone()),
                    "doc.get" => Ok(doc.lock().unwrap().clone()),
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            })
        };
        for record in [record.clone(), {
            let mut recovered = record.clone();
            recovered["recovery"]["state"] = json!("running");
            recovered["recovery"]["attempts"] = json!(0);
            recovered
        }] {
            let core = make_core(record);
            let error = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2", "owner-s"), &Value::Null).unwrap_err();
            assert!(error.contains("Cannot safely retire saved paneless helper"), "{error}");
        }
        let called: Vec<_> = seen.try_iter().collect();
        assert_eq!(called, ["terminal.get","doc.get","terminal.get","doc.get"]);
        assert!(called.iter().all(|method| !matches!(method.as_str(), "terminal.kill" | "terminal.label" | "terminal.keep" | "doc.set")));
        assert_eq!(doc.lock().unwrap()["value"]["owner"]["session"], "owner-s");

        // Recovery raced into a live process with a new PID while the retained
        // label still names the old PID: left_to_shell must not authorize a kill.
        let mut recovered = paneless_record("live");
        recovered["pid"] = json!(99);
        recovered["foreground"] = json!({"pid":99,"name":"node"});
        recovered["reason"] = Value::Null;
        recovered["recovery"]["state"] = json!("running");
        assert!(left_to_shell(&recovered));
        let core = make_core(recovered);
        let error = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2", "owner-s"), &Value::Null).unwrap_err();
        assert!(error.contains("live paneless helper"), "{error}");
        let called: Vec<_> = seen.try_iter().collect();
        assert_eq!(called, ["terminal.get","doc.get"]);
        assert!(called.iter().all(|method| !matches!(method.as_str(), "terminal.kill" | "terminal.label" | "terminal.keep" | "doc.set")));

        // Wrong owner or stale identity fails before any mutation too.
        let core = make_core(record.clone());
        let error = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t3", "owner-s"), &Value::Null).unwrap_err();
        assert!(error.contains("Only the recorded owner"), "{error}");
        let stale = json!({"terminal":"remote/t1","pid":7,"session":"other"});
        let error = request(&core, "agent.remove", &stale, None, None, owner_by("remote/t2", "owner-s"), &Value::Null).unwrap_err();
        assert!(error.contains("PID or session changed"), "{error}");
        let called: Vec<_> = seen.try_iter().collect();
        assert_eq!(called, ["terminal.get","doc.get","terminal.get"]);
        assert!(called.iter().all(|method| !matches!(method.as_str(), "terminal.kill" | "terminal.label" | "terminal.keep" | "doc.set")));
    }

    #[test]
    fn paneless_retirement_refuses_remaining_recovery_or_changed_ownership() {
        let mut record = paneless_record("finished");
        record["recovery"] = json!({"revision":7,"state":"failed"});
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":2,"value":{
            "version":1,"targetSession":"s1","owner":{"terminal":"remote/t2","session":"owner-s"}
        }})));
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc({
            let record = record.clone();
            let doc = doc.clone();
            move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                match method {
                    "terminal.get" => Ok(record.clone()),
                    "doc.get" => Ok(doc.lock().unwrap().clone()),
                    _ => Err(json!({"message":"unexpected RPC"})),
                }
            }
        });
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let error = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2","owner-s"), &Value::Null).unwrap_err();
        assert!(error.contains("still has a Core recovery record"), "{error}");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get"]);

        // A lost ownership CAS is never reported as retirement.
        let record = paneless_record("finished");
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":0,"value":null})));
        let core = crate::hc::test_rpc({
            let record = record.clone();
            let doc = doc.clone();
            move |rpc| match rpc["method"].as_str().unwrap() {
                "terminal.get" => Ok(record.clone()),
                "doc.get" => Ok(doc.lock().unwrap().clone()),
                "doc.set" => Err(json!({"message":"changed", "data":{"kind":"conflict"}})),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        let error = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2","owner-s"), &Value::Null).unwrap_err();
        assert!(error.contains("Ownership release was not confirmed"), "{error}");
    }

    #[test]
    fn retiring_a_v2_helper_preserves_its_lineage_and_revision() {
        let mut record = paneless_record("finished");
        record["labels"]["herdr.helper-root"] = json!(
            json!({"root":"remote/t1","session":"s1","operationId":"arrival-1"}).to_string()
        );
        let stored = json!({
            "version":2,"targetSession":"s1","owner":{"terminal":"remote/t2","session":"owner-s"},
            "relation":"subagent","launchRelation":"subagent","active":"remote/t1",
            "ownerRevision":4,"pending":null,
            "arrival":{"terminal":"remote/t1","operationId":"arrival-1","tokenHash":"a".repeat(64)}
        });
        let doc = std::sync::Arc::new(std::sync::Mutex::new(json!({"version":22,"value":stored})));
        let core = crate::hc::test_rpc({
            let record = record.clone();
            let doc = doc.clone();
            move |rpc| match rpc["method"].as_str().unwrap() {
                "terminal.get" => Ok(record.clone()),
                "doc.get" => Ok(doc.lock().unwrap().clone()),
                "doc.set" => {
                    assert_eq!(rpc["params"]["version"], 22);
                    let value = &rpc["params"]["value"];
                    assert_eq!(value["version"], 2);
                    assert_eq!(value["owner"], Value::Null);
                    assert_eq!(value["relation"], Value::Null);
                    assert_eq!(value["ownerRevision"], 5);
                    assert_eq!(value["active"], "remote/t1");
                    assert_eq!(value["arrival"]["operationId"], "arrival-1");
                    assert_eq!(value["launchRelation"], "subagent");
                    *doc.lock().unwrap() = json!({"version":23,"value":value});
                    Ok(json!({"version":23}))
                }
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        let identity = json!({"terminal":"remote/t1","pid":7,"session":"s1"});
        let result = request(&core, "agent.remove", &identity, None, None, owner_by("remote/t2","owner-s"), &Value::Null).unwrap();
        assert_eq!(result["retirement"]["confirmed"], true);
        assert_eq!(doc.lock().unwrap()["value"]["ownerRevision"], 5);
    }

    #[test]
    fn retirement_confirmation_refuses_remaining_owner_or_recovery() {
        let mut record = paneless_record("finished");
        let doc = json!({"version":2,"value":{
            "version":1,"targetSession":"s1","owner":{"terminal":"remote/t2","session":"owner-s"}
        }});
        let core = crate::hc::test_rpc({
            let record = record.clone();
            move |rpc| match rpc["method"].as_str().unwrap() {
                "terminal.get" => Ok(record.clone()),
                "doc.get" => Ok(doc.clone()),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        assert!(retirement_confirmation(&core, "remote/t1").unwrap_err().contains("still has a recorded owner"));
        record["state"] = json!("live");
        let core = crate::hc::test_rpc({
            let record = record.clone();
            move |rpc| match rpc["method"].as_str().unwrap() {
                "terminal.get" => Ok(record.clone()),
                _ => Err(json!({"message":"unexpected RPC"})),
            }
        });
        assert!(retirement_confirmation(&core, "remote/t1").unwrap_err().contains("not a finished"));
    }

    #[test]
    fn removal_requires_a_dedicated_tab_and_preserves_split_panes() {
        let expected = json!({"tab":"tb1","dedicated":true});
        assert_eq!(
            removal_tab(Some(&expected), Some(&expected), true).unwrap(),
            Some("tb1".into())
        );
        assert_eq!(removal_tab(None, Some(&expected), false).unwrap(), None);
        assert!(removal_tab(None, Some(&expected), true).is_err());
        assert!(removal_tab(
            Some(&json!({"tab":"tb2","dedicated":true})),
            Some(&expected),
            true
        )
        .is_err());
        assert!(removal_tab(
            Some(&json!({"tab":"tb1","dedicated":false})),
            Some(&expected),
            true
        )
        .is_err());
        let mut model = crate::model::Model::default();
        model.add_space(
            "sp1",
            "Tasks",
            "/repo",
            crate::model::Tab::new("tb1", "Task", "p1", "t1"),
        );
        assert!(require_dedicated(placement(&model, "t1").as_ref()).is_ok());
        model.split("p1", crate::layout::Axis::Row, "p2", "t2");
        assert!(require_dedicated(placement(&model, "t1").as_ref()).is_err());
        assert!(require_dedicated(placement(&model, "missing").as_ref()).is_err());
        assert_eq!(model.tab("tb1").unwrap().root.panes().len(), 2);
    }


    #[test]
    fn history_validates_query_and_paging_without_identity_arguments() {
        assert_eq!(history_envelope(&json!({"terminal":"t1"})).unwrap(), json!({"action":"history"}));
        let args = json!({"query":"fixture", "before":12, "limit":3, "caseSensitive":true});
        let mut expected = args.clone();
        expected["action"] = json!("history");
        assert_eq!(history_envelope(&args).unwrap(), expected);
        for args in [json!({"query":"x".repeat(201)}), json!({"query":null}), json!({"before":-1}), json!({"before":1.5}), json!({"limit":0}), json!({"limit":51}), json!({"caseSensitive":"true"})] {
            assert!(history_envelope(&args).is_err());
        }
    }

    #[test]
    fn display_names_cannot_select_an_unintended_agent() {
        assert_eq!(screen_mode(&json!({})).unwrap(), None);
        assert_eq!(screen_mode(&json!({"screen":true})).unwrap(), Some(true));
        assert_eq!(screen_mode(&json!({"screen":false})).unwrap(), Some(false));
        assert!(screen_mode(&json!({"screen":"false"})).is_err());
        for address in ["t7", "remote/t1a", "laptop-wsl/t16h"] {
            assert!(exact_address(address));
        }
        for address in [
            "Task",
            "",
            "/t7",
            "remote/Task",
            "remote/nested/t7",
            "t7 name",
        ] {
            assert!(!exact_address(address));
        }
    }

    #[test]
    fn identity_rejects_stale_nested_and_replaced_processes() {
        let mut r = record();
        let args = json!({"pid":7,"session":"s1"});
        assert!(validate_identity(&r, &args).is_ok());
        let mut root = r.clone();
        root["pid"] = json!(7);
        root["foreground"] = Value::Null;
        assert!(
            current_pi(&root),
            "terminal root PID is authoritative before foreground sampling"
        );
        assert_eq!(summary("remote/t1", &root, None)["pid"], 7);
        root["foreground"] = json!({"pid":8});
        assert!(
            validate_identity(&root, &args).is_ok(),
            "a child tool does not replace the root Pi"
        );
        assert!(validate_identity(&r, &json!({"pid":7,"session":"other"})).is_err());
        r["foreground"]["pid"] = json!(8);
        assert!(!current_pi(&r));
        assert!(validate_identity(&r, &args).is_err());
        assert_eq!(summary("remote/t1", &r, None)["session"], Value::Null);
    }
    #[test]
    fn summaries_never_expose_routing_labels() {
        let mut failed = record();
        failed["labels"]["herdr.pi"] = json!(
            json!({"version":1,"pid":7,"session":"s1","startup":"failed","error":"model quota"})
                .to_string()
        );
        let failure = summary("remote/t1", &failed, None);
        assert_eq!(failure["startupError"], "model quota");
        assert!(
            failure.get("error").is_none(),
            "top-level error is reserved for command failure"
        );
        let result = summary(
            "remote/t1",
            &record(),
            Some(&json!({"space":"remote/sp1","tab":"remote/tb1","name":"Task"})),
        );
        assert_eq!(result["startup"], "started");
        assert_eq!(result["tab"], "remote/tb1");
        assert!(!result.to_string().contains("private"));
        assert!(!result.to_string().contains("secret"));
    }
    #[test]
    fn launch_shells_are_pending_until_a_pi_identity_was_observed() {
        for argv in [
            json!(["/bin/bash", "-lic", "pi --model provider/model"]),
            json!(["pwsh", "-NoExit", "-Command", "pi --model provider/model"]),
            json!(["bash"]),
        ] {
            let r = json!({"state":"live","pid":1,"foreground":{"pid":1,"argv":argv},"status":null,"labels":{}});
            let agent = summary("t1", &r, None);
            assert_eq!(agent["exited"], false);
            assert_eq!(agent["startup"], Value::Null);
            assert_eq!(agent["identityCurrent"], false);
        }
        for r in [
            json!({}),
            json!({"state":"live","pid":1,"foreground":null,"labels":{}}),
        ] {
            assert_eq!(summary("t1", &r, None)["exited"], false);
        }
        assert_eq!(
            summary("t1", &json!({"state":"finished"}), None)["exited"],
            true
        );
    }

    #[test]
    fn shell_recovery_after_a_failed_pi_preserves_the_observed_failure() {
        let mut r = record();
        r["status"] = Value::Null;
        r["foreground"] = json!({"pid":1,"argv":["pwsh","-NoExit","-Command","pi"]});
        r["labels"]["herdr.pi"] = json!({"version":1,"pid":7,"session":"s1","startup":"failed"})
            .to_string()
            .into();
        let agent = summary("remote/t1", &r, None);
        assert_eq!(agent["exited"], true);
        assert_eq!(agent["startup"], "failed");
        assert_eq!(agent["session"], Value::Null);
    }

    #[test]
    fn send_uses_identity_checked_pi_ipc_for_done_and_working_agents() {
        let mut r = record();
        r["labels"]["herdr.pi"] = json!({"version":1,"pid":7,"session":"s1","startup":"started","socket":"private-pipe","token":"private-token","node":"/node","request":"/request.mjs","hc":"/hc"}).to_string().into();
        let args = json!({"pid":7,"session":"s1","message":"follow-up"});
        for status in ["idle", "working", "done", "error"] {
            r["status"]["state"] = status.into();
            let params = send_params("remote/t1", &r, &args, None).unwrap();
            assert_eq!(params["on"], "remote");
            assert_eq!(
                params["argv"],
                json!(["/node", "/request.mjs", "t1", "7", "s1", "/hc"])
            );
            let input = base64::engine::general_purpose::STANDARD
                .decode(params["input"].as_str().unwrap())
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&input).unwrap(),
                json!({"message":"follow-up"})
            );
            assert!(params.get("text").is_none());
            assert!(!params.to_string().contains("private-token"));
        }
        r["status"]["state"] = "blocked".into();
        assert!(send_params("remote/t1", &r, &args, None).is_ok());
        r["status"]["state"] = "done".into();
        r["labels"]["herdr.pi"] = json!({"version":1,"pid":7,"session":"s1","startup":"started"})
            .to_string()
            .into();
        assert!(send_params("remote/t1", &r, &args, None).is_err());
    }
    fn send_record(rpc: bool, supported: bool) -> Value {
        let mut target = record();
        let mut label = json!({
            "version":1,"pid":7,"session":"s1","startup":"started",
            "socket":"private-pipe","token":"private-token","node":"/node","request":"/request.mjs","hc":"/hc",
        });
        if rpc {
            target["foreground"] = json!({"pid":1});
            target["labels"]["herdr.rpc"] = json!({
                "version":1,"owner":1,"pid":7,"session":"s1","socket":"/tmp/pi-rpc-preview-aBc012/s",
            }).to_string().into();
            label["rpcOwner"] = json!(1);
            if supported { label["rpcSend"] = json!(1); }
        }
        target["labels"]["herdr.pi"] = label.to_string().into();
        target
    }

    fn send_fixture(core: &Core, deadline: u64, pid: u64) -> Result<Value, String> {
        request(core, "agent.send", &json!({
            "terminal":"remote/t1","pid":pid,"session":"s1","message":"  /literal\ntext 🎉",
        }), None, Some(deadline), ClosedBy::User, &Value::Null)
    }

    #[test]
    fn send_routes_working_pi_and_confirms_only_after_submission() {
        let deadline = now_ms() + 55_000;
        for pane_is_rpc in [true, false] {
            for outcome in ["submitted", "queued"] {
                let target = send_record(pane_is_rpc, true);
                let (calls, seen) = std::sync::mpsc::channel();
                let core = crate::hc::test_rpc(move |rpc| {
                    let method = rpc["method"].as_str().unwrap();
                    calls.send(method.to_owned()).unwrap();
                    match method {
                        "terminal.get" => Ok(target.clone()),
                        "machine.exec" => {
                            let params = &rpc["params"];
                            assert_eq!(params["on"], "remote");
                            assert_eq!(params["argv"], json!(["/node", "/request.mjs", "t1", "7", "s1", "/hc"]));
                            let codec = base64::engine::general_purpose::STANDARD;
                            let input = codec.decode(params["input"].as_str().unwrap()).unwrap();
                            let wire: Value = serde_json::from_slice(&input).unwrap();
                            let mut expected = json!({"message":"  /literal\ntext 🎉","deadline":deadline});
                            if pane_is_rpc { expected["action"] = json!("rpc-send"); }
                            assert_eq!(wire, expected);
                            Ok(json!({"code":0,"stdout":codec.encode(json!({"outcome":outcome}).to_string())}))
                        }
                        _ => panic!("unexpected {method}"),
                    }
                });
                let result = send_fixture(&core, deadline, 7);
                assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "machine.exec"]);
                if outcome == "submitted" {
                    assert_eq!(result.unwrap(), json!({
                        "terminal":"remote/t1","pid":7,"session":"s1","action":"agent.send","outcome":"submitted",
                    }));
                } else {
                    assert!(result.unwrap_err().to_lowercase().contains("inspect"));
                }
            }
        }
    }

    #[test]
    fn headless_send_uses_the_broker_and_never_falls_back_to_pi_ipc_or_pty() {
        let deadline = now_ms() + 55_000;
        let mut target = send_record(true, true);
        target["labels"]["herdr.rpc.headless"] = json!("true");
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(target.clone()),
                "machine.exec" => {
                    let params = &rpc["params"];
                    assert_eq!(params["on"], "remote");
                    assert_eq!(params["argv"][0], "/node");
                    assert_eq!(params["argv"][2], HEADLESS_SEND_CLIENT);
                    let input = base64::engine::general_purpose::STANDARD.decode(params["input"].as_str().unwrap()).unwrap();
                    let input: Value = serde_json::from_slice(&input).unwrap();
                    assert_eq!(input["socket"], "/tmp/pi-rpc-preview-aBc012/s");
                    assert_eq!(input["text"], "  /literal\ntext 🎉");
                    assert_eq!(input["deadline"], deadline);
                    Ok(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(r#"{"outcome":"submitted"}"#)}))
                }
                _ => panic!("a headless send must not fall back to {method}"),
            }
        });
        assert_eq!(send_fixture(&core, deadline, 7).unwrap()["outcome"], "submitted");
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.get", "machine.exec"]);

        let mut stale = send_record(false, true);
        stale["labels"]["herdr.rpc.headless"] = json!("true");
        let core = crate::hc::test_rpc(move |rpc| {
            if rpc["method"] == "terminal.get" { Ok(stale.clone()) }
            else { panic!("a stale headless route must not fall back") }
        });
        assert!(send_fixture(&core, deadline, 7).is_err());
    }

    #[test]
    fn headless_initial_task_uses_the_same_broker_as_followups_without_waiting_for_startup() {
        let mut target = send_record(true, false);
        target["labels"]["herdr.rpc.headless"] = json!("true");
        let mut pi = pi_label(&target).unwrap();
        pi["startup"] = json!("starting");
        target["labels"]["herdr.pi"] = json!(pi.to_string());
        let core = crate::hc::test_rpc(move |rpc| match rpc["method"].as_str().unwrap() {
            "terminal.get" => Ok(target.clone()),
            "machine.exec" => {
                let params = &rpc["params"];
                let input = base64::engine::general_purpose::STANDARD.decode(params["input"].as_str().unwrap()).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&input).unwrap()["text"], "!literal");
                Ok(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(r#"{"outcome":"submitted"}"#)}))
            }
            other => panic!("unexpected {other}"),
        });
        initial_rpc_message(&core, "remote/t1", "!literal", Some(now_ms() + 5_000)).unwrap();
    }

    #[test]
    fn headless_send_never_retries_an_unknown_result_or_a_changed_route() {
        let deadline = now_ms() + 5_000;
        let mut target = send_record(true, true);
        target["labels"]["herdr.rpc.headless"] = json!("true");
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(target.clone()),
                "machine.exec" => Ok(json!({"code":0,"stdout":base64::engine::general_purpose::STANDARD.encode(r#"{"outcome":"unknown"}"#)})),
                other => panic!("unexpected {other}"),
            }
        });
        let error = send_fixture(&core, deadline, 7).unwrap_err();
        assert!(error.contains("inspect") && error.contains("queued"));
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "terminal.get", "machine.exec"]);

        let mut original = send_record(true, true);
        original["labels"]["herdr.rpc.headless"] = json!("true");
        let mut changed = original.clone();
        changed["labels"]["herdr.rpc"] = json!("");
        let mut calls = 0;
        let core = crate::hc::test_rpc(move |rpc| {
            assert_eq!(rpc["method"], "terminal.get");
            calls += 1;
            Ok(if calls == 1 { original.clone() } else { changed.clone() })
        });
        assert!(send_fixture(&core, deadline, 7).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn headless_broker_queues_then_confirms_the_same_literal_message_once() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let dir = (0..256).find_map(|n| {
            let suffix = (std::process::id().wrapping_add(n)) & 0x00ff_ffff;
            let dir = std::path::PathBuf::from(format!("/tmp/pi-rpc-preview-{suffix:06x}"));
            std::fs::create_dir(&dir).ok().map(|_| dir)
        }).expect("unique broker test directory");
        let socket = dir.join("s");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        // Leave room for Node startup on a loaded runner without changing the production deadline cap.
        const TEST_DEADLINE_SECS: u64 = 50;
        const BROKER_TIMEOUT_SECS: u64 = 60;
        let broker = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(BROKER_TIMEOUT_SECS);
            let mut requests = Vec::new();
            while requests.len() < 2 && Instant::now() < until {
                let (mut stream, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => { std::thread::sleep(Duration::from_millis(5)); continue; }
                    Err(error) => panic!("broker accept: {error}"),
                };
                stream.set_read_timeout(Some(Duration::from_secs(BROKER_TIMEOUT_SECS))).unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let outcome = if requests.is_empty() { "queued" } else { "submitted" };
                writeln!(stream, "{}", json!({"v":1,"id":request["id"],"outcome":outcome})).unwrap();
                requests.push(request);
            }
            requests
        });
        let mut target = send_record(true, true);
        target["labels"]["herdr.rpc.headless"] = json!("true");
        let mut route = rpc_pane(&target).unwrap();
        route["socket"] = json!(socket.to_str().unwrap());
        target["labels"]["herdr.rpc"] = json!(route.to_string());
        let mut pi = pi_label(&target).unwrap();
        pi["node"] = json!("node");
        target["labels"]["herdr.pi"] = json!(pi.to_string());
        let core = crate::hc::test_rpc(move |rpc| match rpc["method"].as_str().unwrap() {
            "terminal.get" => Ok(target.clone()),
            "machine.exec" => {
                let params = &rpc["params"];
                let mut child = Command::new("node").args(["-e", params["argv"][2].as_str().unwrap()])
                    .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
                let input = base64::engine::general_purpose::STANDARD.decode(params["input"].as_str().unwrap()).unwrap();
                child.stdin.take().unwrap().write_all(&input).unwrap();
                let output = child.wait_with_output().unwrap();
                Ok(json!({"code":output.status.code(),"stdout":base64::engine::general_purpose::STANDARD.encode(output.stdout)}))
            }
            method => panic!("unexpected method {method}"),
        });
        let deadline = now_ms() + TEST_DEADLINE_SECS * 1_000;
        let result = request(&core, "agent.send", &json!({"terminal":"remote/t1","pid":7,"session":"s1","message":"!ls\nplain text"}), None, Some(deadline), ClosedBy::User, &Value::Null);
        let seen = broker.join().unwrap();
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!(result.unwrap()["outcome"], "submitted");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0]["v"], 1);
        assert_eq!(seen[0]["op"], "send");
        assert_eq!(seen[0]["from"], "app");
        assert_eq!(seen[0]["text"], "!ls\nplain text");
        assert_eq!(seen[0]["deadline"], deadline);
        assert!(seen[0]["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert_eq!(seen[1], json!({"v":1,"op":"status","id":seen[0]["id"]}));
    }

    #[test]
    fn send_refuses_old_or_stale_gui_v2_without_falling_back_to_tui() {
        let deadline = now_ms() + 55_000;
        let mut changed = send_record(true, true);
        changed["foreground"] = json!({"pid":7});
        changed["labels"]["herdr.rpc"] = json!("");
        for (target, pid, next_step) in [
            (send_record(true, false), 7, "reload"),
            (send_record(true, true), 8, "inspect"),
            (changed, 7, "inspect"),
        ] {
            let (calls, seen) = std::sync::mpsc::channel();
            let core = crate::hc::test_rpc(move |rpc| {
                let method = rpc["method"].as_str().unwrap();
                calls.send(method.to_owned()).unwrap();
                if method == "terminal.get" { Ok(target.clone()) }
                else { panic!("a refused send must not call {method}") }
            });
            assert!(send_fixture(&core, deadline, pid).unwrap_err().to_lowercase().contains(next_step));
            assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get"]);
        }
    }

    #[test]
    fn send_reports_rpc_helper_failure_and_does_not_retry() {
        let deadline = now_ms() + 55_000;
        let reason = "The fixture Pi socket closed";
        let target = send_record(true, true);
        let (calls, seen) = std::sync::mpsc::channel();
        let core = crate::hc::test_rpc(move |rpc| {
            let method = rpc["method"].as_str().unwrap();
            calls.send(method.to_owned()).unwrap();
            match method {
                "terminal.get" => Ok(target.clone()),
                "machine.exec" => Ok(json!({"code":1,"stderr":base64::engine::general_purpose::STANDARD.encode(reason)})),
                _ => panic!("unexpected {method}"),
            }
        });
        let error = send_fixture(&core, deadline, 7).unwrap_err();
        assert!(error.contains(reason));
        assert!(error.to_lowercase().contains("inspect"));
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["terminal.get", "machine.exec"]);
    }

    #[test]
    fn sleeping_identity_can_resume_only_the_same_session_with_a_new_route() {
        let mut old = record();
        let label = json!({"version":1,"pid":7,"session":"s1","startup":"started","socket":"old","token":"old","node":"node","request":"request","hc":"hc"});
        old["labels"]["herdr.pi"] = label.to_string().into();
        old["state"] = "asleep".into();
        old["slept_at"] = 123.into();
        old["wake_error"] = "wake failed".into();
        old["pid"] = Value::Null;
        old["foreground"] = Value::Null;
        let args = json!({"pid":7,"session":"s1","message":"hello"});
        let info = summary("remote/t1", &old, None);
        assert_eq!(info["pid"], 7);
        assert_eq!(info["session"], "s1");
        assert_eq!(info["exited"], false);
        assert_eq!(info["slept_at"], 123);
        assert_eq!(info["wake_error"], "wake failed");
        assert!(info["wake_attempt_id"].is_null());
        old["wake_attempt_id"] = "attempt-a".into();
        assert_eq!(summary("remote/t1", &old, None)["wake_attempt_id"], "attempt-a");
        let snapshot = sleeping_snapshot();
        assert_eq!(snapshot["busy"], false);
        assert_eq!(snapshot["failed"], false);
        assert_eq!(snapshot["events"], json!([]));
        assert_eq!(snapshot["omitted"], json!({"calls":0,"reasoning":0}));
        old["status"] = Value::Null;
        old["pid"] = 1.into();
        old["foreground"] = json!({"pid":1});
        assert_eq!(summary("remote/t1", &old, None)["exited"], false);
        assert!(is_pi(&old));
        assert!(validate_sleeping_identity(&old, &args).is_ok());
        assert!(validate_sleeping_identity(&old, &json!({"pid":8,"session":"s1"})).is_err());
        assert!(validate_sleeping_identity(&old, &json!({"pid":7,"session":"other"})).is_err());
        let mut resumed = old.clone();
        resumed["state"] = "live".into();
        resumed["pid"] = 8.into();
        assert!(!resumed_pi(&resumed, &label).unwrap());
        let mut new_label = label.clone();
        new_label["pid"] = 8.into();
        new_label["token"] = "new".into();
        resumed["labels"]["herdr.pi"] = new_label.to_string().into();
        assert!(resumed_pi(&resumed, &label).unwrap());
        new_label["session"] = "replacement".into();
        resumed["labels"]["herdr.pi"] = new_label.to_string().into();
        assert!(resumed_pi(&resumed, &label).is_err());
        assert!(ensure_send_time(0).is_err());
        assert!(ensure_send_time(now_ms() + 60_000).is_ok());
    }

    #[test]
    fn recovered_shell_does_not_claim_a_previous_pi_session() {
        let mut r = record();
        r["status"] = Value::Null;
        r["foreground"] = json!({"pid":1,"argv":["bash"]});
        assert_eq!(summary("remote/t1", &r, None)["exited"], true);
        assert_eq!(summary("remote/t1", &r, None)["startup"], "started");
        assert_eq!(summary("remote/t1", &r, None)["identityCurrent"], false);
    }
}
