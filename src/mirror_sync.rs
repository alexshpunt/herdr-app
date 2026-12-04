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

fn read(core: &Core, machine: &str, timeout: Duration) -> Result<(Document, u64), Outcome> {
    let on = (!machine.is_empty()).then_some(machine);
    let result = core.call_timeout("doc.get", json!({"name":"herdr-app", "on":on}), timeout).map_err(rpc_error)?;
    decode(&result)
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

const BEFORE_GROUPS: &str = "herdr-app-before-tab-groups";

fn backup_legacy(core: &Core, on: Option<&str>, version: u64, deadline: std::time::Instant) -> Result<(), Outcome> {
    let time = || deadline.saturating_duration_since(std::time::Instant::now());
    let get = |name| core.call_timeout("doc.get", json!({"name":name, "on":on}), time()).map_err(rpc_error);
    let original = get("herdr-app")?;
    if original["version"].as_u64() != Some(version) {
        let (doc, current) = decode(&original)?;
        return Err(Outcome::Conflict(doc, current));
    }
    let backup = get(BEFORE_GROUPS)?;
    if backup["version"].as_u64() != Some(0) {
        return if backup["version"].as_u64().is_some() && backup["value"]["version"].is_u64() && !backup["value"]["value"].is_null() {
            Ok(())
        } else {
            Err(Outcome::Undecodable("Existing pre-group layout backup is invalid".into()))
        };
    }
    let params = json!({"name":BEFORE_GROUPS, "on":on, "version":0,
        "value":{"version":version, "value":original["value"]}});
    match core.call_timeout("doc.set", params, time()) {
        Ok(result) if result["version"].as_u64().is_some() => Ok(()),
        Ok(_) => Err(Outcome::Undecodable("Layout backup returned no version".into())),
        Err(e) if hc::error_kind(&e) == Some("conflict") => {
            let (doc, current) = read(core, on.unwrap_or(""), time())?;
            Err(Outcome::Conflict(doc, current))
        }
        Err(e) => Err(rpc_error(e)),
    }
}

pub fn round(core: &Core, work: Work) -> (String, Outcome) {
    round_timeout(core, work, Duration::from_secs(10))
}

pub fn round_timeout(core: &Core, work: Work, timeout: Duration) -> (String, Outcome) {
    let on = (!work.machine.is_empty()).then_some(work.machine.as_str());
    let deadline = std::time::Instant::now() + timeout;
    if work.backup_legacy && work.version > 0 && work.write.as_ref().is_some_and(Document::has_groups)
        && let Err(outcome) = backup_legacy(core, on, work.version, deadline)
    {
        return (work.machine, outcome);
    }
    let result = match work.write {
        Some(document) => match core.call_timeout("doc.set", json!({"name":"herdr-app", "on":on, "version":work.version, "value":document}), deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(v) => match v["version"].as_u64() {
                Some(version) => Outcome::Written(document, version),
                None => Outcome::Undecodable("Layout write returned no version".into()),
            },
            Err(e) if hc::error_kind(&e) == Some("conflict") => match read(core, &work.machine, deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok((d, v)) => Outcome::Conflict(d, v),
                Err(e) => e,
            },
            Err(e) => rpc_error(e),
        },
        None => match read(core, &work.machine, timeout) {
            Ok((d, v)) => Outcome::Read(d, v),
            Err(e) => e,
        },
    };
    (work.machine, result)
}

#[cfg(test)]
mod tests {
    use super::*;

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
