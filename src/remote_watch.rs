//! Event-driven wakeups for Pi waits on terminals not visible to their own Core.
//!
//! Each subscribing terminal owns one `rw.<terminal>` document on its Core.
//! Its `watches` maps unique wait IDs to App-visible terminal addresses. The App
//! changes only `event`; consumers subscribe before registering and re-read
//! agent state after an event. The document is a wakeup, not a status source.

use crate::hc::{self, Core};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const PREFIX: &str = "rw.";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CAS_ATTEMPTS: usize = 4;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    machine: String,
    name: String,
}

impl Key {
    fn new(machine: &str, name: &str) -> Option<Self> {
        let terminal = name.strip_prefix(PREFIX)?;
        if name.len() > 32 || !crate::agents::exact_address(terminal) || terminal.contains('/') {
            return None;
        }
        Some(Self {
            machine: machine.into(),
            name: name.into(),
        })
    }

    fn terminal(&self) -> &str {
        &self.name[PREFIX.len()..]
    }

    fn address(&self) -> String {
        if self.machine.is_empty() {
            self.terminal().to_owned()
        } else {
            format!("{}/{}", self.machine, self.terminal())
        }
    }

    fn on(&self) -> Option<&str> {
        (!self.machine.is_empty()).then_some(self.machine.as_str())
    }
}

struct Update {
    terminals: Option<Value>,
    docs: HashSet<(String, String)>,
    resync: bool,
    machines: Option<Value>,
    removed: HashSet<String>,
    retry_only: bool,
}

/// The sender never waits for a Core RPC. Each Core generation owns its worker.
pub struct Handle {
    send: mpsc::Sender<Update>,
    alive: Arc<AtomicBool>,
    retry_queued: Arc<AtomicBool>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

impl Handle {
    pub fn update(
        &self,
        terminals: Option<Value>,
        docs: HashSet<(String, String)>,
        resync: bool,
        machines: Option<Value>,
        removed: HashSet<String>,
    ) {
        let _ = self.send.send(Update {
            terminals,
            docs,
            resync,
            machines,
            removed,
            retry_only: false,
        });
    }

    // At most one unrelated-event hint can wait behind a slow Core RPC.
    pub fn retry(&self) {
        if !self.retry_queued.swap(true, Ordering::AcqRel) {
            let _ = self.send.send(Update {
                terminals: None,
                docs: HashSet::new(),
                resync: false,
                machines: None,
                removed: HashSet::new(),
                retry_only: true,
            });
        }
    }
}

pub fn start(core: Arc<Core>) -> Handle {
    let (send, receive) = mpsc::channel::<Update>();
    let alive = Arc::new(AtomicBool::new(true));
    let active = alive.clone();
    let retry_queued = Arc::new(AtomicBool::new(false));
    let pending_retry = retry_queued.clone();
    std::thread::spawn(move || {
        let mut worker = Worker::default();
        while let Ok(update) = receive.recv() {
            if !active.load(Ordering::Acquire) {
                break;
            }
            if update.retry_only {
                pending_retry.store(false, Ordering::Release);
            }
            worker.update(update, &mut |method, params| {
                core.call_timeout(method, params, CALL_TIMEOUT)
            });
        }
    });
    Handle {
        send,
        alive,
        retry_queued,
    }
}

#[derive(Default)]
struct Entry {
    watches: Value,
    /// Target facts at the last acknowledged wake, keyed by App address.
    delivered: BTreeMap<String, Value>,
    dirty: bool,
}

#[derive(Default)]
struct Worker {
    terminals: Option<HashMap<String, Value>>,
    machines: Option<Value>,
    entries: HashMap<Key, Entry>,
    pending_discovery: HashSet<String>,
    pending_reads: HashSet<Key>,
}

type Call<'a> = dyn FnMut(&str, Value) -> anyhow::Result<Value> + 'a;

// A single immediate retry handles brief failures without a timer or busy loop.
fn call_with_retry(call: &mut Call<'_>, method: &str, params: Value) -> anyhow::Result<Value> {
    match call(method, params.clone()) {
        Err(error) if hc::error_kind(&error) != Some("conflict") => call(method, params),
        result => result,
    }
}

/// Only fields affecting an agent's observed status are considered. In
/// particular, mailbox and other labels, sizes and ordinary output do not
/// wake the parent or feed a document-write loop.
fn facts(address: &str, terminal: Option<&Value>) -> Value {
    let Some(terminal) = terminal else {
        return Value::Null;
    };
    json!({
        "summary": crate::agents::summary(address, terminal, None),
        "status": terminal["status"],
        "reported": terminal["reported"],
        "turn": terminal["turn"],
    })
}

fn watches(value: &Value, key: &Key) -> Option<Value> {
    if value["version"] != 1 || value["terminal"].as_str() != Some(key.terminal()) {
        return None;
    }
    let watches = value["watches"].as_object()?;
    if watches.iter().any(|(nonce, targets)| {
        nonce.is_empty()
            || !targets.as_array().is_some_and(|targets| {
                targets
                    .iter()
                    .all(|target| target.as_str().is_some_and(crate::agents::exact_address))
            })
    }) {
        return None;
    }
    Some(value["watches"].clone())
}

fn target_facts(watches: &Value, terminals: &HashMap<String, Value>) -> BTreeMap<String, Value> {
    let mut result = BTreeMap::new();
    for targets in watches.as_object().into_iter().flat_map(|w| w.values()) {
        for target in targets
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            result.insert(target.to_owned(), facts(target, terminals.get(target)));
        }
    }
    result
}

impl Worker {
    fn update(&mut self, update: Update, call: &mut Call<'_>) {
        if let Some(terminals) = update.terminals {
            self.terminals = Some(
                terminals["terminals"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|record| {
                        Some((record["address"].as_str()?.to_owned(), record.clone()))
                    })
                    .collect(),
            );
        }
        let machines_changed = update
            .machines
            .as_ref()
            .is_some_and(|m| self.machines.as_ref() != Some(m));
        if let Some(machines) = update.machines {
            self.machines = Some(machines);
        }

        let mut keys: HashSet<Key> = update
            .docs
            .into_iter()
            .filter_map(|(machine, name)| Key::new(&machine, &name))
            .collect();
        if update.resync || machines_changed {
            self.queue_discovery();
        }
        keys.extend(self.discover(call));
        keys.extend(std::mem::take(&mut self.pending_reads));
        for key in keys {
            self.read_registration(&key, call);
        }
        if update.resync {
            for entry in self.entries.values_mut() {
                entry.dirty = true;
            }
        }
        let Some(terminals) = &self.terminals else {
            return;
        };
        let removed: Vec<Key> = self
            .entries
            .keys()
            .filter(|key| {
                !terminals.contains_key(&key.address())
                    && (update.removed.contains(&key.address())
                        || update.resync
                        || machines_changed)
            })
            .cloned()
            .collect();
        for key in removed {
            self.retire(&key, call);
        }
        let Some(terminals) = &self.terminals else {
            return;
        };
        for entry in self.entries.values_mut() {
            let facts = target_facts(&entry.watches, terminals);
            // Finished helpers have already left the live projection, so their
            // later removal must also be forwarded from the explicit event.
            if facts != entry.delivered
                || facts.keys().any(|address| update.removed.contains(address))
            {
                entry.dirty = true;
            }
        }
        let dirty: Vec<Key> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.dirty)
            .map(|(key, _)| key.clone())
            .collect();
        for key in dirty {
            self.notify(&key, call);
        }
    }

    fn queue_discovery(&mut self) {
        self.pending_discovery.insert(String::new());
        self.pending_discovery.extend(
            self.machines
                .as_ref()
                .into_iter()
                .flat_map(|m| m["machines"].as_array().into_iter().flatten())
                .filter(|m| m["state"] == "connected")
                .filter_map(|m| m["name"].as_str().map(str::to_owned)),
        );
    }

    fn discover(&mut self, call: &mut Call<'_>) -> HashSet<Key> {
        let mut result = HashSet::new();
        for machine in std::mem::take(&mut self.pending_discovery) {
            let on = (!machine.is_empty()).then_some(machine.as_str());
            match call_with_retry(call, "doc.list", json!({"prefix": PREFIX, "on":on})) {
                Ok(list) => {
                    result.extend(
                        list["docs"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|doc| Key::new(&machine, doc["name"].as_str()?)),
                    );
                }
                Err(error) => {
                    tracing::warn!(%machine, %error, "cannot discover remote watches");
                    self.pending_discovery.insert(machine);
                }
            }
        }
        result
    }

    fn read_registration(&mut self, key: &Key, call: &mut Call<'_>) {
        match call_with_retry(call, "doc.get", json!({"name":key.name, "on":key.on()})) {
            Ok(doc) => {
                let Some(watches) = watches(&doc["value"], key) else {
                    self.entries.remove(key);
                    return;
                };
                let entry = self.entries.entry(key.clone()).or_default();
                if entry.watches != watches {
                    entry.dirty = true;
                }
                entry.watches = watches;
            }
            Err(error) => {
                tracing::warn!(machine = %key.machine, name = %key.name, %error, "cannot read remote watch");
                self.pending_reads.insert(key.clone());
            }
        }
    }

    fn retire(&mut self, key: &Key, call: &mut Call<'_>) {
        // Unlike a mirror omission or a transport failure, the routed Core's
        // typed not_found response confirms that this terminal is gone.
        match call("terminal.get", json!({"terminal":key.address()})) {
            Err(error) if hc::error_kind(&error) == Some("not_found") => {}
            _ => return,
        }
        let Ok(current) = call("doc.get", json!({"name":key.name, "on":key.on()})) else {
            return;
        };
        let Some(version) = current["version"].as_u64().filter(|version| *version > 0) else {
            self.entries.remove(key);
            return;
        };
        if watches(&current["value"], key).is_none() {
            return;
        }
        if call(
            "doc.delete",
            json!({"name":key.name, "on":key.on(), "version":version}),
        )
        .is_ok()
        {
            self.entries.remove(key);
        }
    }

    fn notify(&mut self, key: &Key, call: &mut Call<'_>) {
        for _ in 0..MAX_CAS_ATTEMPTS {
            let Ok(current) =
                call_with_retry(call, "doc.get", json!({"name":key.name, "on":key.on()}))
            else {
                return;
            };
            let Some(version) = current["version"].as_u64().filter(|version| *version > 0) else {
                self.entries.remove(key);
                return;
            };
            let Some(watch_set) = watches(&current["value"], key) else {
                self.entries.remove(key);
                return;
            };
            if watch_set.as_object().is_some_and(|w| w.is_empty()) {
                if let Some(entry) = self.entries.get_mut(key) {
                    entry.watches = watch_set;
                    entry.delivered.clear();
                    entry.dirty = false;
                }
                return;
            }
            let mut value = current["value"].clone();
            value["event"] = json!(format!("app:{version}"));
            match call_with_retry(
                call,
                "doc.set",
                json!({"name":key.name, "on":key.on(), "version":version, "value":value}),
            ) {
                Ok(_) => {
                    let Some(terminals) = &self.terminals else {
                        return;
                    };
                    if let Some(entry) = self.entries.get_mut(key) {
                        entry.delivered = target_facts(&watch_set, terminals);
                        entry.watches = watch_set;
                        entry.dirty = false;
                    }
                    return;
                }
                Err(error) if hc::error_kind(&error) == Some("conflict") => continue,
                Err(error) => {
                    tracing::warn!(machine = %key.machine, name = %key.name, %error, "cannot signal remote watch");
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeCore {
        value: Value,
        version: u64,
        writes: Vec<Value>,
        connected: bool,
        deleted: bool,
        parent_present: bool,
        failures: HashMap<&'static str, usize>,
    }

    impl FakeCore {
        fn new() -> Self {
            Self {
                value: json!({"version":1,"terminal":"t1", "watches":{"one":["peer/t2"], "many":["peer/t2","peer/t3"]}}),
                version: 1,
                writes: Vec::new(),
                connected: true,
                deleted: false,
                parent_present: true,
                failures: HashMap::new(),
            }
        }

        fn call(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
            if params["on"] == "origin" {
                if let Some(remaining) = self.failures.get_mut(method) {
                    if *remaining > 0 {
                        *remaining -= 1;
                        anyhow::bail!("injected transient failure");
                    }
                }
            }
            if params["on"] == "origin" && !self.connected {
                anyhow::bail!("peer disconnected");
            }
            match method {
                "terminal.get" => {
                    if !self.connected {
                        anyhow::bail!("transport lost");
                    }
                    if self.parent_present {
                        Ok(json!({"address":"origin/t1","state":"live"}))
                    } else {
                        Err(hc::RpcError(json!({"data":{"kind":"not_found"}})).into())
                    }
                }
                "doc.list" => Ok(json!({"docs":if params["on"] == "origin" && !self.deleted {
                    vec![json!({"name":"rw.t1","version":self.version})]
                } else { Vec::new() }})),
                "doc.get" => Ok(json!({"version":self.version,"value":self.value})),
                "doc.set" => {
                    assert_eq!(params["on"], "origin");
                    assert_eq!(params["name"], "rw.t1");
                    assert_eq!(params["version"], self.version);
                    self.value = params["value"].clone();
                    self.version += 1;
                    self.writes.push(self.value.clone());
                    Ok(json!({"version":self.version}))
                }
                "doc.delete" => {
                    assert_eq!(params["version"], self.version);
                    self.deleted = true;
                    Ok(json!({"removed":"rw.t1"}))
                }
                _ => panic!("unexpected method {method}"),
            }
        }
    }

    fn snapshot(status: &str) -> Value {
        json!({"terminals":[
            {"address":"origin/t1","state":"live"},
            {"address":"peer/t2","state":"live","status":{"state":status}},
            {"address":"peer/t3","state":"live","status":{"state":"working"}}
        ]})
    }

    fn update(terminals: Option<Value>, resync: bool) -> Update {
        Update {
            terminals,
            docs: HashSet::new(),
            resync,
            machines: None,
            removed: HashSet::new(),
            retry_only: false,
        }
    }

    fn apply(worker: &mut Worker, core: &mut FakeCore, update: Update) {
        worker.update(update, &mut |method, params| core.call(method, params));
    }

    #[test]
    fn mirrored_changes_wake_subscriber_without_document_feedback_and_resync_after_link_loss() {
        let mut core = FakeCore::new();
        let mut worker = Worker::default();
        let mut initial = update(Some(snapshot("working")), true);
        initial.machines = Some(
            json!({"machines":[{"name":"origin","state":"connected"},{"name":"peer","state":"connected"}]}),
        );
        apply(&mut worker, &mut core, initial);
        assert_eq!(core.writes.len(), 1);
        assert_eq!(core.value["watches"]["many"], json!(["peer/t2", "peer/t3"]));

        let mut own_event = update(None, false);
        own_event.docs.insert(("origin".into(), "rw.t1".into()));
        apply(&mut worker, &mut core, own_event);
        assert_eq!(
            core.writes.len(),
            1,
            "App's own document event does not cause a write loop"
        );

        apply(
            &mut worker,
            &mut core,
            update(Some(snapshot("idle")), false),
        );
        assert_eq!(core.writes.len(), 2);
        assert_ne!(core.writes[0]["event"], core.writes[1]["event"]);

        // The link can drop after the helper changes. A failed signal stays
        // pending; a new Core snapshot and document rescan signal the parent.
        core.connected = false;
        apply(
            &mut worker,
            &mut core,
            update(Some(snapshot("working")), false),
        );
        assert_eq!(core.writes.len(), 2);
        core.connected = true;
        apply(&mut worker, &mut core, update(Some(snapshot("idle")), true));
        assert_eq!(core.writes.len(), 3);

        let mut gone = snapshot("idle");
        gone["terminals"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["address"] != "peer/t2");
        apply(&mut worker, &mut core, update(Some(gone), false));
        assert_eq!(core.writes.len(), 4, "disappearance is a change");
    }

    #[test]
    fn unrelated_event_hints_are_coalesced_while_worker_is_busy() {
        let (send, receive) = mpsc::channel();
        let queued = Arc::new(AtomicBool::new(false));
        let handle = Handle {
            send,
            alive: Arc::new(AtomicBool::new(true)),
            retry_queued: queued.clone(),
        };
        handle.retry();
        handle.retry();
        assert!(receive.try_recv().unwrap().retry_only);
        assert!(receive.try_recv().is_err());
        queued.store(false, Ordering::Release);
        handle.retry();
        assert!(receive.try_recv().unwrap().retry_only);
    }

    #[test]
    fn failed_wakeup_retries_immediately_and_on_unrelated_event() {
        let mut core = FakeCore::new();
        let mut worker = Worker::default();
        let mut first = update(Some(snapshot("working")), true);
        first.machines = Some(json!({"machines":[{"name":"origin","state":"connected"}]}));
        apply(&mut worker, &mut core, first);
        assert_eq!(core.writes.len(), 1);

        core.failures.insert("doc.set", 2);
        apply(
            &mut worker,
            &mut core,
            update(Some(snapshot("idle")), false),
        );
        assert_eq!(core.writes.len(), 1);
        assert_eq!(core.failures["doc.set"], 0, "one immediate retry");
        apply(&mut worker, &mut core, update(None, false));
        assert_eq!(core.writes.len(), 2, "unrelated event retries dirty wakeup");
    }

    #[test]
    fn failed_discovery_and_registration_retry_on_unrelated_event() {
        for method in ["doc.list", "doc.get"] {
            let mut core = FakeCore::new();
            core.failures.insert(method, 2);
            let mut worker = Worker::default();
            let mut first = update(Some(snapshot("working")), true);
            first.machines = Some(json!({"machines":[{"name":"origin","state":"connected"}]}));
            apply(&mut worker, &mut core, first);
            assert_eq!(core.writes.len(), 0, "{method}");
            apply(&mut worker, &mut core, update(None, false));
            assert_eq!(core.writes.len(), 1, "{method}");
        }
    }

    #[test]
    fn removing_an_already_stopped_helper_wakes_its_parent() {
        let mut core = FakeCore::new();
        let mut worker = Worker::default();
        let mut first = update(Some(snapshot("working")), true);
        first.machines = Some(json!({"machines":[{"name":"origin","state":"connected"}]}));
        apply(&mut worker, &mut core, first);

        // The App's live projection drops a helper as soon as it stops.
        let mut stopped = snapshot("working");
        stopped["terminals"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["address"] != "peer/t2");
        apply(&mut worker, &mut core, update(Some(stopped), false));
        assert_eq!(core.writes.len(), 2);

        let mut removed = update(None, false);
        removed.removed.insert("peer/t2".into());
        apply(&mut worker, &mut core, removed);
        assert_eq!(
            core.writes.len(),
            3,
            "removal is distinct from the earlier stop"
        );
    }

    #[test]
    fn only_explicit_parent_removal_retires_the_document() {
        let mut core = FakeCore::new();
        let mut worker = Worker::default();
        let mut first = update(Some(snapshot("working")), true);
        first.machines = Some(json!({"machines":[{"name":"origin","state":"connected"}]}));
        apply(&mut worker, &mut core, first);
        let mut without_parent = snapshot("working");
        without_parent["terminals"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["address"] != "origin/t1");
        apply(&mut worker, &mut core, update(Some(without_parent), true));
        assert!(!core.deleted);
        let mut removed = update(None, false);
        core.connected = false;
        let mut disconnected = update(None, false);
        disconnected.removed.insert("origin/t1".into());
        apply(&mut worker, &mut core, disconnected);
        assert!(!core.deleted, "a lost connection does not prove removal");
        core.connected = true;
        core.parent_present = false;
        removed.removed.insert("origin/t1".into());
        apply(&mut worker, &mut core, removed);
        assert!(core.deleted);
    }

    #[test]
    fn names_do_not_truncate_and_unrelated_labels_do_not_wake() {
        assert!(Key::new("origin", "rw.t1").is_some());
        assert!(Key::new("origin", &format!("rw.t{}", "1".repeat(29))).is_none());
        let mut first = snapshot("working");
        let before = facts("peer/t2", Some(&first["terminals"][1]));
        first["terminals"][1]["labels"]["herdr.app.request"] = json!("changed");
        first["terminals"][1]["foreground"]["cwd"] = json!("/another");
        assert_eq!(before, facts("peer/t2", Some(&first["terminals"][1])));
    }
}
