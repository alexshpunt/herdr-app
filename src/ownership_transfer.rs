//! One App commit gate for ownership writes and automatic report admission.
mod delivery;
mod legacy;

use crate::agents;
use crate::hc::{self, Core};
use base64::Engine as _;
use crate::helper_relations::{self as relations, DocKey, Identity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(3);
const WRITE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_INTENTS: usize = 8;
const MAX_CHAIN: usize = 256;
const MARKER: &str = "ownershipAdmission";
const INTENTS: &str = "ownershipDeliveries";
pub(crate) static GATE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DropRequest {
    request_id: String,
    target: Identity,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    owner: Option<Identity>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Attempt {
    origin: String,
    #[serde(default)]
    peer_id: Option<String>,
    key: DocKey,
    base: u64,
    marker: String,
}

struct Edge {
    root: String,
    key: DocKey,
    record: Value,
    doc: Value,
    owner: Option<Identity>,
}

impl Edge {
    fn revision(&self) -> u64 {
        relations::revision(&self.doc)
    }
    fn base(&self) -> u64 {
        self.doc["version"]
            .as_u64()
            .expect("validated ownership document")
    }
    fn stored(&self) -> &Value {
        &self.doc["value"]
    }
}

struct Failure {
    state: &'static str,
    reason: String,
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self {
            state: "refused",
            reason,
        }
    }
}
impl From<&str> for Failure {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}
fn failed(reason: impl Into<String>) -> Failure {
    Failure {
        state: "failed",
        reason: reason.into(),
    }
}

fn unknown(reason: impl Into<String>) -> Failure {
    Failure {
        state: "unknown",
        reason: reason.into(),
    }
}

fn fingerprint(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    format!("{:x}", digest.finalize())
}

fn journal_path() -> std::path::PathBuf {
    crate::mods::app_dir().join("ownership-admission.json")
}

fn load_attempt() -> Result<Option<Attempt>, String> {
    match std::fs::read(journal_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("Cannot read ownership recovery: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read ownership recovery: {e}")),
    }
}

fn save_attempt(attempt: Option<&Attempt>) -> Result<(), String> {
    crate::persist::write_atomic(
        &journal_path(),
        serde_json::to_vec(&attempt).expect("serializable recovery record"),
    )
    .map_err(|e| format!("Cannot save ownership recovery: {e}"))
}

fn doc_listing_supported(core: &Core) -> bool {
    core.hello["methods"].as_array().is_some_and(|methods| {
        methods.iter().any(|method| method == "doc.list")
    })
}

// Core also takes its own name, Core IDs and reverse peers as address
// prefixes. Ownership uses only bare local addresses and registered App aliases.
fn peer_id<'a>(local: &Value, listing: &'a Value, alias: &str) -> Result<&'a str, String> {
    let candidates = listing["machines"].as_array().ok_or("Core returned an invalid machine list")?;
    if local["id"] == alias || local["name"] == alias {
        return Err(format!("{alias} is not a remote machine alias in this App"));
    }
    let machine = candidates.iter().find(|machine| machine["name"] == alias)
        .ok_or_else(|| format!("Machine {alias} is not registered in this App"))?;
    let id = machine["id"].as_str().filter(|id| !id.is_empty()).ok_or("Peer Core did not report its ID")?;
    let matches = candidates.iter().filter(|other| {
        other["name"] == alias || other["id"] == alias || other["id"] == id
    });
    if matches.count() != 1 || local["id"] == id {
        return Err(format!("Machine alias {alias} is ambiguous in this App"));
    }
    Ok(id)
}

fn registered_peer(core: &Core, alias: &str) -> Result<Option<String>, String> {
    if alias.is_empty() {
        return Ok(None);
    }
    let listing = core.call_timeout("machine.list", json!({}), READ_TIMEOUT)
        .map_err(|e| format!("Cannot verify machine {alias}: {e:#}"))?;
    peer_id(&core.hello["core"], &listing, alias).map(|id| Some(id.to_owned()))
}

fn get_doc(core: &Core, key: &DocKey) -> Result<Value, String> {
    registered_peer(core, &key.machine)?;
    read_doc(core, key)
}

fn read_doc(core: &Core, key: &DocKey) -> Result<Value, String> {
    let host = if key.machine.is_empty() { "the local Core" } else { &key.machine };
    core.call_timeout("doc.get", key.args(), READ_TIMEOUT)
        .map_err(|e| format!("Cannot read ownership on {host}: {e:#}"))
}

fn get_record(core: &Core, terminal: &str) -> Result<Value, String> {
    get_record_raw(core, terminal).map_err(|e| format!("Cannot inspect {terminal}: {e:#}"))
}

fn get_record_raw(core: &Core, terminal: &str) -> anyhow::Result<Value> {
    let (machine, _) = relations::address(terminal).map_err(anyhow::Error::msg)?;
    if let Some(machine) = machine {
        registered_peer(core, machine).map_err(anyhow::Error::msg)?;
    }
    let record = core.terminal_get_timeout(
        terminal,
        &[
            "address",
            "state",
            "pid",
            "foreground",
            "labels",
            "status",
            "reason",
            "signal",
            "exit_code",
        ],
        READ_TIMEOUT,
    )?;
    if record["address"] != terminal {
        anyhow::bail!("Core did not resolve the exact terminal address {terminal}");
    }
    Ok(record)
}

const IDENTITY_PROBE: &str = r#"
const fs = require('node:fs');
const pid = Number(process.argv[1]);
const owner = Number(process.argv[2]);
const out = value => process.stdout.write(JSON.stringify(value));
if (!Number.isSafeInteger(pid) || pid <= 0 || !Number.isSafeInteger(owner) || owner <= 0) {
  out({ state: 'unavailable' });
} else if (process.platform !== 'linux') {
  out({ state: 'unavailable', reason: 'platform' });
} else {
  try {
    const stat = fs.readFileSync('/proc/' + pid + '/stat', 'utf8');
    const [state, parent] = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    out(state !== 'Z' && state !== 'X' && Number(parent) === owner
      ? { state: 'live' }
      : { state: 'not-live', reason: 'child' });
  } catch (error) {
    if (error && error.code === 'ENOENT') out({ state: 'not-live', reason: 'missing' });
    else out({ state: 'unavailable' });
  }
}
"#;

fn identity_from_record(core: &Core, terminal: &str, record: Value, deadline: u64) -> Result<Value, String> {
    if deadline.saturating_sub(agents::now_ms()) == 0 {
        return Ok(json!({"state":"unavailable","reason":"deadline"}));
    }
    if record["state"] != "live" {
        return Ok(json!({"state":"not-live","reason":"state"}));
    }
    let Some(pi) = agents::pi_label(&record) else {
        return Ok(json!({"state":"not-live","reason":"label"}));
    };
    let (pid, session, owner) = (
        pi["pid"].as_u64().filter(|pid| *pid > 0),
        pi["session"].as_str().filter(|session| !session.is_empty()),
        pi["rpcOwner"].as_u64().filter(|owner| *owner > 0),
    );
    let (Some(pid), Some(session), Some(owner)) = (pid, session, owner) else {
        return Ok(json!({"state":"not-live","reason":"label"}));
    };
    if pi["version"] != 1 || record["pid"].as_u64() != Some(owner) {
        return Ok(json!({"state":"not-live","reason":"mismatch"}));
    }
    let (machine, _) = relations::address(terminal).map_err(|error| error.to_owned())?;
    let Some(node) = crate::pi_install::recovery_node(machine) else {
        return Ok(json!({"state":"unavailable","reason":"node"}));
    };
    // Recheck the admitted deadline after peer and record reads; never start a probe late.
    let remaining = deadline.saturating_sub(agents::now_ms());
    if remaining == 0 {
        return Ok(json!({"state":"unavailable","reason":"deadline"}));
    }
    let timeout_seconds = (remaining.saturating_add(999) / 1000).clamp(1, 5);
    let reply = core
        .call_timeout(
            "machine.exec",
            json!({
                "on": machine,
                "argv": [node, "-e", IDENTITY_PROBE, "--", pid.to_string(), owner.to_string()],
                "timeout": timeout_seconds,
            }),
            Duration::from_millis(remaining.min(6_000)),
        )
        .map_err(|_| "The target machine did not answer the identity check".to_owned())?;
    if reply["timed_out"] == true || reply["code"] != 0 {
        return Ok(json!({"state":"unavailable","reason":"probe"}));
    }
    let output = base64::engine::general_purpose::STANDARD
        .decode(reply["stdout"].as_str().unwrap_or_default())
        .map_err(|_| "The target machine returned an invalid identity proof".to_owned())?;
    if output.len() > 1024 {
        return Err("The target machine returned an oversized identity proof".into());
    }
    let proof: Value = serde_json::from_slice(&output)
        .map_err(|_| "The target machine returned an invalid identity proof".to_owned())?;
    match proof["state"].as_str() {
        Some("live") => Ok(json!({
            "state": "live",
            "terminal": record["address"],
            "pid": pid,
            "session": session,
            "brokerPid": owner,
        })),
        Some("not-live") => match proof["reason"].as_str() {
            Some(reason @ ("child" | "missing")) => {
                Ok(json!({"state":"not-live","reason":reason}))
            }
            _ => Err("The target machine returned an invalid identity proof".into()),
        },
        Some("unavailable") => Ok(json!({"state":"unavailable","reason":"probe"})),
        _ => Err("The target machine returned an invalid identity proof".into()),
    }
}

// Read-only target-machine proof for a GUI v2 broker child. The target Core
// supplies the canonical record; its installed Node checks /proc on that same machine.
pub(crate) fn identity_proof(core: &Core, params: &Value, deadline: u64) -> Result<Value, String> {
    let terminal = params
        .get("terminal")
        .and_then(Value::as_str)
        .filter(|terminal| terminal.len() <= 256 && relations::address(terminal).is_ok())
        .ok_or("Invalid ownership identity request")?;
    if deadline.saturating_sub(agents::now_ms()) == 0 {
        return Ok(json!({"state":"unavailable","reason":"deadline"}));
    }
    let record = match get_record_raw(core, terminal) {
        Ok(record) => record,
        Err(error) if hc::error_kind(&error) == Some("not_found") => {
            return Ok(json!({"state":"not-live","reason":"not-found"}));
        }
        Err(_) => return Ok(json!({"state":"unavailable","reason":"record"})),
    };
    identity_from_record(core, terminal, record, deadline)
}

// Fold the proof into the terminal.get request already required by ownership reads.
pub(crate) fn identity_proof_for_record(core: &Core, terminal: &str, record: Value, deadline: u64) -> Result<Value, String> {
    if !(terminal.len() <= 256 && relations::address(terminal).is_ok()) {
        return Err("Invalid ownership identity request".into());
    }
    if deadline.saturating_sub(agents::now_ms()) == 0 {
        return Ok(json!({"state":"unavailable","reason":"deadline"}));
    }
    let (machine, _) = relations::address(terminal).map_err(|error| error.to_owned())?;
    if let Some(machine) = machine {
        if registered_peer(core, machine).is_err() {
            return Ok(json!({"state":"unavailable","reason":"record"}));
        }
    }
    if record["address"] != terminal {
        return Ok(json!({"state":"unavailable","reason":"record"}));
    }
    identity_from_record(core, terminal, record, deadline)
}

fn pi_identity(record: &Value, id: &Identity) -> Result<Value, String> {
    let pi = agents::pi_label(record).ok_or("Only managed Pi agents can change owner")?;
    if pi["session"] != id.session {
        return Err("The Pi session changed; try the drop again".into());
    }
    Ok(pi)
}

fn current_identity(record: &Value, pi: &Value) -> bool {
    record["state"] == "live"
        && (record["pid"] == pi["pid"] || record["foreground"]["pid"] == pi["pid"])
}

fn edge_from(core: &Core, terminal: &str, record: Value) -> Result<Edge, String> {
    let root = relations::root(terminal, &record)?;
    let key = DocKey::from_root(&root)?;
    let doc = get_doc(core, &key)?;
    let normalized = relations::resolve(terminal, &record, &doc)?;
    if normalized["pending"] == true {
        return Err("Pi has not published ownership identity yet".into());
    }
    let owner = match normalized["owner"].as_str() {
        Some(terminal) => {
            relations::address(terminal)?;
            Some(Identity {
                terminal: terminal.to_owned(),
                session: normalized["ownerSession"]
                    .as_str()
                    .ok_or("Missing owner session")?
                    .to_owned(),
            })
        }
        None => None,
    };
    Ok(Edge {
        root,
        key,
        record,
        doc,
        owner,
    })
}

fn read_edge(core: &Core, terminal: &str) -> Result<Edge, String> {
    edge_from(core, terminal, get_record(core, terminal)?)
}

// A read at the base version cannot establish that a routed write is finished.
// The journal stays in place until either the marker appears or its CAS can no
// longer win. Block graph mutations globally while either graph is possible.
#[derive(Debug, PartialEq, Eq)]
enum ObservedAttempt { Committed, CannotLand, Unconfirmed }

fn observe_attempt(doc: &Value, attempt: &Attempt) -> ObservedAttempt {
    if doc["value"][MARKER] == attempt.marker {
        ObservedAttempt::Committed
    } else if doc["version"].as_u64().is_some_and(|version| version > attempt.base) {
        ObservedAttempt::CannotLand
    } else {
        ObservedAttempt::Unconfirmed
    }
}

fn observe_root(core: &Core, attempt: &Attempt) -> Result<Value, String> {
    let peer = registered_peer(core, &attempt.key.machine)?;
    if attempt.peer_id.is_some() && attempt.peer_id != peer {
        return Err("The root Core changed while ownership was unconfirmed".into());
    }
    read_doc(core, &attempt.key)
}

fn reconcile(core: &Core) -> Result<Option<Attempt>, String> {
    let Some(attempt) = load_attempt()? else {
        return Ok(None);
    };
    if core.hello["core"]["id"] != attempt.origin { return Ok(Some(attempt)); }
    let Ok(doc) = observe_root(core, &attempt) else {
        return Ok(Some(attempt));
    };
    if observe_attempt(&doc, &attempt) != ObservedAttempt::Unconfirmed {
        save_attempt(None)?;
        return Ok(None);
    }
    Ok(Some(attempt))
}

enum WriteFailure {
    Conflict,
    Refused(String),
    Unknown,
}

fn commit(
    core: &Core,
    key: DocKey,
    base: u64,
    marker: String,
    mut value: Value,
) -> Result<Value, WriteFailure> {
    let origin = core.hello["core"]["id"].as_str()
        .ok_or_else(|| WriteFailure::Refused("The Core did not report a stable ID".into()))?.to_owned();
    let peer_id = registered_peer(core, &key.machine).map_err(WriteFailure::Refused)?;
    let attempt = Attempt { origin, peer_id, key, base, marker };
    save_attempt(Some(&attempt)).map_err(WriteFailure::Refused)?;
    value[MARKER] = json!(attempt.marker);
    let params = cas_params(&attempt.key, base, value);
    match core.call_timeout("doc.set", params, WRITE_TIMEOUT) {
        Ok(reply) if reply["version"].as_u64().is_some_and(|v| v > base) => {
            // A failed clear is recoverable: the confirmed marker is in Core.
            if let Err(error) = save_attempt(None) {
                tracing::warn!("{error}");
            }
            Ok(reply)
        }
        Err(error) if hc::error_kind(&error) == Some("conflict") => {
            if let Err(error) = save_attempt(None) {
                tracing::warn!("{error}");
            }
            Err(WriteFailure::Conflict)
        }
        Err(error) if matches!(hc::error_kind(&error), Some("invalid_params" | "unknown_method" | "machine_unknown")) => {
            // These are pre-dispatch/validation refusals, not a lost CAS
            // reply. Do not leave an unrelated ownership graph fenced.
            if let Err(clear) = save_attempt(None) {
                tracing::warn!("{clear}");
            }
            Err(WriteFailure::Refused(format!("Core refused the ownership change: {error:#}")))
        }
        _ => match observe_root(core, &attempt) {
            Ok(doc) if observe_attempt(&doc, &attempt) == ObservedAttempt::Committed => {
                if let Err(error) = save_attempt(None) {
                    tracing::warn!("{error}");
                }
                Ok(json!({"version":doc["version"]}))
            }
            Ok(doc) if observe_attempt(&doc, &attempt) == ObservedAttempt::CannotLand => {
                if let Err(error) = save_attempt(None) {
                    tracing::warn!("{error}");
                }
                Err(WriteFailure::Conflict)
            }
            _ => Err(WriteFailure::Unknown),
        },
    }
}

fn cas_params(key: &DocKey, base: u64, value: Value) -> Value {
    let mut params = key.args();
    params["version"] = json!(base);
    params["value"] = value;
    params
}

fn valid_user_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn validate_identity(id: &Identity) -> Result<(), String> {
    relations::address(&id.terminal)?;
    if id.session.is_empty() || id.session.len() > 256 {
        return Err("Missing Pi session".into());
    }
    Ok(())
}

fn ensure_safe_chain(
    target: &Identity,
    owner: &Identity,
    mut parent: impl FnMut(&Identity) -> Result<Option<Identity>, String>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut node = Some(owner.clone());
    while let Some(current) = node {
        if &current == target {
            return Err("An agent cannot be owned by itself or its descendants".into());
        }
        if seen.len() == MAX_CHAIN || !seen.insert(current.clone()) {
            return Err("The ownership chain cannot be resolved safely".into());
        }
        node = parent(&current)?;
    }
    Ok(())
}

fn check_graph(core: &Core, target: &Identity, owner: &Identity) -> Result<(), String> {
    ensure_safe_chain(target, owner, |id| {
        let edge = read_edge(core, &id.terminal)
            .map_err(|reason| format!("Cannot verify the ownership chain at {}: {reason}", id.terminal))?;
        pi_identity(&edge.record, id)?;
        if !edge.stored()["pending"].is_null() {
            return Err(
                "An agent in the ownership chain is moving; try again once it settles".into(),
            );
        }
        Ok(edge.owner)
    })
}

fn verify_capabilities(id: &Identity, record: &Value, pi: &Value, root: bool) -> Result<(), String> {
    if !crate::app_mailbox::coordinates_ownership(record) {
        return Err(format!("{} is not ready to receive ownership changes from this App", id.terminal));
    }
    if pi["ownershipEvents"] != 1 || (root && pi["ownershipRoot"] != 1) {
        return Err(format!(
            "Reload {} with current Pi Agent IDE and Herdr Workflow enabled",
            id.terminal
        ));
    }
    Ok(())
}

fn probe(core: &Core, id: &Identity, record: &Value, root: bool) -> Result<(), Failure> {
    let pi = pi_identity(record, id)?;
    verify_capabilities(id, record, &pi, root)?;
    match record["state"].as_str() {
        Some("asleep") => Ok(()),
        Some("live") if current_identity(record, &pi) => {
            let reply = send_event(
                core,
                id,
                record,
                json!({"version":1,"kind":"probe","recipient":id}),
            ).map_err(|reason| {
                // The peer can disappear between terminal.get and machine.exec.
                // A failed precondition is a drop refusal; other IPC errors are failures.
                match get_record_raw(core, &id.terminal) {
                    Err(error) => Failure::from(format!("Cannot verify {}: {error:#}", id.terminal)),
                    Ok(record) if !current_identity(&record, &pi) || pi_identity(&record, id).is_err() =>
                        Failure::from(format!("{} changed during the drop; try again", id.terminal)),
                    Ok(_) => failed(reason),
                }
            })?;
            if reply["state"] == "ready" && (!root || reply["root"] == 1) {
                Ok(())
            } else {
                Err(format!("Ownership delivery is not ready in {}", id.terminal).into())
            }
        }
        _ => Err(format!("{} is not a running or sleeping Pi session", id.terminal).into()),
    }
}

fn send_event(
    core: &Core,
    recipient: &Identity,
    record: &Value,
    event: Value,
) -> Result<Value, String> {
    agents::pi_request(
        core,
        &recipient.terminal,
        record,
        json!({
            "action":"ownership-event", "event":event, "deadline":agents::now_ms().saturating_add(9_000)
        }),
    )
}

fn snapshot(core: &Core, edge: &Edge, request: &DropRequest) -> Value {
    let record = &edge.record;
    let pi = agents::pi_label(record).unwrap_or_default();
    let mut info = json!({
        "terminal":request.target.terminal, "session":request.target.session, "pid":pi["pid"],
        "root":edge.root,
        "name":pi["sessionName"].as_str().or(record["labels"]["herdr.helper-name"].as_str())
            .filter(|s| !s.is_empty()).unwrap_or(&request.target.terminal).chars().take(160).collect::<String>(),
        "status":if record["state"] == "asleep" { "asleep" } else {
            hc::status_word(record.get("status").unwrap_or(&Value::Null)).as_str()
                .or(hc::status_word(&record["report"]).as_str()).unwrap_or("unknown")
        },
    });
    if request.owner.is_none() {
        return info;
    }
    let assignment = pi["launchAssignment"]
        .as_str()
        .filter(|_| pi["launchSession"] == request.target.session)
        .map(str::to_owned)
        .or_else(|| {
            current_identity(record, &pi)
                .then(|| {
                    agents::pi_request(
                        core,
                        &request.target.terminal,
                        record,
                        json!({"action":"inspect", "assignment":true}),
                    )
                    .ok()
                    .and_then(|reply| reply["snapshot"]["assignment"].as_str().map(str::to_owned))
                })
                .flatten()
        });
    if let Some(assignment) = assignment {
        info["task"] = json!(assignment.chars().take(1024).collect::<String>());
    }
    if let Some(old) = &edge.owner
        && let Ok(record) = get_record(core, &old.terminal)
        && pi_identity(&record, old).is_ok_and(|pi| current_identity(&record, &pi))
        && let Ok(observed) = send_event(
            core,
            old,
            &record,
            json!({
                "version":1, "kind":"baseline", "id":format!("{}-baseline", request.request_id),
                "recipient":old, "target":{"terminal":request.target.terminal,"session":request.target.session,
                    "pid":pi["pid"],"root":edge.root}, "revision":edge.revision()
            }),
        )
        && observed["state"] == "observed"
        && let Some(signature) = observed["signature"].as_str().filter(|s| s.len() <= 1024)
    {
        info["baseline"] = json!(signature);
    }
    info
}

fn root_confirmation(
    core_id: &str,
    request: &DropRequest,
    edge: &Edge,
    record: &Value,
    confirmation: Option<&str>,
) -> Result<Option<String>, String> {
    let before = serde_json::to_string(&edge.owner).expect("serializable owner");
    let token = fingerprint(&[
        core_id, &request.request_id, &request.target.terminal, &request.target.session,
        &edge.key.machine, &edge.key.name, &edge.base().to_string(), &before,
    ]);
    if confirmation.is_some_and(|confirmation| confirmation != token) {
        return Err("The session or ownership changed. Drop the agent again to confirm the new move.".into());
    }
    let working = record["state"] == "live" && hc::status_word(&record["status"]) == "working";
    Ok((confirmation.is_none() && working).then_some(token))
}

fn next_ownership(edge: &Edge, request: &DropRequest) -> Result<Value, String> {
    let v2 = edge.stored()["version"] == 2;
    let mut next = if v2 { edge.stored().clone() } else { json!({"version":1}) };
    next["targetSession"] = json!(request.target.session);
    next["owner"] = json!(request.owner);
    next["relation"] = json!(request.owner.as_ref().map(|_| "tamed"));
    if v2 {
        next["ownerRevision"] = json!(edge.revision().checked_add(1).ok_or("Ownership revision exhausted")?);
    }
    Ok(next)
}

fn reparent_locked(core: &Core, request: &DropRequest, confirmation: Option<&str>) -> Result<Value, Failure> {
    if !doc_listing_supported(core) {
        return Err("The Core must support ownership delivery recovery before an agent can move".into());
    }
    validate_identity(&request.target)?;
    if !valid_user_id(&request.request_id) {
        return Err("A valid drop request ID is required".into());
    }
    let root = request.owner.is_none();
    if let Some(owner) = &request.owner {
        validate_identity(owner)?;
        if confirmation.is_some() {
            return Err("Only a drop to the root can be confirmed".into());
        }
        if request.target == *owner {
            return Err("An agent cannot own itself".into());
        }
    }

    let pending = reconcile(core).map_err(unknown)?;
    let edge = read_edge(core, &request.target.terminal)?;
    if let Some(receipt) = delivery::replay(core, &edge.key, edge.stored(), request)? {
        return Ok(receipt);
    }
    if pending.is_some() {
        return Err(unknown(
            "An ownership change is still being confirmed. Try the same drop again once its result is known.",
        ));
    }
    pi_identity(&edge.record, &request.target)?;
    if !edge.stored()["pending"].is_null() {
        return Err("The helper is moving; try again once it settles".into());
    }
    if relations::launch_relation(&request.target.terminal, &edge.record, &edge.doc)? == Some("replica") {
        return Err("A replica cannot be re-parented".into());
    }
    let core_id = core.hello["core"]["id"].as_str().ok_or_else(|| failed("The Core did not report a stable ID"))?;
    if root && confirmation.is_some() {
        // Validate the approval even if another mutation already made A independent.
        root_confirmation(core_id, request, &edge, &edge.record, confirmation)?;
    }
    let prospective = request.owner.as_ref().map(|owner| {
        let record = get_record(core, &owner.terminal)?;
        pi_identity(&record, owner)?;
        Ok::<_, String>((owner, record))
    }).transpose()?;
    if edge.owner == request.owner {
        return Ok(json!({"state":"unchanged"}));
    }
    probe(core, &request.target, &edge.record, root)?;
    if let Some((owner, record)) = &prospective { probe(core, owner, record, false)?; }
    let previous = edge.owner.as_ref().map(|old| {
        // On a reachable Core a missing terminal or a replaced session is final.
        match get_record_raw(core, &old.terminal) {
            Ok(record) if pi_identity(&record, old).is_ok() && record["state"] != "finished" => {
                let previous_edge = edge_from(core, &old.terminal, record)?;
                if !previous_edge.stored()["pending"].is_null() {
                    return Err(Failure::from("The previous Pi owner is moving; try again once it settles"));
                }
                probe(core, old, &previous_edge.record, root)?;
                Ok(Some((old, previous_edge.record)))
            }
            Ok(record) if record["state"] == "finished" => {
                verify_previous_not_moved(core, old, Some(&record))?;
                Ok(None)
            },
            Ok(record) if agents::pi_label(&record).is_some_and(|pi| {
                pi["session"] != old.session
                    && (current_identity(&record, &pi) || record["state"] == "asleep")
            }) => Ok(None),
            Ok(_) => Err(Failure::from("The previous Pi owner is not available")),
            Err(error) if hc::error_kind(&error) == Some("not_found") => {
                verify_previous_not_moved(core, old, None)?;
                Ok(None)
            },
            Err(error) => Err(Failure::from(format!("Cannot verify the previous owner: {error:#}"))),
        }
    }).transpose()?.flatten();

    let mut pending = delivery::unresolved(core, &edge)?;
    if pending.len() >= MAX_INTENTS {
        return Err("Too many ownership notices are still pending for this agent".into());
    }
    let info = snapshot(core, &edge, request);
    if let Some((owner, _)) = &prospective {
        check_graph(core, &request.target, owner)?;
    }
    let fresh = read_edge(core, &request.target.terminal)?;
    if fresh.key != edge.key || fresh.doc != edge.doc || fresh.owner != edge.owner
        || relations::launch_relation(&request.target.terminal, &fresh.record, &fresh.doc)?
            != relations::launch_relation(&request.target.terminal, &edge.record, &edge.doc)?
    {
        return Err("Ownership changed; try the drop again.".into());
    }
    if let Some((owner, record)) = &prospective { verify_pi_unchanged(core, owner, record, false)?; }
    if let Some((old, record)) = previous { verify_pi_unchanged(core, old, &record, root)?; }

    let mut next = next_ownership(&edge, request)?;
    // A Core can choose a version above 1 for the first write, after deletions.
    // The intent with no revision refers to its own enclosing write until a later
    // mutation materializes that revision from the predecessor document.
    let revision = next["ownerRevision"].as_u64().or_else(|| {
        (edge.base() != 0).then(|| edge.base().checked_add(1)).flatten()
    });
    let intent = delivery::Intent::new(request.clone(), edge.owner.clone(), info, revision);
    pending.push(intent);
    next[INTENTS] = json!(pending);
    let owner = serde_json::to_string(&request.owner).expect("serializable owner");
    let marker = format!("drop:{}", fingerprint(&[&request.request_id, &request.target.session, &owner]));
    let record = verify_pi_unchanged(core, &request.target, &edge.record, root)?;
    if root && let Some(token) = root_confirmation(core_id, request, &edge, &record, confirmation)? {
        return Ok(json!({"state":"confirmation-required","confirmation":token}));
    }
    let base = edge.base();
    let key = edge.key;
    let result = commit(core, key.clone(), base, marker, next);
    if matches!(result, Ok(_) | Err(WriteFailure::Unknown)) {
        delivery::enqueue(key);
    }
    match result {
        Ok(_) => Ok(json!({"state":"committed"})),
        Err(WriteFailure::Conflict) => Err("Ownership changed; try the drop again.".into()),
        Err(WriteFailure::Refused(reason)) => Err(failed(reason)),
        Err(WriteFailure::Unknown) => Err(unknown(
            "Ownership may have changed. The App will reconcile this drop before allowing another move.",
        )),
    }
}

fn verify_previous_not_moved(core: &Core, previous: &Identity, record: Option<&Value>) -> Result<(), String> {
    let root = record.map_or_else(|| Ok(previous.terminal.clone()), |record| relations::root(&previous.terminal, record))?;
    let doc = get_doc(core, &DocKey::from_root(&root)?)?;
    relations::validate_document(&doc)?;
    let stored = &doc["value"];
    if stored["version"] == 2 && stored["targetSession"] == previous.session
        && (stored["active"] != previous.terminal || !stored["pending"].is_null())
    {
        return Err("The previous Pi owner's terminal changed; its ownership route cannot be verified".into());
    }
    Ok(())
}

fn verify_pi_unchanged(core: &Core, id: &Identity, before: &Value, root: bool) -> Result<Value, String> {
    let record = get_record(core, &id.terminal)?;
    let pi = pi_identity(&record, id)?;
    verify_capabilities(id, &record, &pi, root)?;
    if agents::pi_label(before)
        .is_none_or(|previous| pi["pid"] != previous["pid"] || pi["token"] != previous["token"])
        || (record["state"] != "asleep" && !current_identity(&record, &pi))
    {
        return Err(format!("{} changed during the drop; try again", id.terminal));
    }
    Ok(record)
}

pub(crate) fn reparent(core: &Core, mut input: Value) -> Value {
    let result = (|| {
        let confirmation = input.as_object_mut().and_then(|fields| fields.remove("confirmation"));
        let confirmation = confirmation.as_ref().map(|value| {
            value.as_str().ok_or("Invalid ownership confirmation")
        }).transpose()?;
        let request = serde_json::from_value::<DropRequest>(input)
            .map_err(|_| Failure::from("A drop needs a request ID, a Pi identity and an owner or explicit null"))?;
        let _gate = GATE.lock().map_err(|_| unknown("Ownership coordinator unavailable"))?;
        reparent_locked(core, &request, confirmation)
    })();
    result.unwrap_or_else(|failure| json!({"state":failure.state,"reason":failure.reason}))
}

pub(crate) use delivery::{admit_report, schedule_delivery};
pub(crate) use legacy::ownership_write;

#[cfg(test)]
mod tests {
    use super::*;

    fn id(terminal: &str, session: &str) -> Identity {
        Identity {
            terminal: terminal.into(),
            session: session.into(),
        }
    }

    fn root_request() -> DropRequest {
        DropRequest { request_id: "root-drop".into(), target: id("t1", "helper"), owner: None }
    }

    fn observed_edge(owner: Option<Identity>, version: u64) -> Edge {
        Edge {
            root: "t1".into(),
            key: DocKey::from_root("t1").unwrap(),
            record: json!({"state":"live"}),
            doc: json!({"version":version,"value":{"version":1,"targetSession":"helper","owner":owner}}),
            owner,
        }
    }

    #[test]
    fn root_confirmation_is_required_only_for_working_and_binds_the_observed_edge() {
        let request = root_request();
        let edge = observed_edge(Some(id("t2", "owner")), 11);
        let idle = json!({"state":"live","status":"idle"});
        let working = json!({"state":"live","status":{"state":"working"}});
        assert_eq!(root_confirmation("core", &request, &edge, &idle, None).unwrap(), None);

        // A final observation can see work that began after the first read.
        let token = root_confirmation("core", &request, &edge, &working, None).unwrap().unwrap();
        assert_eq!(root_confirmation("core", &request, &edge, &working, Some(&token)).unwrap(), None);
        assert_eq!(root_confirmation("core", &request, &edge, &idle, Some(&token)).unwrap(), None);
        let changed = observed_edge(Some(id("t2", "replacement")), 12);
        assert!(root_confirmation("core", &request, &changed, &idle, Some(&token)).is_err());

        let released = observed_edge(None, 12);
        assert!(root_confirmation("core", &request, &released, &idle, Some(&token)).is_err());
    }

    #[test]
    fn root_writes_explicit_nulls_and_keeps_v2_lineage() {
        let request = root_request();
        let mut edge = observed_edge(Some(id("t2", "owner")), 11);
        assert_eq!(next_ownership(&edge, &request).unwrap(),
            json!({"version":1,"targetSession":"helper","owner":null,"relation":null}));
        edge.doc["value"] = json!({
            "version":2,"targetSession":"helper","owner":edge.owner,"relation":"tamed",
            "ownerRevision":20,"active":"t1","pending":null,"arrival":null,"launchRelation":"subagent"
        });
        let mut expected = edge.stored().clone();
        expected["owner"] = Value::Null;
        expected["relation"] = Value::Null;
        expected["ownerRevision"] = json!(21);
        assert_eq!(next_ownership(&edge, &request).unwrap(), expected);
    }

    #[test]
    fn missing_owner_is_not_a_root_request() {
        assert!(serde_json::from_value::<DropRequest>(json!({"requestId":"id","target":id("t1","target")})).is_err());
        assert_eq!(serde_json::from_value::<DropRequest>(json!({
            "requestId":"root-drop","target":id("t1","helper"),"owner":null
        })).unwrap(), root_request());
    }

    #[test]
    fn remote_machine_must_have_one_canonical_route() {
        let local = json!({"name":"local", "id":"local-id"});
        let mut listing = json!({"machines":[{"name":"peer", "id":"peer-id"}, {"name":"other", "id":"other-id"}]});
        assert_eq!(peer_id(&local, &listing, "peer").unwrap(), "peer-id");
        assert!(peer_id(&local, &listing, "peer-id").is_err());
        assert!(peer_id(&local, &listing, "missing").is_err());
        listing["machines"][1] = json!({"name":"other", "id":"peer"});
        assert!(peer_id(&local, &listing, "peer").is_err());
        listing["machines"][1] = json!({"name":"local", "id":"other-id"});
        assert!(peer_id(&local, &listing, "local").is_err());
    }

    #[test]
    fn cross_machine_cas_uses_the_root_core_and_preserves_the_full_owner_address() {
        let owner = id("t1", "owner");
        let request = DropRequest {
            request_id: "cross".into(), target: id("peer/t1", "helper"), owner: Some(owner.clone()),
        };
        let edge = observed_edge(None, 11);
        let root = DocKey::from_root("peer/t1").unwrap();
        let next = cas_params(&root, edge.base(), next_ownership(&edge, &request).unwrap());
        assert_eq!(next["on"], "peer");
        assert_eq!(next["name"], DocKey::from_root("t1").unwrap().name);
        assert_eq!(next["version"], 11);
        assert_eq!(next["value"]["owner"], json!(owner));
        assert_eq!(next["value"]["targetSession"], "helper");
    }

    #[test]
    fn lost_reply_needs_a_marker_or_a_version_that_excludes_the_write() {
        let attempt = Attempt { origin: "app-core".into(), peer_id: Some("peer-core".into()), key: DocKey::from_root("peer/t1").unwrap(), base: 0, marker: "move-1".into() };
        assert_eq!(observe_attempt(&json!({"version":0,"value":null}), &attempt), ObservedAttempt::Unconfirmed);
        assert_eq!(observe_attempt(&json!({"version":9,"value":{MARKER:"other"}}), &attempt), ObservedAttempt::CannotLand);
        assert_eq!(observe_attempt(&json!({"version":9,"value":{MARKER:"move-1"}}), &attempt), ObservedAttempt::Committed);
    }

    fn identity_record(alias: &str, pid: u64, broker: u64, session: &str) -> Value {
        json!({
            "address": format!("{alias}/t9"),
            "state": "live",
            "pid": broker,
            "labels": { "herdr.pi": json!({"version":1,"pid":pid,"session":session,"rpcOwner":broker}).to_string() },
        })
    }

    fn identity_core(
        alias: &str,
        record: Value,
        exec: impl Fn(&Value) -> Result<Value, Value> + Send + 'static,
    ) -> (std::sync::Arc<Core>, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        let alias = alias.to_owned();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        let core = crate::hc::test_rpc_with_hello(
            json!({"core":{"id":"local-id","name":"local-name"}}),
            move |request| {
                let method = request["method"].as_str().unwrap_or_default();
                let params = request["params"].clone();
                seen.lock().unwrap().push(json!({"method":method,"params":params}));
                match method {
                    "machine.list" => Ok(json!({"machines":[{"name":alias,"id":format!("{alias}-id")}]})),
                    "terminal.get" => Ok(record.clone()),
                    "machine.exec" => exec(&params),
                    _ => Err(json!({"code":"unknown_method","message":"unexpected"})),
                }
            },
        );
        (core, calls)
    }

    fn encoded(value: &str) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(value)
    }

    #[test]
    fn identity_proof_uses_the_target_machine_and_trusted_node_for_the_exact_child() {
        let alias = "identity-ok";
        crate::pi_install::set_recovery_node_for_test(Some(alias), "/trusted/node");
        let (core, calls) = identity_core(
            alias,
            identity_record(alias, 501, 500, "worker"),
            move |params| {
                assert_eq!(params["on"], alias);
                assert_eq!(params["argv"], json!(["/trusted/node", "-e", IDENTITY_PROBE, "--", "501", "500"]));
                assert!(params["timeout"].as_u64().is_some_and(|seconds| (1..=5).contains(&seconds)));
                Ok(json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"live"}"#)}))
            },
        );
        let proof = identity_proof(&core, &json!({"terminal":"identity-ok/t9"}), agents::now_ms() + 5000).unwrap();
        assert_eq!(proof, json!({
            "state":"live", "terminal":"identity-ok/t9", "pid":501, "session":"worker", "brokerPid":500,
        }));
        let methods: Vec<_> = calls.lock().unwrap().iter().filter_map(|call| call["method"].as_str().map(str::to_owned)).collect();
        assert_eq!(methods, ["machine.list", "terminal.get", "machine.exec"]);
    }

    #[test]
    fn identity_proof_refuses_mismatched_or_non_live_record_without_probing() {
        let alias = "identity-mismatch";
        let mut record = identity_record(alias, 501, 500, "worker");
        record["labels"]["herdr.pi"] = json!({"version":1,"pid":501,"session":"worker","rpcOwner":499}).to_string().into();
        let (core, calls) = identity_core(alias, record, |_| panic!("must not probe a mismatched record"));
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-mismatch/t9"}), agents::now_ms() + 5000).unwrap(), json!({"state":"not-live","reason":"mismatch"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));

        let alias = "identity-finished";
        let mut record = identity_record(alias, 501, 500, "worker");
        record["state"] = json!("finished");
        let (core, calls) = identity_core(alias, record, |_| panic!("must not probe a finished record"));
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-finished/t9"}), agents::now_ms() + 5000).unwrap(), json!({"state":"not-live","reason":"state"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));
    }

    #[test]
    fn identity_proof_requires_the_exact_canonical_address() {
        let alias = "identity-address";
        let (core, calls) = identity_core(
            alias,
            json!({
                "address": "identity-address/t8",
                "state": "live",
                "pid": 500,
                "labels": { "herdr.pi": json!({"version":1,"pid":501,"session":"worker","rpcOwner":500}).to_string() },
            }),
            |_| panic!("must not probe a different address"),
        );
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-address/t9"}), agents::now_ms() + 5000).unwrap(), json!({"state":"unavailable","reason":"record"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));
    }

    #[test]
    fn identity_proof_distinguishes_definite_not_live_from_unavailable_and_malformed() {
        let alias = "identity-results";
        crate::pi_install::set_recovery_node_for_test(Some(alias), "/trusted/node");
        let cases = [
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"not-live","reason":"missing"}"#)}), Ok(json!({"state":"not-live","reason":"missing"}))),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"not-live","reason":"child"}"#)}), Ok(json!({"state":"not-live","reason":"child"}))),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"not-live"}"#)}), Err(())),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"not-live","reason":"platform"}"#)}), Err(())),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"not-live","reason":"unknown"}"#)}), Err(())),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"unavailable"}"#)}), Ok(json!({"state":"unavailable","reason":"probe"}))),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"unavailable","reason":"platform"}"#)}), Ok(json!({"state":"unavailable","reason":"probe"}))),
            (json!({"code":0,"timed_out":true,"stdout":""}), Ok(json!({"state":"unavailable","reason":"probe"}))),
            (json!({"code":1,"timed_out":false,"stdout":""}), Ok(json!({"state":"unavailable","reason":"probe"}))),
            (json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"bogus"}"#)}), Err(())),
            (json!({"code":0,"timed_out":false,"stdout":encoded("not json")}), Err(())),
            (json!({"code":0,"timed_out":false,"stdout":"not base64!"}), Err(())),
        ];
        for (exec, expected) in cases {
            let (core, _) = identity_core(alias, identity_record(alias, 501, 500, "worker"), move |_| Ok(exec.clone()));
            let result = identity_proof(&core, &json!({"terminal":"identity-results/t9"}), agents::now_ms() + 5000);
            match expected {
                Ok(value) => assert_eq!(result.unwrap(), value),
                Err(()) => assert!(result.is_err()),
            }
        }
        let (core, _) = identity_core(alias, identity_record(alias, 501, 500, "worker"), |_| Err(json!({"code":"transport","message":"down"})));
        assert!(identity_proof(&core, &json!({"terminal":"identity-results/t9"}), agents::now_ms() + 5000).is_err());
    }

    #[test]
    fn identity_proof_stops_before_work_without_a_deadline_or_trusted_node() {
        let deadline = agents::now_ms().saturating_sub(1);
        let (core, calls) = identity_core("identity-deadline", identity_record("identity-deadline", 501, 500, "worker"), |_| panic!("must not run past deadline"));
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-deadline/t9"}), deadline).unwrap(), json!({"state":"unavailable","reason":"deadline"}));
        assert!(calls.lock().unwrap().is_empty());

        let alias = "identity-no-node";
        let (core, calls) = identity_core(alias, identity_record(alias, 501, 500, "worker"), |_| panic!("must not probe without trusted node"));
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-no-node/t9"}), agents::now_ms() + 5000).unwrap(), json!({"state":"unavailable","reason":"node"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));
    }

    #[test]
    fn identity_proof_for_record_reuses_the_record_and_rechecks_the_deadline_before_the_probe() {
        let alias = "identity-fold";
        crate::pi_install::set_recovery_node_for_test(Some(alias), "/trusted/node");
        let record = identity_record(alias, 501, 500, "worker");
        let (core, calls) = identity_core(alias, record.clone(), move |params| {
            assert_eq!(params["on"], alias);
            assert_eq!(params["argv"], json!(["/trusted/node", "-e", IDENTITY_PROBE, "--", "501", "500"]));
            Ok(json!({"code":0,"timed_out":false,"stdout":encoded(r#"{"state":"live"}"#)}))
        });
        assert_eq!(
            identity_proof_for_record(&core, "identity-fold/t9", record.clone(), agents::now_ms() + 5000).unwrap(),
            json!({"state":"live","terminal":"identity-fold/t9","pid":501,"session":"worker","brokerPid":500})
        );
        let methods: Vec<_> = calls.lock().unwrap().iter().filter_map(|call| call["method"].as_str().map(str::to_owned)).collect();
        assert_eq!(methods, ["machine.list", "machine.exec"]);

        let mut changed = record;
        changed["labels"]["herdr.pi"] = json!({"version":1,"pid":501,"session":"worker","rpcOwner":499}).to_string().into();
        let (core, calls) = identity_core(alias, identity_record(alias, 501, 500, "worker"), |_| panic!("must not probe mismatch"));
        assert_eq!(identity_proof_for_record(&core, "identity-fold/t9", changed, agents::now_ms() + 5000).unwrap(), json!({"state":"not-live","reason":"mismatch"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));

        let alias = "identity-late";
        crate::pi_install::set_recovery_node_for_test(Some(alias), "/trusted/node");
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = calls.clone();
        let record = identity_record(alias, 501, 500, "worker");
        let alias_name = alias.to_owned();
        let core = crate::hc::test_rpc_with_hello(
            json!({"core":{"id":"local-id","name":"local-name"}}),
            move |request| {
                let method = request["method"].as_str().unwrap_or_default();
                seen.lock().unwrap().push(json!({"method":method,"params":request["params"].clone()}));
                match method {
                    "machine.list" => Ok(json!({"machines":[{"name":alias_name,"id":format!("{alias_name}-id")}]})),
                    "terminal.get" => { std::thread::sleep(Duration::from_millis(60)); Ok(record.clone()) },
                    "machine.exec" => panic!("must not probe after the admitted deadline"),
                    _ => Err(json!({"code":"unknown_method","message":"unexpected"})),
                }
            },
        );
        let deadline = agents::now_ms() + 20;
        assert_eq!(identity_proof(&core, &json!({"terminal":"identity-late/t9"}), deadline).unwrap(), json!({"state":"unavailable","reason":"deadline"}));
        assert!(calls.lock().unwrap().iter().all(|call| call["method"] != "machine.exec"));
    }

    #[test]
    fn refuses_descendants_and_existing_loops_even_across_aliases() {
        let a = id("t1", "a");
        let b = id("peer/t1", "b");
        assert!(ensure_safe_chain(&a, &b, |_| Ok(Some(a.clone()))).is_err());
        assert!(ensure_safe_chain(&a, &b, |_| Ok(Some(b.clone()))).is_err());
        let c = id("third/t1", "c");
        let mut read = Vec::new();
        let failure = ensure_safe_chain(&a, &b, |current| {
            read.push(current.clone());
            if current == &b { Ok(Some(c.clone())) } else { Err("offline".into()) }
        });
        assert_eq!(failure.unwrap_err(), "offline");
        assert_eq!(read, [b.clone(), c]);
        assert!(ensure_safe_chain(&a, &b, |_| Ok(None)).is_ok());
    }
}
