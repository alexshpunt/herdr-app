//! Latest-state CAS flushing, with one request per machine and no operation queue.
use crate::{
    hc::{self, Core},
    mirror::Document,
};
use serde_json::json;
use std::{sync::mpsc, time::Duration};

#[derive(Default)]
pub struct Slot {
    pub document: Option<Document>,
    pub version: u64,
    pub available: bool,
    pub read_attempted: bool,
    pub connected: bool,
    pub legacy_child_lifetime: bool,
    connected_since: Option<u64>,
    pub pending: Option<mpsc::Receiver<Outcome>>,
    pub dirty: bool,
    observed_version: Option<u64>,
    retry_at: Option<std::time::Instant>,
    pub blocked: bool,
    pub error: Option<String>,
    pub notified_error: Option<String>,
}

impl Slot {
    pub fn layout(&self) -> &'static str {
        if self.available { "ready" }
        else if self.connected && !self.read_attempted { "loading" }
        else { "unavailable" }
    }

    pub fn ready(&self) -> bool {
        self.connected && self.pending.is_none()
            && self.retry_at.is_none_or(|at| std::time::Instant::now() >= at)
            && (!self.blocked || self.needs_read())
    }

    pub fn needs_read(&self) -> bool {
        self.dirty || self.observed_version.is_some()
    }

    pub fn observe_version(&mut self, version: u64) {
        // An in-flight read or write may apply a different version before the
        // event is serviced (including a delete back to version zero).
        self.observed_version = (self.pending.is_some() || version != self.version).then_some(version);
    }

    pub fn start_sync(&mut self, reply: mpsc::Receiver<Outcome>) {
        self.pending = Some(reply);
        self.dirty = false;
        self.observed_version = None;
    }

    pub fn applied_version(&mut self, version: u64) {
        self.version = version;
        self.retry_at = None;
        if self.observed_version.is_some_and(|seen| seen == version || (seen != 0 && seen < version)) {
            self.observed_version = None;
        }
    }

    pub fn retry_later(&mut self) {
        self.retry_at = Some(std::time::Instant::now() + Duration::from_secs(5));
    }

    pub fn connection(&mut self, connected: bool, since: Option<u64>, reason: Option<String>) {
        if connected && (!self.connected || self.connected_since != since) {
            self.blocked = false;
            self.retry_at = None;
            self.observed_version = None;
            self.dirty = true;
            self.available = false;
            self.read_attempted = false;
            self.error = None;
        } else if !connected {
            self.available = false;
            self.error = reason;
        }
        self.connected = connected;
        self.connected_since = since;
    }
}

pub struct Work {
    pub machine: String,
    pub version: u64,
    pub write: Option<Document>,
    pub backup_legacy: bool,
}

pub enum Outcome {
    Read(Document, u64),
    Written(Document, u64),
    Conflict(Document, u64),
    Undecodable(String),
    Blocked(String),
    Unavailable(String),
}

fn rpc_error(error: anyhow::Error) -> Outcome {
    let reason = format!("{error:#}");
    match hc::error_kind(&error) {
        Some("needs_update" | "needs_login") => Outcome::Blocked(reason),
        _ => Outcome::Unavailable(reason),
    }
}

fn decode(result: &serde_json::Value) -> Result<(Document, u64), Outcome> {
    let document = if result["value"].is_null() {
        Document::default()
    } else {
        serde_json::from_value(result["value"].clone()).map_err(|e| Outcome::Undecodable(format!("Cannot read this machine's layout: {e}")))?
    };
    let version = result["version"].as_u64().ok_or_else(|| Outcome::Undecodable("Layout document has no version".into()))?;
    Ok((document, version))
}

const LAYOUT: &str = "herdr-app";

fn backup_name(version: u64) -> String {
    // Core permits 32 characters: leave room for all 20 decimal digits.
    format!("herdr-app-b-{version}")
}

fn backup_legacy(
    call: &impl Fn(&str, serde_json::Value) -> anyhow::Result<serde_json::Value>,
    on: Option<&str>,
    version: u64,
) -> Result<(), Outcome> {
    let get = |name| call("doc.get", json!({"name":name, "on":on})).map_err(rpc_error);
    let original = get(LAYOUT)?;
    if original["version"].as_u64() != Some(version) {
        let (doc, current) = decode(&original)?;
        return Err(Outcome::Conflict(doc, current));
    }
    let name = backup_name(version);
    let value = &original["value"];
    if value.is_null() {
        return Err(Outcome::Undecodable("Pre-group layout has no value".into()));
    }
    // Another old client can write between this snapshot and the layout CAS.
    // A retry must save that client's version, never reuse the previous one.
    let params = json!({"name":name, "on":on, "version":0, "value":value});
    // After any document deletion Core can issue a first token greater than 1.
    let present = |result: &serde_json::Value| result["version"].as_u64().is_some_and(|version| version > 0);
    match call("doc.set", params) {
        Ok(result) if present(&result) => Ok(()),
        Ok(_) => Err(Outcome::Undecodable(format!("Layout backup {name} returned an unexpected version"))),
        Err(e) if hc::error_kind(&e) == Some("conflict") => {
            let existing = get(&name)?;
            if present(&existing) && existing["value"] == *value {
                Ok(())
            } else {
                Err(Outcome::Undecodable(format!("Layout backup {name} does not match layout version {version}")))
            }
        }
        Err(e) => Err(rpc_error(e)),
    }
}

pub fn round(core: &Core, work: Work) -> (String, Outcome) {
    round_timeout(core, work, Duration::from_secs(10))
}

pub fn round_timeout(core: &Core, work: Work, timeout: Duration) -> (String, Outcome) {
    let deadline = std::time::Instant::now() + timeout;
    let machine = work.machine.clone();
    let outcome = round_with(work, |method, params| {
        core.call_timeout(method, params, deadline.saturating_duration_since(std::time::Instant::now()))
    });
    (machine, outcome)
}

fn round_with(work: Work, call: impl Fn(&str, serde_json::Value) -> anyhow::Result<serde_json::Value>) -> Outcome {
    let on = (!work.machine.is_empty()).then_some(work.machine.as_str());
    let read = || call("doc.get", json!({"name":LAYOUT, "on":on})).map_err(rpc_error).and_then(|result| decode(&result));
    let migration = work.backup_legacy && work.version > 0 && work.write.as_ref().is_some_and(Document::has_groups);
    if migration && let Err(outcome) = backup_legacy(&call, on, work.version) {
        return outcome;
    }
    match work.write {
        Some(document) => match call("doc.set", json!({"name":LAYOUT, "on":on, "version":work.version, "value":document})) {
            Ok(v) => match v["version"].as_u64() {
                Some(version) => {
                    if migration {
                        tracing::info!(machine = %work.machine, backup = %backup_name(work.version), version, "migrated layout to editor groups");
                    }
                    Outcome::Written(document, version)
                }
                None => Outcome::Undecodable("Layout write returned no version".into()),
            },
            Err(e) if hc::error_kind(&e) == Some("conflict") => match read() {
                Ok((d, v)) => Outcome::Conflict(d, v),
                Err(e) => e,
            },
            Err(e) => rpc_error(e),
        },
        None => match read() {
            Ok((d, v)) => Outcome::Read(d, v),
            Err(e) => e,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_groups_back_up_each_legacy_version_before_replacing_it() {
        use serde_json::Value;
        use std::{cell::RefCell, collections::HashMap};

        let legacy = |name| json!({"spaces":[{"id":"s","name":name}], "unknown":"keep verbatim"});
        let first = legacy("First");
        let concurrent = legacy("Updated by the old App");
        let restored = legacy("Edited after rollback");
        let documents = RefCell::new(HashMap::from([(LAYOUT.to_owned(), (1, first.clone()))]));
        let first_create_token = 38; // A prior deletion moved Core's global creation floor.

        let call = |method: &str, params: Value| {
            assert_eq!(params["on"], "fixture-peer");
            let name = params["name"].as_str().unwrap();
            let mut docs = documents.borrow_mut();
            let (version, value) = docs.get(name).cloned().unwrap_or_default();
            if method == "doc.get" {
                return Ok(json!({"version":version, "value":value}));
            }
            assert_eq!(method, "doc.set");
            if params["version"].as_u64() != Some(version) {
                return Err(anyhow::Error::new(hc::RpcError(json!({
                    "message":"another writer", "data":{"kind":"conflict"}
                }))));
            }
            let written = if version == 0 { first_create_token } else { version + 1 };
            docs.insert(name.to_owned(), (written, params["value"].clone()));
            if name == "herdr-app-b-1" {
                // Old App saves after the backup, before the migration CAS.
                docs.insert(LAYOUT.into(), (2, concurrent.clone()));
            }
            Ok(json!({"version":written}))
        };
        let mut model = crate::model::Model::default();
        model.add_space("s", "Space", ".", crate::model::Tab::new("tab", "", "pane", "t1"));
        let upgraded = Document::capture(&model, None);
        assert!(upgraded.has_groups());
        let work = |version| Work {
            machine: "fixture-peer".into(), version, write: Some(upgraded.clone()), backup_legacy: true,
        };
        assert!(matches!(round_with(work(1), &call), Outcome::Conflict(_, 2)));
        assert_eq!(documents.borrow()["herdr-app-b-1"], (first_create_token, first));
        assert_eq!(documents.borrow()[LAYOUT], (2, concurrent.clone()));
        documents.borrow_mut().insert("herdr-app-b-2".into(), (first_create_token, json!("different")));
        assert!(matches!(round_with(work(2), &call), Outcome::Undecodable(_)));
        assert_eq!(documents.borrow()[LAYOUT], (2, concurrent.clone()));
        // Another App already wrote the exact backup. Its token isn't necessarily 1.
        documents.borrow_mut().insert("herdr-app-b-2".into(), (first_create_token, concurrent.clone()));
        assert!(matches!(round_with(work(2), &call), Outcome::Written(_, 3)));
        assert_eq!(documents.borrow()["herdr-app-b-2"].1, concurrent);

        documents.borrow_mut().insert(LAYOUT.into(), (4, restored.clone()));
        assert!(matches!(round_with(work(4), &call), Outcome::Written(_, 5)));
        assert_eq!(documents.borrow()["herdr-app-b-4"], (first_create_token, restored));
    }

    #[test]
    fn layout_loading_ends_on_read_failure_and_restarts_on_reconnect() {
        let mut slot = Slot::default();
        assert_eq!(slot.layout(), "unavailable");
        slot.connection(true, Some(1), None);
        assert_eq!(slot.layout(), "loading");
        slot.read_attempted = true;
        assert_eq!(slot.layout(), "unavailable");
        slot.connection(true, Some(1), None);
        assert_eq!(slot.layout(), "unavailable");
        slot.available = true;
        assert_eq!(slot.layout(), "ready");
        slot.connection(false, Some(2), Some("offline".into()));
        assert_eq!(slot.layout(), "unavailable");
        slot.connection(true, Some(3), None);
        assert_eq!(slot.layout(), "loading");
    }

    #[test]
    fn blocked_reads_wait_for_an_event_or_reconnect() {
        let mut slot = Slot { blocked: true, connected: true, ..Default::default() };
        assert!(!slot.ready());
        slot.dirty = true;
        assert!(slot.ready());
        let (_tx, rx) = mpsc::channel();
        slot.pending = Some(rx);
        assert!(!slot.ready());
        slot.pending = None;
        slot.dirty = false;
        assert!(!slot.ready());
        slot.blocked = false;
        assert!(slot.ready());
    }

    #[test]
    fn layout_echoes_do_not_read_but_deletion_during_a_read_does() {
        let mut slot = Slot { connected: true, ..Default::default() };
        slot.applied_version(10);
        slot.observe_version(10);
        assert!(!slot.needs_read());
        slot.observe_version(11);
        assert!(slot.needs_read());
        let (_tx, rx) = mpsc::channel();
        slot.start_sync(rx);
        slot.observe_version(0);
        slot.pending.take();
        slot.applied_version(11);
        assert!(slot.needs_read());
        slot.applied_version(0);
        assert!(!slot.needs_read());
    }

    #[test]
    fn layout_refreshes_wait_out_transient_failures_but_reconnect_rearms_them() {
        let mut slot = Slot::default();
        slot.connection(true, Some(1), None);
        slot.retry_later();
        assert!(!slot.ready());
        slot.connection(true, Some(2), None);
        assert!(slot.ready());
    }

    #[test]
    fn offline_slots_do_not_read_even_when_dirty() {
        let mut slot = Slot::default();
        slot.connection(false, Some(1), Some("machine is connecting".into()));
        slot.dirty = true;
        assert!(!slot.ready());
        assert_eq!(slot.error.as_deref(), Some("machine is connecting"));
        slot.connection(true, Some(2), None);
        assert!(slot.ready());
        assert!(slot.error.is_none());
    }

    #[test]
    fn reconnect_rearms_blocked_slots_but_a_connected_poll_does_not() {
        let mut slot = Slot::default();
        slot.connection(true, Some(1), None);
        slot.blocked = true;
        slot.dirty = false;
        slot.connection(true, Some(1), None);
        assert!(!slot.ready());
        slot.connection(true, Some(2), None);
        assert!(slot.ready());
        assert!(!slot.blocked);
        slot.blocked = true;
        slot.dirty = false;
        slot.connection(false, Some(3), Some("needs_update".into()));
        assert!(!slot.ready());
        slot.connection(true, Some(4), None);
        assert!(slot.ready());
    }

    #[test]
    fn login_and_update_errors_keep_the_real_reason_and_hint() {
        for kind in ["needs_login", "needs_update"] {
            let error = anyhow::Error::new(hc::RpcError(json!({"message":"cannot use machine", "data":{"kind":kind,"hint":"run hc machine login"}})));
            let Outcome::Blocked(reason) = rpc_error(error) else { panic!("must not retry this error on a timer") };
            assert!(reason.contains("cannot use machine"));
            assert!(reason.contains("run hc machine login"));
        }
    }
}
