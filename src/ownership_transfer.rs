//! One App commit gate for ownership writes and automatic report admission.
mod delivery;
mod legacy;

use crate::agents;
use crate::hc::{self, Core};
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
static GATE: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DropRequest {
    request_id: String,
    target: Identity,
    owner: Identity,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Attempt {
    origin: String,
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

fn get_doc(core: &Core, key: &DocKey) -> Result<Value, String> {
    core.call_timeout("doc.get", key.args(), READ_TIMEOUT)
        .map_err(|e| format!("Cannot read ownership on its root Core: {e:#}"))
}

fn get_record(core: &Core, terminal: &str) -> Result<Value, String> {
    get_record_raw(core, terminal).map_err(|e| format!("Cannot inspect {terminal}: {e:#}"))
}

fn get_record_raw(core: &Core, terminal: &str) -> anyhow::Result<Value> {
    core.terminal_get_timeout(
        terminal,
        &[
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
    )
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

fn reconcile(core: &Core) -> Result<Option<Attempt>, String> {
    let Some(attempt) = load_attempt()? else {
        return Ok(None);
    };
    if core.hello["core"]["id"] != attempt.origin { return Ok(Some(attempt)); }
    let Ok(doc) = get_doc(core, &attempt.key) else {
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
    let attempt = Attempt { origin, key, base, marker };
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
        _ => match get_doc(core, &attempt.key) {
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
        let edge = read_edge(core, &id.terminal)?;
        pi_identity(&edge.record, id)?;
        if !edge.stored()["pending"].is_null() {
            return Err(
                "An agent in the ownership chain is moving; try again once it settles".into(),
            );
        }
        Ok(edge.owner)
    })
}

fn probe(core: &Core, id: &Identity, record: &Value) -> Result<(), String> {
    let pi = pi_identity(record, id)?;
    if !crate::app_mailbox::coordinates_ownership(record) {
        return Err(format!("{} is not ready to receive ownership changes from this App", id.terminal));
    }
    if pi["ownershipEvents"] != 1 {
        return Err(format!(
            "Reload {} with current Pi Agent IDE and Herdr Workflow enabled",
            id.terminal
        ));
    }
    match record["state"].as_str() {
        Some("asleep") => Ok(()),
        Some("live") if current_identity(record, &pi) => {
            let reply = send_event(
                core,
                id,
                record,
                json!({"version":1,"kind":"probe","recipient":id}),
            )?;
            if reply["state"] == "ready" {
                Ok(())
            } else {
                Err(format!(
                    "Ownership delivery is not ready in {}",
                    id.terminal
                ))
            }
        }
        _ => Err(format!(
            "{} is not a running or sleeping Pi session",
            id.terminal
        )),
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

fn replica_provenance(core: &Core, edge: &Edge, target: &Identity) -> Result<bool, String> {
    let launch = |record: &Value| {
        let pi = agents::pi_label(record).unwrap_or_default();
        pi["helperSession"]
            .as_str()
            .is_none_or(|session| session == target.session)
            && record["labels"]["herdr.relation"] == "replica"
    };
    if edge.root == target.terminal {
        return Ok(launch(&edge.record) || edge.stored()["launchRelation"] == "replica");
    }
    if let Some(relation) = edge.stored().get("launchRelation") {
        return Ok(relation == "replica");
    }
    let original =
        get_record(core, &edge.root).map_err(|_| "Cannot verify the original helper type")?;
    pi_identity(&original, target).map_err(|_| "Cannot verify the original helper type")?;
    Ok(launch(&original))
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

fn reparent_locked(core: &Core, request: &DropRequest) -> Result<Value, Failure> {
    if !doc_listing_supported(core) {
        return Err("The Core must support ownership delivery recovery before an agent can move".into());
    }
    validate_identity(&request.target)?;
    validate_identity(&request.owner)?;
    if !valid_user_id(&request.request_id) {
        return Err("A valid drop request ID is required".into());
    }
    if relations::address(&request.target.terminal)?.0
        != relations::address(&request.owner.terminal)?.0
    {
        return Err("Ownership can only change between Pi agents on the same machine".into());
    }
    if request.target == request.owner {
        return Err("An agent cannot own itself".into());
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
    let owner_record = get_record(core, &request.owner.terminal)?;
    pi_identity(&owner_record, &request.owner)?;
    if edge.owner.as_ref() == Some(&request.owner) {
        return Ok(json!({"state":"unchanged"}));
    }
    if !edge.stored()["pending"].is_null() {
        return Err("The helper is moving; try again once it settles".into());
    }
    if replica_provenance(core, &edge, &request.target)? {
        return Err("A replica cannot be re-parented".into());
    }
    probe(core, &request.target, &edge.record)?;
    probe(core, &request.owner, &owner_record)?;
    let previous = edge.owner.as_ref().map(|old| {
        // An unavailable machine is not evidence that an older watch stopped.
        // On a reachable Core a missing terminal or a replaced session is final
        // for this identity, and cannot admit a report for it.
        match get_record_raw(core, &old.terminal) {
            Ok(record) if pi_identity(&record, old).is_ok()
                && record["state"] != "finished" => {
                probe(core, old, &record)?;
                Ok(Some((old, record)))
            }
            Ok(_) => Ok(None),
            Err(error) if hc::error_kind(&error) == Some("not_found") => Ok(None),
            Err(error) => Err(format!("Cannot verify the previous owner: {error:#}")),
        }
    }).transpose()?.flatten();

    let mut pending = delivery::unresolved(core, &edge)?;
    if pending.len() >= MAX_INTENTS {
        return Err("Too many ownership notices are still pending for this agent".into());
    }
    let info = snapshot(core, &edge, request);
    check_graph(core, &request.target, &request.owner)?;
    let fresh = read_edge(core, &request.target.terminal)?;
    if fresh.key != edge.key || fresh.doc != edge.doc || fresh.owner != edge.owner {
        return Err("Ownership changed; try the drop again.".into());
    }
    verify_pi_unchanged(core, &request.target, &edge.record)?;
    verify_pi_unchanged(core, &request.owner, &owner_record)?;
    if let Some((old, record)) = previous { verify_pi_unchanged(core, old, &record)?; }

    let v2 = edge.stored()["version"] == 2;
    let mut next = if v2 {
        edge.stored().clone()
    } else {
        json!({"version":1})
    };
    next["targetSession"] = json!(request.target.session);
    next["owner"] = json!(request.owner);
    next["relation"] = json!("tamed");
    if v2 {
        next["ownerRevision"] = json!(
            edge.revision()
                .checked_add(1)
                .ok_or("Ownership revision exhausted")?
        );
    }
    // A Core can choose a version above 1 for the first write, after deletions.
    // The intent with no revision refers to its own enclosing write until a later
    // mutation materializes that revision from the predecessor document.
    let revision = if v2 {
        next["ownerRevision"].as_u64()
    } else {
        (edge.base() != 0)
            .then(|| edge.base().checked_add(1))
            .flatten()
    };
    let intent = delivery::Intent::new(request.clone(), edge.owner.clone(), info, revision);
    pending.push(intent);
    next[INTENTS] = json!(pending);
    let marker = format!(
        "drop:{}",
        fingerprint(&[
            &request.request_id,
            &request.target.session,
            &request.owner.terminal,
            &request.owner.session
        ])
    );
    let base = edge.base();
    let key = edge.key;
    let result = commit(core, key.clone(), base, marker, next);
    if matches!(result, Ok(_) | Err(WriteFailure::Unknown)) {
        delivery::enqueue(key);
    }
    match result {
        Ok(_) => Ok(json!({"state":"committed"})),
        Err(WriteFailure::Conflict) => Err("Ownership changed; try the drop again.".into()),
        Err(WriteFailure::Refused(reason)) => Err(reason.into()),
        Err(WriteFailure::Unknown) => Err(unknown(
            "Ownership may have changed. The App will reconcile this drop before allowing another move.",
        )),
    }
}

fn verify_pi_unchanged(core: &Core, id: &Identity, before: &Value) -> Result<(), String> {
    let record = get_record(core, &id.terminal)?;
    let pi = pi_identity(&record, id)?;
    if pi["ownershipEvents"] != 1
        || !crate::app_mailbox::coordinates_ownership(&record)
        || agents::pi_label(before)
            .is_none_or(|previous| pi["pid"] != previous["pid"] || pi["token"] != previous["token"])
        || (record["state"] != "asleep" && !current_identity(&record, &pi))
    {
        return Err(format!(
            "{} changed during the drop; try again",
            id.terminal
        ));
    }
    Ok(())
}

pub(crate) fn reparent(core: &Core, input: Value) -> Value {
    let result = serde_json::from_value::<DropRequest>(input)
        .map_err(|_| Failure::from("A drop needs a request ID and two exact Pi identities"))
        .and_then(|request| {
            let _gate = GATE
                .lock()
                .map_err(|_| unknown("Ownership coordinator unavailable"))?;
            reparent_locked(core, &request)
        });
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

    #[test]
    fn lost_reply_needs_a_marker_or_a_version_that_excludes_the_write() {
        let attempt = Attempt { origin: "app-core".into(), key: DocKey::from_root("peer/t1").unwrap(), base: 0, marker: "move-1".into() };
        assert_eq!(observe_attempt(&json!({"version":0,"value":null}), &attempt), ObservedAttempt::Unconfirmed);
        assert_eq!(observe_attempt(&json!({"version":9,"value":{MARKER:"other"}}), &attempt), ObservedAttempt::CannotLand);
        assert_eq!(observe_attempt(&json!({"version":9,"value":{MARKER:"move-1"}}), &attempt), ObservedAttempt::Committed);
    }

    #[test]
    fn refuses_descendants_and_existing_loops_even_across_aliases() {
        let a = id("t1", "a");
        let b = id("peer/t1", "b");
        assert!(ensure_safe_chain(&a, &b, |_| Ok(Some(a.clone()))).is_err());
        assert!(ensure_safe_chain(&a, &b, |_| Ok(Some(b.clone()))).is_err());
        assert!(ensure_safe_chain(&a, &b, |_| Err("offline".into())).is_err());
        assert!(ensure_safe_chain(&a, &b, |_| Ok(None)).is_ok());
    }
}
