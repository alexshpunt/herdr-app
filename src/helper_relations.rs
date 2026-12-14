//! Read helper ownership without confusing immutable launch labels with later claims.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn identity(value: &Value) -> bool {
    ["terminal", "session"].iter().all(|k| {
        value
            .get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    })
}

pub(crate) fn label(record: &Value, key: &str) -> Result<Option<Value>, String> {
    match record.pointer(&format!("/labels/{key}")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => serde_json::from_str(raw)
            .map(Some)
            .map_err(|_| format!("invalid {key} label")),
        _ => Err(format!("invalid {key} label")),
    }
}
/// Core label that marks a headless agent: its Pi has no tool that reaches the user.
pub(crate) const HEADLESS_LABEL: &str = "herdr.headless";
/// Environment variable the mark sets in the headless agent's Pi.
pub(crate) const HEADLESS_ENV: &str = "HERDR_HEADLESS";

/// Whether a terminal record carries the headless mark.
pub(crate) fn is_headless(record: &Value) -> bool {
    record.pointer(&format!("/labels/{HEADLESS_LABEL}")).and_then(Value::as_str) == Some("true")
}

/// Only a live, verified GUI v2 route can choose RPC for a new owned helper.
pub(crate) fn uses_gui_v2(record: &Value) -> bool {
    record["labels"]["herdr.view"] == "gui-v2"
        && record["labels"]["herdr.rpc.transition"].as_str().is_none_or(str::is_empty)
        && crate::agents::rpc_pane(record).is_some()
}

/// Settle a helper launch's mark from its owner binding (the caller's `askUser`, which is spent here)
/// and the launching terminal's record. The App decides at launch: the caller said `askUser: false`,
/// or the launching terminal is itself headless, whatever the caller said. A missing `askUser` and
/// `askUser: true` leave a visible caller's helper visible.
pub(crate) fn bind_headless(owner: &mut Value, caller: Option<&Value>) {
    let headless = owner["askUser"] == false || owner["headless"] == true || caller.is_some_and(is_headless);
    if let Some(fields) = owner.as_object_mut() {
        fields.remove("askUser");
        if headless { fields.insert("headless".into(), json!(true)); }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct Identity {
    pub terminal: String,
    pub session: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct DocKey {
    pub machine: String,
    pub name: String,
}

impl DocKey {
    pub fn from_root(root: &str) -> Result<Self, String> {
        let (machine, name) = document_key(root)?;
        Ok(Self { machine, name })
    }

    pub fn args(&self) -> Value {
        json!({"name":self.name, "on":(!self.machine.is_empty()).then_some(&self.machine)})
    }
}

fn stored_owner(stored: &Value) -> Result<&Value, String> {
    let owner = stored.get("owner").ok_or("missing ownership owner")?;
    if !owner.is_null() && !identity(owner) {
        return Err("invalid ownership owner".into());
    }
    Ok(owner)
}

fn valid_binding(value: &Value, field: &str) -> bool {
    value.is_null()
        || (value["operationId"].as_str().is_some_and(|s| !s.is_empty())
            && value[field].as_str().is_some_and(|s| address(s).is_ok())
            && value["tokenHash"].as_str().is_some_and(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            }))
}

pub(crate) fn validate_document(doc: &Value) -> Result<(), String> {
    let revision = doc["version"]
        .as_u64()
        .ok_or("invalid ownership revision")?;
    let stored = doc.get("value").ok_or("missing ownership value")?;
    if revision == 0 || stored.is_null() {
        return if revision == 0 && stored.is_null() {
            Ok(())
        } else {
            Err("invalid empty ownership document".into())
        };
    }
    if stored["targetSession"].as_str().is_none_or(str::is_empty) {
        return Err("invalid ownership target".into());
    }
    stored_owner(stored)?;
    match stored["version"].as_u64() {
        Some(1) => Ok(()),
        Some(2)
            if stored["ownerRevision"].as_u64().is_some()
                && stored["active"]
                    .as_str()
                    .is_some_and(|s| address(s).is_ok())
                && stored
                    .get("pending")
                    .is_some_and(|v| valid_binding(v, "source"))
                && stored
                    .get("arrival")
                    .is_some_and(|v| valid_binding(v, "terminal")) =>
        {
            Ok(())
        }
        _ => Err("invalid ownership document".into()),
    }
}

pub(crate) fn revision(doc: &Value) -> u64 {
    doc["value"]["ownerRevision"].as_u64().unwrap_or_else(|| {
        doc["version"]
            .as_u64()
            .expect("validated ownership document")
    })
}

fn lineage(record: &Value) -> Result<Option<Value>, String> {
    let lineage = label(record, "herdr.helper-root")?;
    if lineage.as_ref().is_some_and(|v| {
        v["root"].as_str().is_none_or(|s| address(s).is_err())
            || v["session"].as_str().is_none_or(str::is_empty)
            || v["operationId"].as_str().is_none_or(str::is_empty)
    }) {
        return Err("invalid helper lineage".into());
    }
    let pi = crate::agents::pi_label(record);
    Ok(lineage.filter(|v| pi.as_ref().is_some_and(|pi| v["session"] == pi["session"])))
}

pub(crate) fn root(terminal: &str, record: &Value) -> Result<String, String> {
    Ok(lineage(record)?
        .and_then(|v| v["root"].as_str().map(str::to_owned))
        .unwrap_or_else(|| terminal.to_owned()))
}

pub(crate) fn resolve(terminal: &str, record: &Value, doc: &Value) -> Result<Value, String> {
    let stored = &doc["value"];
    if let Some(lineage) = lineage(record)? {
        if stored["version"] != 2
            || stored["active"] != terminal
            || stored["targetSession"] != lineage["session"]
            || stored["arrival"]["terminal"] != terminal
            || stored["arrival"]["operationId"] != lineage["operationId"]
        {
            return Err("Helper lineage is not the committed active route".into());
        }
    } else if stored["version"] == 2 && stored["active"] != terminal {
        return Err("The helper moved to another terminal".into());
    }
    normalize(record, doc)
}

fn normalize(record: &Value, doc: &Value) -> Result<Value, String> {
    validate_document(doc)?;
    let stored = &doc["value"];
    let pi = label(record, "herdr.pi")?;
    let initial = label(record, "herdr.helper-owner")?;
    if initial.as_ref().is_some_and(|v| !identity(v)) {
        return Err("invalid initial owner".into());
    }
    let state = record["state"].as_str().ok_or("missing terminal state")?;
    if state == "live" && pi.is_none() {
        return Ok(json!({"pending":true}));
    }
    let session = pi
        .as_ref()
        .and_then(|v| v.get("session"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let early = state == "finished" && pi.is_none() && initial.is_some();
    if !early {
        let valid_pi = pi.as_ref().is_some_and(|v| {
            v.get("version").and_then(Value::as_u64) == Some(1)
                && v.get("pid").and_then(Value::as_u64).is_some_and(|p| p > 0)
        }) && session.is_some();
        if !valid_pi {
            return Err("target Pi identity is not available".into());
        }
        if state == "live" {
            let pid = pi.as_ref().and_then(|p| p.get("pid"));
            if record.get("pid") != pid
                && record.pointer("/foreground/pid") != pid
                && crate::agents::rpc_pane(record).is_none()
            {
                // A kept terminal can recover into a shell after Pi exits. Use
                // the same exit evidence as agent summaries, while retaining
                // the ended session's CAS ownership and rejecting ambiguity.
                if crate::agents::summary("", record, None)["exited"] != true {
                    return Err("target Pi identity is stale".into());
                }
            }
        } else if !matches!(state, "finished" | "asleep" | "waking") {
            return Err("target terminal is not available".into());
        }
    }
    let initial = initial.filter(|_| {
        pi.as_ref()
            .and_then(|p| p.get("helperSession"))
            .and_then(Value::as_str)
            .is_none_or(|s| Some(s) == session)
    });
    let launch_kind = record["labels"]["herdr.relation"]
        .as_str()
        .filter(|s| matches!(*s, "subagent" | "replica"));
    let (owner, kind) = if stored.is_null() {
        (initial, launch_kind)
    } else {
        if early {
            return Err("invalid ownership document".into());
        }
        let owner = &stored["owner"];
        if stored["targetSession"].as_str() != session || owner.is_null() {
            (None, None)
        } else {
            let kind = if stored["version"] == 1 {
                Some("tamed")
            } else {
                stored["relation"].as_str().or(launch_kind)
            };
            (Some(owner.clone()), kind)
        }
    };
    Ok(match owner {
        Some(owner) => {
            json!({"owner":owner["terminal"], "ownerSession":owner["session"], "kind":kind})
        }
        None => json!({"owner":null, "ownerSession":null, "kind":null}),
    })
}

/// A normalized current kind can be "tamed" even for an original replica.
pub(crate) fn launch_relation(
    terminal: &str,
    record: &Value,
    doc: &Value,
) -> Result<Option<&'static str>, String> {
    let pi = crate::agents::pi_label(record).ok_or("Missing Pi launch identity")?;
    let first_session = pi["helperSession"]
        .as_str()
        .is_none_or(|first| pi["session"] == first);
    let inherited = lineage(record)?.filter(|root| root["root"] != terminal);
    let value = if inherited.is_some() {
        // Only a committed v2 route can prove the first session's provenance at
        // a different terminal. A missing field is not an independent launch.
        doc["value"]
            .get("launchRelation")
            .ok_or("Cannot verify the original helper type")?
    } else if first_session {
        &record["labels"]["herdr.relation"]
    } else {
        &Value::Null
    };
    match value {
        Value::Null => Ok(None),
        Value::String(kind) if kind == "replica" => Ok(Some("replica")),
        Value::String(kind) if kind == "subagent" => Ok(Some("subagent")),
        _ => Err("Cannot verify the original helper type".into()),
    }
}

fn normalize_read(
    terminal: &str,
    before: &Value,
    after: &Value,
    doc: &Value,
) -> Result<Value, String> {
    if observation(before) != observation(after) {
        return Ok(json!({"pending":true}));
    }
    resolve(terminal, after, doc)
}

pub(crate) fn address(terminal: &str) -> Result<(Option<&str>, &str), String> {
    let (on, id) = terminal
        .split_once('/')
        .map_or((None, terminal), |(m, id)| (Some(m), id));
    if on.is_some_and(|m| m.is_empty() || m.chars().any(char::is_whitespace))
        || !id.starts_with('t')
        || id.len() < 2
        || !id[1..].chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err("invalid terminal address".into());
    }
    Ok((on, id))
}

// One worker handles each machine at a time. A disconnected machine therefore
// cannot occupy every worker with its own terminals and delay healthy machines.
const READ_WORKERS: usize = 16;
const READ_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

fn read_batch<F>(terminals: &[String], budget: std::time::Duration, read_one: F) -> Value
where
    F: Fn(&str, std::time::Instant) -> Result<Value, String> + Sync,
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    let deadline = std::time::Instant::now() + budget;
    let mut groups: Vec<Vec<&str>> = Vec::new();
    let mut by_machine = std::collections::HashMap::new();
    for terminal in terminals {
        let machine = terminal.split_once('/').map_or("", |(machine, _)| machine);
        let group = *by_machine.entry(machine).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[group].push(terminal);
    }
    // Reserve a share of the budget for each wave of machines, so a full
    // wave of unreachable cores cannot starve the machines queued behind it.
    let waves = groups.len().div_ceil(READ_WORKERS).max(1);
    let group_budget = budget / waves as u32;
    let next = AtomicUsize::new(0);
    let results = std::sync::Mutex::new(serde_json::Map::new());
    std::thread::scope(|scope| {
        for _ in 0..groups.len().min(READ_WORKERS) {
            let read_one = &read_one;
            let groups = &groups;
            let next = &next;
            let results = &results;
            scope.spawn(move || {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(group) = groups.get(index) else {
                        break;
                    };
                    let group_deadline = deadline.min(std::time::Instant::now() + group_budget);
                    for terminal in group {
                        let result = if std::time::Instant::now() >= group_deadline {
                            Err("ownership read deadline exceeded".to_owned())
                        } else {
                            read_one(terminal, group_deadline)
                        };
                        results.lock().unwrap().insert(
                            (*terminal).to_owned(),
                            match result {
                                Ok(value) => value,
                                Err(error) => json!({"error":error}),
                            },
                        );
                    }
                }
            });
        }
    });
    Value::Object(results.into_inner().unwrap())
}

fn document_key(terminal: &str) -> Result<(String, String), String> {
    let (on, id) = address(terminal)?;
    let name = format!("ho.{:x}", Sha256::digest(id.as_bytes()));
    Ok((on.unwrap_or_default().to_owned(), name[..31].to_owned()))
}

/// Only facts that change which Pi session may own or be owned by this terminal.
pub fn observation(record: &Value) -> Value {
    let labels = &record["labels"];
    let pi = crate::agents::pi_label(record).unwrap_or_default();
    let live = record["state"] == "live";
    // A snapshot can carry App-only crash evidence that terminal.get never
    // returns. Compare the same core facts on both sides of the read.
    let exited = if record.get(crate::agents::PI_CRASH).is_some() {
        let mut core_record = record.clone();
        core_record
            .as_object_mut()
            .expect("a record with a crash field is an object")
            .remove(crate::agents::PI_CRASH);
        crate::agents::summary("", &core_record, None)["exited"].clone()
    } else {
        crate::agents::summary("", record, None)["exited"].clone()
    };
    json!([
        record["state"],
        live.then(|| &record["pid"]),
        live.then(|| &record["foreground"]["pid"]),
        !labels["herdr.pi"].is_null(),
        pi["version"],
        pi["pid"],
        pi["session"],
        pi["helperSession"],
        labels["herdr.helper-owner"],
        labels["herdr.relation"],
        exited,
        labels["herdr.helper-root"],
        lineage(record)
            .ok()
            .flatten()
            .map(|value| value["root"].clone()),
    ])
}

const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(60);
// Several observations can temporarily point at a single root during a handoff.
type Docs = std::collections::HashMap<(DocKey, String), Entry>;

#[derive(Default)]
pub struct Cache {
    entries: std::sync::Mutex<Docs>,
    next: std::sync::atomic::AtomicU64,
}

struct Entry {
    observation: Value,
    started: std::time::Instant,
    ticket: u64,
    result: Option<Value>,
}

impl Cache {
    pub fn invalidate(&self, machine: String, name: String) -> bool {
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|(key, _), _| key.machine != machine || key.name != name);
        entries.len() != before
    }

    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    fn observed(
        &self,
        terminal: &str,
        observation: Option<&Value>,
        now: std::time::Instant,
        fresh: bool,
        read: impl FnOnce() -> Result<Value, String>,
    ) -> Result<Value, String> {
        let Some(observation) = observation else {
            return read();
        };
        let key = (
            DocKey::from_root(observation[12].as_str().unwrap_or(terminal))?,
            terminal.to_owned(),
        );
        let ticket = {
            let mut entries = self.entries.lock().unwrap();
            if !fresh
                && let Some(entry) = entries.get(&key)
                && &entry.observation == observation
                && now.saturating_duration_since(entry.started) < MAX_AGE
                && let Some(result) = &entry.result
            {
                return Ok(result.clone());
            }
            // Bound obsolete addresses in a long-lived App. An evicted read
            // still completes but cannot fill a replacement slot.
            if entries.len() >= 4096 {
                entries.retain(|_, entry| now.saturating_duration_since(entry.started) < MAX_AGE);
                if entries.len() >= 4096 {
                    entries.clear();
                }
            }
            let ticket = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            entries.insert(
                key.clone(),
                Entry {
                    observation: observation.clone(),
                    started: now,
                    ticket,
                    result: None,
                },
            );
            ticket
        };
        let result = read();
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.get_mut(&key).filter(|entry| entry.ticket == ticket) else {
            // A document event came in during the read; don't publish an
            // answer that may already describe the previous owner.
            return Ok(json!({"pending":true}));
        };
        if let Ok(value) = &result
            && value["pending"] != true
        {
            entry.result = Some(value.clone());
        }
        result
    }

    pub fn read(
        &self,
        core: &crate::hc::Core,
        terminals: &[String],
        observations: &std::collections::HashMap<String, Value>,
    ) -> Value {
        self.read_with_freshness(core, terminals, observations, false)
    }

    pub(crate) fn read_with_freshness(
        &self,
        core: &crate::hc::Core,
        terminals: &[String],
        observations: &std::collections::HashMap<String, Value>,
        fresh: bool,
    ) -> Value {
        read_batch(terminals, READ_BUDGET, |terminal, deadline| {
            self.observed(
                terminal,
                observations.get(terminal),
                std::time::Instant::now(),
                fresh,
                || read_one(core, terminal, deadline, observations.get(terminal)),
            )
        })
    }
}

fn read_one(
    core: &crate::hc::Core,
    terminal: &str,
    deadline: std::time::Instant,
    expected: Option<&Value>,
) -> Result<Value, String> {
    let remaining = || {
        deadline
            .checked_duration_since(std::time::Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "ownership read deadline exceeded".to_owned())
    };
    let record = || {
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
            remaining()?,
        )
        .map_err(|e| e.to_string())
    };
    let before = record()?;
    if expected.is_some_and(|expected| &observation(&before) != expected) {
        return Ok(json!({"pending":true}));
    }
    let key = DocKey::from_root(&root(terminal, &before)?)?;
    let doc = core
        .call_timeout("doc.get", key.args(), remaining()?)
        .map_err(|e| e.to_string())?;
    let after = record()?;
    let mut normalized = normalize_read(terminal, &before, &after, &doc)?;
    if normalized["pending"] != true
        && let Ok(kind) = launch_relation(terminal, &after, &doc)
        && let Some(pi) = crate::agents::pi_label(&after)
    {
        normalized["launchRelation"] = json!(kind);
        normalized["targetSession"] = pi["session"].clone();
        normalized["revision"] = json!(revision(&doc));
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> Value {
        json!({"state":"live","pid":42,"labels":{"herdr.pi":json!({"version":1,"pid":42,"session":"s1","helperSession":"s1"}).to_string(),"herdr.helper-owner":json!({"terminal":"workstation/t1","session":"owner"}).to_string(),"herdr.relation":"replica"}})
    }
    #[test]
    fn original_replica_cannot_be_mistaken_for_a_tamed_or_independent_session() {
        let doc = json!({"version":4,"value":{
            "version":1,"targetSession":"s1",
            "owner":{"terminal":"t8","session":"owner"},"relation":"tamed"
        }});
        let mut original = record();
        assert_eq!(
            launch_relation("t1", &original, &doc).unwrap(),
            Some("replica")
        );
        original["labels"]["herdr.pi"] = json!(
            json!({
                "version":1,"pid":42,"session":"different","helperSession":"s1"
            })
            .to_string()
        );
        assert_eq!(launch_relation("t1", &original, &doc).unwrap(), None);

        let mut arrived = record();
        arrived["labels"]
            .as_object_mut()
            .unwrap()
            .remove("herdr.relation");
        arrived["labels"]["herdr.helper-root"] = json!(
            json!({
                "root":"t1","session":"s1","operationId":"step"
            })
            .to_string()
        );
        let mut moved = json!({"version":5,"value":{
            "version":2,"targetSession":"s1","owner":null,"relation":null,
            "launchRelation":"replica","active":"t2","ownerRevision":4,"pending":null,
            "arrival":{"terminal":"t2","operationId":"step","tokenHash":"0".repeat(64)}
        }});
        assert_eq!(
            resolve("t2", &arrived, &moved).unwrap()["owner"],
            Value::Null
        );
        assert_eq!(
            launch_relation("t2", &arrived, &moved).unwrap(),
            Some("replica")
        );
        moved["value"]
            .as_object_mut()
            .unwrap()
            .remove("launchRelation");
        assert!(launch_relation("t2", &arrived, &moved).is_err());
    }

    #[test]
    fn only_a_changed_identity_or_its_own_document_refreshes_ownership() {
        let cache = Cache::default();
        let now = std::time::Instant::now();
        let first = observation(&record());
        let target = "remote/t1";
        let fetch = |owner: &'static str| move || Ok(json!({"owner":owner}));
        assert_eq!(
            cache
                .observed(target, Some(&first), now, false, fetch("remote/t2"))
                .unwrap()["owner"],
            "remote/t2"
        );

        let (machine, name) = document_key(target).unwrap();
        assert!(!cache.invalidate("other".into(), name.clone()));
        assert!(!cache.invalidate(machine.clone(), "ho.mailbox".into()));
        let mut unrelated = record();
        unrelated["labels"]["herdr.composer.state"] = json!("new draft");
        assert_eq!(
            cache
                .observed(target, Some(&observation(&unrelated)), now, false, || panic!(
                    "cache hit"
                ))
                .unwrap()["owner"],
            "remote/t2"
        );

        assert!(cache.invalidate(machine, name));
        assert_eq!(
            cache
                .observed(target, Some(&first), now, false, fetch("remote/t3"))
                .unwrap()["owner"],
            "remote/t3"
        );
        let mut changed = record();
        changed["foreground"]["pid"] = json!(50);
        let second = observation(&changed);
        assert_eq!(
            cache
                .observed(target, Some(&second), now, false, fetch("remote/t4"))
                .unwrap()["owner"],
            "remote/t4"
        );
        assert_eq!(
            cache
                .observed(target, Some(&second), now + MAX_AGE, false, fetch("remote/t5"))
                .unwrap()["owner"],
            "remote/t5"
        );
    }

    #[test]
    fn fresh_ownership_reads_the_core_even_when_the_observation_has_not_changed() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let released = Arc::new(AtomicBool::new(false));
        let identity_changed = Arc::new(AtomicBool::new(false));
        let core = crate::hc::test_rpc({
            let released = released.clone();
            let identity_changed = identity_changed.clone();
            move |request| match request["method"].as_str() {
                Some("terminal.get") => {
                    let mut record = record();
                    if identity_changed.load(Ordering::SeqCst) {
                        record["pid"] = json!(43);
                    }
                    Ok(record)
                }
                Some("doc.get") if released.load(Ordering::SeqCst) => Ok(json!({
                    "version": 2, "value": {"version": 1, "targetSession": "s1", "owner": null}
                })),
                Some("doc.get") => Ok(json!({"version": 0, "value": null})),
                _ => panic!("unexpected request: {request}"),
            }
        });
        let cache = Cache::default();
        let terminals = ["t1".to_owned()];
        let observations = [("t1".to_owned(), observation(&record()))].into();
        let read = |fresh| {
            cache.read_with_freshness(&core, &terminals, &observations, fresh)["t1"].clone()
        };

        let launch = read(false);
        assert_eq!(launch["owner"], "workstation/t1");
        assert_eq!(launch["revision"], 0);
        released.store(true, Ordering::SeqCst);
        // No document event has arrived yet; a render can keep its cached row.
        assert_eq!(read(false), launch);
        let verified = read(true);
        assert_eq!(verified["owner"], Value::Null);
        assert_eq!(verified["targetSession"], "s1");
        assert_eq!(verified["revision"], 2);
        identity_changed.store(true, Ordering::SeqCst);
        assert_eq!(read(true), json!({"pending": true}));
    }

    #[test]
    fn injected_crash_information_does_not_make_core_ownership_reads_permanently_pending() {
        let mut core = record();
        core["foreground"]["pid"] = json!(50);
        core["status"]["state"] = json!("working");
        core["pid"] = json!(50);
        let mut snapshot = core.clone();
        snapshot[crate::agents::PI_CRASH] = json!({"pid":42,"session":"s1","signal":9});
        assert_eq!(observation(&snapshot), observation(&core));
    }

    #[test]
    fn invalid_pi_labels_do_not_reuse_an_answer_for_an_unlabelled_helper() {
        let mut absent = record();
        absent["state"] = json!("finished");
        absent["labels"].as_object_mut().unwrap().remove("herdr.pi");
        let mut malformed = absent.clone();
        malformed["labels"]["herdr.pi"] = json!("malformed");
        assert_ne!(observation(&absent), observation(&malformed));
    }

    #[test]
    fn an_invalidated_ownership_read_cannot_repopulate_the_cache() {
        for fresh in [false, true] {
            let cache = Cache::default();
            let key = document_key("t1").unwrap();
            let now = std::time::Instant::now();
            let observation = observation(&record());
            let result = cache
                .observed("t1", Some(&observation), now, fresh, || {
                    assert!(cache.invalidate(key.0, key.1));
                    Ok(json!({"owner":"t2"}))
                })
                .unwrap();
            assert_eq!(result, json!({"pending":true}));
            assert_eq!(
                cache
                    .observed("t1", Some(&observation), now, false, || Ok(json!({"owner":"t3"})))
                    .unwrap()["owner"],
                "t3"
            );
        }
    }

    #[test]
    fn disconnected_machine_does_not_hide_available_results() {
        let mut terminals: Vec<String> = (0..25).map(|i| format!("offline/t{i}")).collect();
        terminals.push("online/t1".to_owned());
        let results = read_batch(
            &terminals,
            std::time::Duration::from_millis(100),
            |terminal, deadline| {
                if terminal.starts_with("offline/") {
                    std::thread::sleep(
                        deadline.saturating_duration_since(std::time::Instant::now()),
                    );
                    Err("unreachable".to_owned())
                } else {
                    Ok(json!({"owner":"online/t2", "ownerSession":"session", "kind":"tamed"}))
                }
            },
        );
        assert_eq!(results["online/t1"]["owner"], "online/t2");
        for terminal in &terminals[..25] {
            assert!(results[terminal]["error"].is_string());
            assert!(results[terminal].get("owner").is_none());
        }
    }

    #[test]
    fn machine_waves_give_queued_machines_a_chance() {
        let mut terminals: Vec<String> = (0..READ_WORKERS)
            .map(|i| format!("offline{i}/t1"))
            .collect();
        terminals.push("online/t1".to_owned());
        let results = read_batch(
            &terminals,
            std::time::Duration::from_secs(1),
            |terminal, deadline| {
                if terminal.starts_with("offline") {
                    std::thread::sleep(
                        deadline.saturating_duration_since(std::time::Instant::now()),
                    );
                    Err("unreachable".to_owned())
                } else {
                    Ok(json!({"pending":true}))
                }
            },
        );
        assert_eq!(results["online/t1"], json!({"pending":true}));
        for terminal in &terminals[..READ_WORKERS] {
            assert!(results[terminal]["error"].is_string());
        }
    }
    #[test]
    fn normalizes_launch_claim_release_and_replacement() {
        let empty = json!({"version":0,"value":null});
        assert_eq!(
            normalize(&record(), &empty).unwrap(),
            json!({"owner":"workstation/t1","ownerSession":"owner","kind":"replica"})
        );
        let claimed = json!({"version":1,"value":{"version":1,"targetSession":"s1","owner":{"terminal":"workstation/t2","session":"s2"}}});
        assert_eq!(
            normalize(&record(), &claimed).unwrap(),
            json!({"owner":"workstation/t2","ownerSession":"s2","kind":"tamed"})
        );
        let mut released = claimed.clone();
        released["value"]["owner"] = Value::Null;
        assert_eq!(
            normalize(&record(), &released).unwrap(),
            json!({"owner":null,"ownerSession":null,"kind":null})
        );
        let mut stale = claimed;
        stale["value"]["targetSession"] = json!("old");
        assert_eq!(
            normalize(&record(), &stale).unwrap(),
            json!({"owner":null,"ownerSession":null,"kind":null})
        );
        assert!(normalize(&record(), &json!({"version":1,"value":{"owner":null}})).is_err());
    }
    #[test]
    fn sleeping_helpers_keep_their_session_ownership() {
        let empty = json!({"version":0,"value":null});
        let claimed = json!({"version":1,"value":{"version":1,"targetSession":"s1","owner":{"terminal":"workstation/t2","session":"s2"}}});
        let mut target = record();
        for state in ["asleep", "waking"] {
            target["state"] = json!(state);
            target["pid"] = Value::Null;
            assert_eq!(
                normalize(&target, &empty).unwrap(),
                json!({"owner":"workstation/t1","ownerSession":"owner","kind":"replica"})
            );
            assert_eq!(
                normalize(&target, &claimed).unwrap(),
                json!({"owner":"workstation/t2","ownerSession":"s2","kind":"tamed"})
            );
            let mut replaced = claimed.clone();
            replaced["value"]["targetSession"] = json!("old");
            assert!(normalize(&target, &replaced).unwrap()["owner"].is_null());
        }
    }
    #[test]
    fn recovered_shell_preserves_ended_helper_ownership_without_hiding_stale_identity() {
        let empty = json!({"version":0,"value":null});
        let mut recovered = record();
        recovered["pid"] = json!(99);
        recovered["foreground"] = json!({"pid":99,"name":"bash"});
        assert_eq!(
            normalize(&recovered, &empty).unwrap(),
            json!({"owner":"workstation/t1","ownerSession":"owner","kind":"replica"})
        );
        let released = json!({"version":1,"value":{"version":1,"targetSession":"s1","owner":null}});
        assert_eq!(
            normalize(&recovered, &released).unwrap()["owner"],
            Value::Null
        );
        let mut ambiguous = recovered.clone();
        ambiguous["foreground"]["pid"] = json!(100);
        assert!(normalize(&ambiguous, &empty).is_err());
        let mut corrupt = recovered;
        corrupt["labels"]["herdr.pi"] = json!("invalid JSON");
        assert!(normalize(&corrupt, &empty).is_err());
    }
    #[test]
    fn live_helper_waits_for_pi_identity_but_rejects_malformed_and_stale_identity() {
        let empty = json!({"version":0,"value":null});
        let mut starting = record();
        starting["labels"]
            .as_object_mut()
            .unwrap()
            .remove("herdr.pi");
        assert_eq!(
            normalize(&starting, &empty).unwrap(),
            json!({"pending":true})
        );

        let mut malformed = starting.clone();
        malformed["labels"]["herdr.pi"] = json!("not json");
        assert!(normalize(&malformed, &empty).is_err());
        malformed["labels"]["herdr.pi"] = json!({"version":1,"pid":42}).to_string().into();
        assert!(normalize(&malformed, &empty).is_err());

        let mut stale = record();
        stale["pid"] = json!(43);
        assert!(normalize(&stale, &empty).is_err());
    }

    #[test]
    fn changing_target_is_pending_instead_of_error_or_wrong_owner() {
        let before = record();
        let mut after = before.clone();
        after["labels"]["herdr.pi"] = json!({"version":1,"pid":42,"session":"s2"})
            .to_string()
            .into();
        assert_eq!(
            normalize_read("t1", &before, &after, &json!({"version":0,"value":null})).unwrap(),
            json!({"pending":true})
        );
        assert_eq!(
            normalize_read("t1", &before, &before, &json!({"version":0,"value":null})).unwrap(),
            json!({"owner":"workstation/t1","ownerSession":"owner","kind":"replica"})
        );
    }

    #[test]
    fn pending_identity_does_not_hide_corrupt_ownership() {
        let mut starting = record();
        starting["labels"]
            .as_object_mut()
            .unwrap()
            .remove("herdr.pi");
        for doc in [
            json!({"version": 1, "value": null}),
            json!({"version": 0, "value": {"owner": null}}),
            json!({"version": 1, "value": {"version": 1, "targetSession": "s1", "owner": {"terminal": "t1"}}}),
            json!({"version": 1, "value": {"version": 1, "owner": null}}),
        ] {
            assert!(normalize(&starting, &doc).is_err());
        }
        let stale = json!({"version": 1, "value": {"version": 1, "targetSession": "old", "owner": {"terminal": "workstation/t2", "session": "owner"}}});
        assert_eq!(
            normalize(&starting, &stale).unwrap(),
            json!({"pending": true})
        );
    }

    #[test]
    fn ownership_read_waits_for_each_relevant_record_change() {
        let before = record();
        let doc = json!({"version": 1, "value": {"version": 1, "targetSession": "s1", "owner": {"terminal": "workstation/t2", "session": "owner"}}});
        for (pointer, value) in [
            ("/state", json!("finished")),
            ("/pid", json!(43)),
            ("/foreground", json!({"pid": 43})),
            ("/labels/herdr.pi", json!("changed")),
            ("/labels/herdr.helper-owner", json!("changed")),
            ("/labels/herdr.relation", json!("subagent")),
            ("/labels/herdr.helper-root", json!("changed")),
        ] {
            let mut after = before.clone();
            if pointer == "/foreground" {
                after["foreground"] = value;
            } else if pointer == "/labels/herdr.helper-root" {
                after["labels"]["herdr.helper-root"] = value;
            } else {
                *after.pointer_mut(pointer).unwrap() = value;
            }
            assert_eq!(
                normalize_read("t1", &before, &after, &doc).unwrap(),
                json!({"pending": true})
            );
        }
    }

    #[test]
    fn recovered_shell_waits_when_the_foreground_changes_during_ownership_read() {
        let mut before = record();
        before["pid"] = json!(99);
        before["foreground"] = json!({"pid":99});
        before["status"] = json!({"state":"working","app":"pi"});
        // The Pi's last report outlives it, so clearing the status does not change what was read.
        let mut cleared = before.clone();
        cleared["status"] = Value::Null;
        assert_eq!(observation(&before), observation(&cleared));
        // A Pi taking the foreground back does.
        let mut after = before.clone();
        after["foreground"] = json!({"pid":7});
        assert_eq!(
            normalize_read("t1", &before, &after, &json!({"version":0,"value":null})).unwrap(),
            json!({"pending":true})
        );
    }
    #[test]
    fn teleported_agent_is_cached_under_its_root_and_requires_matching_arrival() {
        let active = "peer/t2";
        let root = "t1";
        let mut record = record();
        record["labels"]["herdr.helper-root"] =
            json!({"root":root,"session":"s1","operationId":"arrival-1"})
                .to_string()
                .into();
        let correct = json!({"version":22,"value":{
            "version":2,"targetSession":"s1","active":active,"ownerRevision":4,
            "owner":{"terminal":"peer/t3","session":"owner"},"relation":"tamed","pending":null,
            "arrival":{"terminal":active,"operationId":"arrival-1","tokenHash":"a".repeat(64)}
        }});
        let cache = Cache::default();
        let observed = observation(&record);
        assert_eq!(
            resolve(active, &record, &correct).unwrap()["owner"],
            "peer/t3"
        );
        assert_eq!(revision(&correct), 4);
        let mut wrong = correct.clone();
        wrong["value"]["arrival"]["operationId"] = json!("arrival-2");
        assert!(resolve(active, &record, &wrong).is_err());
        let now = std::time::Instant::now();
        cache
            .observed(active, Some(&observed), now, false, || {
                resolve(active, &record, &correct)
            })
            .unwrap();
        let active_key = DocKey::from_root(active).unwrap();
        assert!(!cache.invalidate(active_key.machine, active_key.name));
        let root_key = DocKey::from_root(root).unwrap();
        assert!(cache.invalidate(root_key.machine, root_key.name));
    }

    #[test]
    fn validates_addresses() {
        assert_eq!(
            address("workstation/t42").unwrap(),
            (Some("workstation"), "t42")
        );
        assert!(address("workstation/../t42").is_err());
    }
}
