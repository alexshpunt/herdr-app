//! One framed connection to herdr-core through `hc connect`: JSON-RPC on
//! channel 0, terminal byte streams on their own channels.

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HEADER: usize = 9;
const WSL_HELLO_TIMEOUT: Duration = Duration::from_secs(45);
pub const DATA: u8 = 0;
pub const CREDIT: u8 = 1;
pub const CLOSE: u8 = 2;
pub const RESIZE: u8 = 3;
pub const FOCUS: u8 = 4;
pub const FACTS: u8 = 5;
pub const AUTOMATIC_INPUT: u8 = 6;
/// Fork cores send input rejections on kind 7; upstream cores negotiate size control on kind 7.
pub const INPUT_REJECTED: u8 = 7;
const SIZE_CONTROL: u8 = 7;
/// What the core lets an exec stream's stdin take before it reads some (the same as its stdout window).
const STDIN_WINDOW: usize = 256 * 1024;

pub enum Stream {
    Data(Vec<u8>),
    InputRejected(String),
    SizeControl { cols: u16, rows: u16, leads: bool },
    /// The core ended the stream; the payload says why (e.g. the program exited).
    Closed(Value),
    /// The connection to the core dropped. The program is most likely still
    /// running (cores restart and their programs survive), so reattach later.
    Lost,
}

// Keep inferred times separate from the core's raw status_ms exposed by terminals().
pub const AGENT_SINCE: &str = "agent_since";

pub fn status_word(report: &Value) -> &Value {
    report.get("state").unwrap_or(if report.is_string() { report } else { &Value::Null })
}

pub fn agent_since(record: &Value) -> Option<u64> {
    record[AGENT_SINCE].as_u64().or_else(|| record["status_ms"].as_u64()).filter(|&ms| ms > 0)
}

/// Event streams are lines; DATA frame boundaries can fall anywhere in a line.
#[derive(Default)]
pub struct EventLines {
    pending: Vec<u8>,
    /// The last event applied: older ones were in the snapshot.
    seq: u64,
    /// Every terminal the stream describes, in its order (schema/README.md, Events).
    terminals: Vec<Value>,
    /// Each terminal's highest `herdr.seen` among the label changes since the
    /// last `take_seen`: `terminals` keeps only the last, which may hide a
    /// write of ours under a later, lower one (docs/labels.md).
    seen: HashMap<String, u64>,
    pi_crashes: HashMap<String, Value>,
    /// A fresh snapshot replaced the terminals since the last `take_seen`.
    resynced: bool,
}

/// What a push changed.
#[derive(Default)]
pub struct Pushed {
    /// Events were missed: read layout documents again.
    pub docs: bool,
    /// Latest layout document event seen on each machine in this batch.
    pub layout_versions: HashMap<String, u64>,
    /// A local parked-agent document changed.
    pub parked_docs: bool,
    /// A mailbox or ownership document changed; the relation cache filters by key.
    pub ownership_docs: std::collections::HashSet<(String, String)>,
    /// Remote-wait registration documents changed on these machines.
    pub remote_watch_docs: std::collections::HashSet<(String, String)>,
    /// Terminal records explicitly removed from the event stream.
    pub removed_terminals: std::collections::HashSet<String>,
    pub terminals: bool,
    /// A finished terminal may have changed, so its helper projection must be refreshed.
    pub finished_helpers: bool,
    /// Older cores omit the replacement PID on wake; refresh their snapshot.
    pub woke: bool,
}

impl Pushed {
    pub fn merge(&mut self, other: Self) {
        self.docs |= other.docs;
        self.parked_docs |= other.parked_docs;
        self.terminals |= other.terminals;
        self.finished_helpers |= other.finished_helpers;
        self.woke |= other.woke;
        self.ownership_docs.extend(other.ownership_docs);
        self.remote_watch_docs.extend(other.remote_watch_docs);
        self.removed_terminals.extend(other.removed_terminals);
        for (machine, version) in other.layout_versions {
            self.layout_versions.insert(machine, version);
        }
    }
}

impl EventLines {
    /// From `events.subscribe`'s reply: its `seq` and `terminals`.
    pub fn new(snapshot: &Value) -> Self {
        let terminals = snapshot["terminals"].as_array().cloned().unwrap_or_default();
        EventLines { seq: snapshot["seq"].as_u64().unwrap_or(0), terminals, resynced: true, ..Default::default() }
    }

    /// Candidates for ownership reads, newest finished first.
    pub fn finished_helpers(&self) -> Value {
        let mut records: Vec<Value> = self.terminals.iter().filter_map(|t| {
            if t["state"] != "finished" || !t["address"].as_str().is_some_and(|s| !s.is_empty()) {
                return None;
            }
            let mut t = t.clone();
            crate::agents::project_exit_fallback(&mut t);
            (t["dormant_pi_session"].is_string()
                || t["labels"]["herdr.helper-owner"].is_string()
                || t["labels"]["herdr.pi"].is_string()).then_some(t)
        }).collect();
        records.sort_by(|a, b| b["finished_ms"].as_u64().unwrap_or(0).cmp(&a["finished_ms"].as_u64().unwrap_or(0))
            .then_with(|| a["address"].as_str().cmp(&b["address"].as_str())));
        Value::Array(records.into_iter().map(|t| {
            let mut record = json!({
                "address": t["address"], "name": t["name"], "state": t["state"],
                "labels": t["labels"], "finished_ms": t["finished_ms"]
            });
            if t["dormant_pi_session"].is_string() {
                record["dormant_pi_session"] = t["dormant_pi_session"].clone();
            }
            record
        }).collect())
    }

    /// The `herdr.seen` values that went by, and whether a snapshot replaced everything.
    pub fn take_seen(&mut self) -> (HashMap<String, u64>, bool) {
        (std::mem::take(&mut self.seen), std::mem::take(&mut self.resynced))
    }

    fn note_seen(&mut self, address: &Value, labels: &Value) {
        let (Some(address), Some(seen)) = (address.as_str(), labels["herdr.seen"].as_str().and_then(|s| s.parse::<u64>().ok())) else { return };
        let high = self.seen.entry(address.to_owned()).or_default();
        *high = (*high).max(seen);
    }

    /// The placed or adoptable terminal states, as `terminal.list` puts them.
    pub fn live(&self) -> Value {
        let live: Vec<Value> = self.terminals.iter()
            .filter(|t| matches!(t["state"].as_str(), Some("live" | "asleep" | "waking")))
            .cloned()
            .map(|mut record| {
                use crate::agents::{PI_CRASH, crash_signal};
                if let Some(crash) = record["address"].as_str().and_then(|address| self.pi_crashes.get(address))
                    && crash_signal(&record, crash).is_some()
                {
                    record[PI_CRASH] = crash.clone();
                }
                record
            }).collect();
        json!({ "terminals": live })
    }

    /// Parent references from cores may still use host names. All app
    /// consumers need the same addresses as the terminal records themselves.
    pub fn live_for(&self, hello: &Value, machines: &Value) -> Value {
        let mut live = self.live();
        for terminal in live["terminals"].as_array_mut().into_iter().flatten() {
            let Some(parent) = terminal["parent"].as_str() else { continue };
            let Some((prefix, id)) = parent.split_once('/') else { continue };
            let local = [hello["core"]["id"].as_str(), hello["core"]["name"].as_str()].contains(&Some(prefix));
            if local {
                terminal["parent"] = id.into();
                continue;
            }
            let known = machines["machines"].as_array().into_iter().flatten();
            // Preserve normalized names before considering a core's host name.
            let machine = known.clone().find(|m| m["name"] == prefix || m["id"] == prefix)
                .or_else(|| {
                    let mut hosts = known.filter(|m| m["host"] == prefix);
                    match (hosts.next(), hosts.next()) {
                        (Some(machine), None) => Some(machine),
                        _ => None,
                    }
                });
            let Some(name) = machine.and_then(|m| m["name"].as_str()) else { continue };
            terminal["parent"] = format!("{name}/{id}").into();
        }
        live
    }

    pub fn push(&mut self, bytes: &[u8]) -> Pushed {
        self.pending.extend_from_slice(bytes);
        let mut consumed = 0;
        let mut pushed = Pushed::default();
        let lines: Vec<Value> = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .map(|(i, _)| {
                let line = serde_json::from_slice::<Value>(&self.pending[consumed..i]).unwrap_or_default();
                consumed = i + 1;
                line
            })
            .collect();
        self.pending.drain(..consumed);
        for line in lines {
            let p = &line["params"];
            match line["method"].as_str() {
                Some("missed") => {
                    self.terminals = p["terminals"].as_array().cloned().unwrap_or_default();
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    self.resynced = true;
                    pushed.docs = true;
                    pushed.terminals = true;
                    pushed.finished_helpers = true;
                }
                Some("event") if p["seq"].as_u64().is_none_or(|s| s > self.seq) => {
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    if p["type"] == "doc" {
                        match p["data"]["name"].as_str() {
                            Some("herdr-app") => {
                                let machine = p["machine"].as_str().unwrap_or_default();
                                if let Some(version) = p["data"]["version"].as_u64() {
                                    pushed.layout_versions.insert(machine.to_owned(), version);
                                } else {
                                    pushed.docs = true;
                                }
                            }
                            Some(name) if crate::parked::is_doc_name(name)
                                && p["machine"].as_str().unwrap_or_default().is_empty() => {
                                pushed.parked_docs = true;
                            }
                            Some(name) if name.starts_with("rw.") => {
                                let machine = p["machine"].as_str().unwrap_or_default();
                                pushed.remote_watch_docs.insert((machine.to_owned(), name.to_owned()));
                            }
                            Some(name) if name.starts_with("ho.") => {
                                let machine = p["machine"].as_str().unwrap_or_default();
                                pushed.ownership_docs.insert((machine.to_owned(), name.to_owned()));
                            }
                            None => pushed.docs = true,
                            Some(_) => {}
                        }
                    } else {
                        if p["type"] == "removed" && let Some(address) = p["terminal"].as_str() {
                            pushed.removed_terminals.insert(address.to_owned());
                        }
                        pushed.terminals |= self.apply_with_finished(p, &mut pushed.finished_helpers);
                        pushed.woke |= p["type"] == "woke" && p["data"]["pid"].as_u64().is_none();
                    }
                }
                _ => {}
            }
        }
        pushed
    }

    /// One event's change to the terminal it names (schema/README.md, Events).
    #[cfg(test)]
    fn apply(&mut self, p: &Value) -> bool {
        self.apply_with_finished(p, &mut false)
    }

    fn apply_with_finished(&mut self, p: &Value, finished_helpers: &mut bool) -> bool {
        let (kind, address, data) = (p["type"].as_str().unwrap_or_default(), &p["terminal"], &p["data"]);
        if matches!(kind, "created" | "restarted" | "labels") {
            self.note_seen(address, &data["labels"]);
        }
        let at = self.terminals.iter().position(|t| &t["address"] == address);
        let whole = match kind {
            "created" | "restarted" => Some(data),
            "labels" | "exit_fallback_started" => data.get("record"),
            _ => None,
        };
        // A whole replacement can introduce a finished terminal; any event on an
        // existing finished terminal may alter or remove its helper projection.
        *finished_helpers |= at.is_some_and(|i| self.terminals[i]["state"] == "finished")
            || whole.is_some_and(|record| record["state"] == "finished")
            || (at.is_some() && kind == "finished");
        if let Some(record) = whole {
            if kind == "exit_fallback_started" && let Some(address) = address.as_str() {
                self.pi_crashes.remove(address);
            }
            match at {
                Some(i) => {
                    let prev = &self.terminals[i];
                    let mut record = record.clone();
                    if kind == "labels"
                        && status_word(&prev["status"]) == status_word(&record["status"])
                        && let Some(since) = agent_since(prev)
                    {
                        record[AGENT_SINCE] = since.into();
                    }
                    self.terminals[i] = record;
                }
                None => self.terminals.push(record.clone()),
            }
            return true;
        }
        let Some(i) = at else { return false };
        if matches!(kind, "removed" | "finished")
            && let Some(address) = address.as_str()
        {
            self.pi_crashes.remove(address);
        }
        if kind == "removed" {
            self.terminals.remove(i);
            return true;
        }
        let t = &mut self.terminals[i];
        if kind == "lost" && data["reason"] == "signaled"
            && let (Some(address), Some(signal), Some(pi)) =
                (address.as_str(), data["signal"].as_i64(), crate::agents::pi_label(t))
            && crate::agents::current_pi(t)
        {
            // The next "restarted" event replaces the live record and clears its signal.
            self.pi_crashes.insert(address.into(), json!({
                "pid":pi["pid"],"session":pi["session"],"signal":signal,
            }));
        }
        let mut set = |keys: &[&str]| keys.iter().for_each(|k| t[*k] = data[*k].clone());
        match kind {
            "finished" | "lost" => {
                set(&["reason", "exit_code", "signal", "finished_ms"]);
                t["state"] = if kind == "lost" { "live" } else { "finished" }.into();
                if kind == "lost" {
                    t["pid"] = Value::Null;
                }
                t.as_object_mut().map(|r| r.remove("foreground"));
            }
            "slept" => {
                t["state"] = "asleep".into();
                t["slept_at"] = data["at"].clone();
                // The sleep operation has finished; snapshots can carry the in-flight flag.
                t.as_object_mut().map(|r| r.remove("sleeping"));
                t["pid"] = Value::Null;
                t.as_object_mut().map(|r| r.remove("wake_attempt_id"));
                t.as_object_mut().map(|r| r.remove("foreground"));
                t.as_object_mut().map(|r| r.remove("wake_error"));
            }
            "waking" => {
                t["state"] = "waking".into();
                t.as_object_mut().map(|r| r.remove("wake_error"));
                t["wake_attempt_id"] = data["wake_attempt_id"].clone();
            }
            "woke" => {
                t["state"] = "live".into();
                t["pid"] = data["pid"].clone();
                t.as_object_mut().map(|r| r.remove("wake_error"));
                t.as_object_mut().map(|r| r.remove("wake_attempt_id"));
                t.as_object_mut().map(|r| r.remove("slept_at"));
            }
            "wake_failed" => {
                t["state"] = "asleep".into();
                t["wake_error"] = data["reason"].clone();
                t["wake_attempt_id"] = data["wake_attempt_id"].clone();
            }
            "status" => {
                let changed = status_word(&t["status"]) != status_word(&data["status"]);
                if let Some(ms) = data["status_ms"].as_u64().filter(|&ms| ms > 0) {
                    t[AGENT_SINCE] = ms.into();
                } else if changed {
                    t[AGENT_SINCE] = crate::model::now_ms().into();
                }
                for key in ["status", "records", "reported"] { t[key] = data[key].clone(); }
            }
            "sleep_options" => set(&["sleep_after", "effective_sleep_after", "sleep_after_source", "hold"]),
            "turn" => set(&["turn"]),
            "title" => set(&["title"]),
            "labels" => set(&["labels"]),
            "keep" => {
                t["keep"] = data["keep"].clone();
                if data.get("exit_fallback_started").is_some_and(Value::is_null) {
                    t.as_object_mut().map(|record| record.remove("exit_fallback_started"));
                }
                if let Some(recover) = data.get("recover") {
                    // A core with the durable record may send the record itself: its command is what recovers.
                    t["recover"] = recover.get("command").unwrap_or(recover).clone();
                }
            }
            "size" => set(&["cols", "rows"]),
            "foreground" => t["foreground"] = data.clone(),
            _ => return false,
        }
        if matches!(kind, "keep" | "slept" | "waking" | "woke" | "wake_failed" | "finished" | "lost") {
            refresh_restartable(t);
        }
        true
    }
}

/// Events don't carry `restartable`, so it follows the record's other fields.
/// Only a core that supports `terminal.restart` sends the key at all.
fn refresh_restartable(t: &mut Value) {
    if t.get("restartable").is_none() { return; }
    t["restartable"] = (t["keep"] == true
        && t["recover"].as_array().is_some_and(|argv| !argv.is_empty())
        && matches!(t["state"].as_str(), Some("live" | "asleep"))
        && t["sleeping"] != true)
    .into();
}

// Unknown channels can precede their opening reply. Bound that speculative window;
// on overflow, report loss instead of silently delivering an incomplete stream.
const SPECULATIVE_BYTES: usize = 1024 * 1024;
const SPECULATIVE_FRAMES: usize = 1024;
// A peer that never replies cannot be allowed to retain cancellation IDs forever.
const CANCELLED_OPENINGS_LIMIT: usize = 128;

fn stream_size(item: &Stream) -> usize {
    match item {
        Stream::Data(bytes) => bytes.len(),
        Stream::InputRejected(message) => message.len(),
        Stream::SizeControl { .. } => 5,
        Stream::Closed(value) => value.to_string().len(),
        Stream::Lost => 0,
    }
}

#[derive(Default)]
struct Routes {
    closed: bool,
    writer: Option<mpsc::Sender<Vec<u8>>>,
    cancelled_openings: HashSet<u64>,
    automatic_input: HashSet<u32>,
    replies: HashMap<u64, mpsc::Sender<Result<Value, Value>>>,
    streams: HashMap<u32, async_channel::Sender<Stream>>,
    /// Opening calls and channels whose replies have arrived but are not installed yet.
    opening: HashSet<u64>,
    opening_baselines: HashMap<u64, u32>,
    reservations: HashMap<u64, u32>,
    early: HashMap<u32, Vec<Stream>>,
    speculative: HashMap<u32, Vec<Stream>>,
    speculative_ambiguous: HashSet<u32>,
    speculative_bytes: usize,
    speculative_frames: usize,
    speculative_lost: bool,
    /// Core allocates channels monotonically on a connection. Older IDs are ambiguous
    /// if reused: an unassigned frame could belong to the previous occupant.
    highest_channel: u32,
    /// What the core has taken of the bytes written to an exec stream's stdin.
    credits: HashMap<u32, Arc<StdinCredit>>,
}
impl Routes {
    fn clear_speculative_if_idle(&mut self) {
        if self.opening.is_empty() {
            self.speculative.clear();
            self.speculative_ambiguous.clear();
            self.speculative_bytes = 0;
            self.speculative_frames = 0;
            self.speculative_lost = false;
        }
    }

    fn close_channel(&self, channel: u32) {
        if !self.closed {
            if let Some(writer) = &self.writer { let _ = writer.send(encode(channel, CLOSE, &[])); }
        }
    }

    fn reply(&mut self, id: u64, result: Result<Value, Value>) {
        let opening = self.opening.remove(&id);
        let cancelled = self.cancelled_openings.remove(&id);
        let baseline = self.opening_baselines.remove(&id).unwrap_or(0);
        let channel = (opening || cancelled).then(|| result.as_ref().ok()?.get("channel")?.as_u64().and_then(|n| u32::try_from(n).ok())).flatten();
        if cancelled {
            if let Some(channel) = channel {
                let items = self.speculative.remove(&channel).unwrap_or_default();
                self.speculative_frames -= items.len();
                self.speculative_bytes -= items.iter().map(stream_size).sum::<usize>();
                self.speculative_ambiguous.remove(&channel);
                self.highest_channel = self.highest_channel.max(channel);
                if !matches!(items.last(), Some(Stream::Closed(_))) { self.close_channel(channel); }
            }
        } else if let Some(tx) = self.replies.remove(&id) {
            if let Some(channel) = channel {
                let items = self.speculative.remove(&channel).unwrap_or_default();
                self.speculative_frames -= items.len();
                self.speculative_bytes -= items.iter().map(stream_size).sum::<usize>();
                let ambiguous = self.speculative_ambiguous.remove(&channel)
                    || (!items.is_empty() && (channel <= baseline || !self.cancelled_openings.is_empty()));
                self.highest_channel = self.highest_channel.max(channel);
                let lost = ambiguous || self.speculative_lost;
                if lost && !matches!(items.last(), Some(Stream::Closed(_))) { self.close_channel(channel); }
                self.early.insert(channel, if lost { vec![Stream::Lost] } else { items });
                self.reservations.insert(id, channel);
            }
            if tx.send(result).is_err() {
                self.cancel_reservation(id);
            }
        }
        self.clear_speculative_if_idle();
    }

    fn cancel_reservation(&mut self, id: u64) -> bool {
        if self.opening.remove(&id) && !self.closed {
            // Buffered frames may belong to this opening, even if its late reply
            // arrives before the other opening's reply.
            self.speculative_ambiguous.extend(self.speculative.keys().copied());
            self.cancelled_openings.insert(id);
        }
        self.opening_baselines.remove(&id);
        if let Some(channel) = self.reservations.remove(&id) {
            if let Some(items) = self.early.remove(&channel) {
                if !matches!(items.last(), Some(Stream::Closed(_) | Stream::Lost)) { self.close_channel(channel); }
            }
        }
        self.clear_speculative_if_idle();
        if !self.closed && self.cancelled_openings.len() >= CANCELLED_OPENINGS_LIMIT {
            self.closed = true;
            return true;
        }
        false
    }

    fn frame(&mut self, channel: u32, item: Stream) {
        let closing = matches!(item, Stream::Closed(_));
        if let Some(tx) = self.streams.get(&channel) {
            let _ = tx.try_send(item);
        } else if let Some(early) = self.early.get_mut(&channel) {
            // Ignore anything after an end, even before the caller installs the stream.
            if !matches!(early.last(), Some(Stream::Closed(_) | Stream::Lost)) {
                let size = early.iter().map(stream_size).sum::<usize>();
                if early.len() >= SPECULATIVE_FRAMES || stream_size(&item) > SPECULATIVE_BYTES.saturating_sub(size) {
                    early.clear();
                    early.push(Stream::Lost);
                    if !closing { self.close_channel(channel); }
                } else {
                    early.push(item);
                }
            }
        } else if !self.opening.is_empty() && !self.speculative_lost {
            let size = stream_size(&item);
            if self.speculative_frames == SPECULATIVE_FRAMES || size > SPECULATIVE_BYTES.saturating_sub(self.speculative_bytes) {
                self.speculative.clear();
                self.speculative_ambiguous.clear();
                self.speculative_bytes = 0;
                self.speculative_frames = 0;
                self.speculative_lost = true;
            } else {
                if channel <= self.highest_channel || !self.cancelled_openings.is_empty() {
                    self.speculative_ambiguous.insert(channel);
                }
                let items = self.speculative.entry(channel).or_default();
                if !matches!(items.last(), Some(Stream::Closed(_) | Stream::Lost)) {
                    items.push(item);
                    self.speculative_bytes += size;
                    self.speculative_frames += 1;
                }
            }
        }
        if closing {
            self.automatic_input.remove(&channel);
            self.streams.remove(&channel);
            self.credits.remove(&channel);
        }
    }

    /// Drain the reply-to-install race without resurrecting a stream that already closed.
    fn install(&mut self, channel: u32, tx: async_channel::Sender<Stream>) -> bool {
        let mut closed = self.closed;
        let mut saw_end = false;
        for item in self.early.remove(&channel).unwrap_or_default() {
            saw_end |= matches!(item, Stream::Closed(_) | Stream::Lost);
            closed |= matches!(item, Stream::Closed(_) | Stream::Lost);
            let _ = tx.try_send(item);
        }
        if self.closed && !saw_end { let _ = tx.try_send(Stream::Lost); }
        if !closed { self.streams.insert(channel, tx); }
        closed
    }
}

/// How many bytes may still be written to an exec stream's stdin: the core
/// grants a window and gives bytes back as the program reads them.
pub struct StdinCredit {
    left: Mutex<usize>,
    more: std::sync::Condvar,
}

impl StdinCredit {
    fn new(window: usize) -> Arc<Self> {
        Arc::new(Self { left: Mutex::new(window), more: std::sync::Condvar::new() })
    }

    fn grant(&self, n: usize) {
        *self.left.lock().unwrap() += n;
        self.more.notify_all();
    }

    /// Waits until some credit is left and takes at most `want` of it; `None`
    /// when `give_up` says so (checked every 50 ms) before then.
    pub fn take(&self, want: usize, give_up: impl Fn() -> bool) -> Option<usize> {
        let mut left = self.left.lock().unwrap();
        while *left == 0 {
            if give_up() { return None; }
            left = self.more.wait_timeout(left, Duration::from_millis(50)).unwrap().0;
        }
        let n = want.min(*left);
        *left -= n;
        Some(n)
    }
}

/// A program running on a machine's core, as `machine.exec_stream` opens it.
pub struct ExecStream {
    pub channel: u32,
    /// Its stdout (`Stream::Data`), then why it ended (`Stream::Closed`).
    pub stream: async_channel::Receiver<Stream>,
    pub stdin: Arc<StdinCredit>,
}

/// The supported core API generation; a generation change requires a matching app update.
pub const GENERATION: u64 = 1;
/// What the app calls on the core: a core without one of them can't run it.
pub const USES: &[&str] = &["terminal.run", "terminal.list", "terminal.get", "terminal.read", "terminal.send", "terminal.interrupt", "terminal.kill", "terminal.label", "terminal.attach", "terminal.keep", "machine.exec", "doc.get", "doc.set", "events.subscribe"];

/// The core's hello feature for the durable recovery record (`terminal.run` and `terminal.keep`
/// take `recover: {command, folder, env}`). Without it the old one-shot `recover` argv stays in use.
pub const RECOVERY_RECORD: &str = "recovery_record";
/// Core can hand the same kept PTY to a login shell after the root process exits.
const EXIT_FALLBACK: &str = "exit_fallback";
/// Require readiness and correct handoff of the inherited fence as well as a shell fallback.
const LOGIN_EXIT_FALLBACK_FEATURES: &[&str] = &[
    EXIT_FALLBACK,
    "exit_fallback_ready",
    "exit_fallback_fenced_recovery",
];

/// What an agent launch tells the core about bringing the agent back: the terminal's name and,
/// for a Pi, the command that reopens it before the Pi itself has set a better one.
#[derive(Clone, Debug, Default)]
pub struct Relaunch {
    pub name: Option<String>,
    /// The Pi launch without its first task message and with `--herdr-workflow-recovery`.
    pub command: Option<Vec<String>>,
    /// The target's own interactive shell, armed before the first Pi starts.
    pub exit_shell: Option<Vec<String>>,
    /// A headless agent: its Pi gets `HERDR_HEADLESS=1`, also from a recovery record.
    pub headless: bool,
    /// The launch carries `--herdr-guest`, including when wrapped as a PowerShell command.
    pub guest: bool,
    /// A validated environment captured with a headless bookmark, overriding Core's current values.
    pub restore_env: Option<std::collections::BTreeMap<String, String>>,
    /// A paneless helper's parent on the target Core.
    pub parent: Option<String>,
}

/// Validate a saved launch environment before it reaches Core, including when
/// it comes from an edited bookmark. `None` leaves an ordinary launch alone.
pub(crate) fn restore_env(value: Option<&Value>) -> std::result::Result<Option<std::collections::BTreeMap<String, String>>, String> {
    let Some(value) = value else { return Ok(None) };
    let fields = value.as_object().ok_or("The parked agent's saved environment is invalid")?;
    let mut env = std::collections::BTreeMap::new();
    for (name, value) in fields {
        let value = value.as_str().ok_or("The parked agent's saved environment is invalid")?;
        if !crate::pi_install::recordable_env(name) || value.contains('\0') {
            return Err("The parked agent's saved environment contains an unsupported variable or value".into());
        }
        env.insert(name.clone(), value.to_owned());
    }
    Ok(Some(env))
}

impl Relaunch {
    /// The `recover` parameter: only the allow-listed launch variables of this computer travel
    /// with it (see `pi_install::recovery_env`); another machine's core has its own.
    fn record(&self, folder: &Option<String>, on: Option<&str>) -> Option<Value> {
        let command = self.command.as_ref().filter(|command| !command.is_empty())?;
        // The target's login launcher reconstructs its own environment, even
        // when this App calls a WSL Core its local machine.
        let mut env = if let Some(saved) = &self.restore_env {
            json!(saved)
        } else if self.exit_shell.is_some() {
            json!({})
        } else {
            crate::pi_install::recovery_env(on, std::env::vars())
        };
        if self.headless { env[crate::helper_relations::HEADLESS_ENV] = json!("1"); }
        if self.guest || command.iter().any(|arg| arg == "--herdr-guest") { env["HERDR_GUEST"] = json!("1"); }
        let mut record = json!({"command": command, "env": env});
        if let Some(folder) = folder.as_deref().filter(|folder| !folder.is_empty()) { record["folder"] = json!(folder); }
        Some(record)
    }
}

/// The core's spellings of an agent's name, best first: it takes 1-32 of a-z 0-9 - _ . starting
/// with a letter or digit, and not shaped like an address (`t7`), and no two live terminals share one.
fn terminal_names(raw: &str) -> Vec<String> {
    let slug: String = raw.trim().to_ascii_lowercase().chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.') { c } else { '-' })
        .collect();
    let slug = slug.trim_start_matches(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()));
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { return Vec::new(); }
    let candidate = |suffix: &str| {
        let base: String = slug.chars().take(32 - suffix.len()).collect();
        format!("{}{suffix}", base.trim_end_matches('-'))
    };
    let id_shaped = |name: &str| name.strip_prefix('t').is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()));
    ["", "-2", "-3", "-4"].into_iter().map(candidate).filter(|name| !id_shaped(name)).collect()
}

#[derive(Debug)]
pub struct RpcError(pub Value);

impl RpcError {
    pub fn kind(&self) -> Option<&str> { self.0.pointer("/data/kind").and_then(Value::as_str) }
}
impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.get("message").and_then(Value::as_str).unwrap_or("core call failed"))?;
        if let Some(hint) = self.0.pointer("/data/hint").and_then(Value::as_str) { write!(f, " ({hint})")?; }
        Ok(())
    }
}
impl std::error::Error for RpcError {}

pub fn error_kind(error: &anyhow::Error) -> Option<&str> {
    error.downcast_ref::<RpcError>().and_then(RpcError::kind)
}

/// Why a running core can't serve this app.
#[derive(Debug, Clone, PartialEq)]
pub enum Mismatch {
    /// Older than the oldest core this app works with: update the core.
    TooOld { have: String, need: String },
    /// A newer generation than this app speaks: update the app.
    Newer { generation: u64 },
    /// It lacks methods the app calls (an unusual build): update the core.
    Missing(Vec<String>),
}

/// The oldest core this app works with (distribution/core-version).
pub fn core_min() -> &'static str {
    include_str!("../distribution/core-version").trim()
}

fn semver(v: &str) -> (u64, u64, u64) {
    let mut p = v.trim().trim_start_matches("hc ").split(['.', '-']).map(|n| n.parse::<u64>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0))
}

fn supports_headless_version(version: &Value) -> bool {
    version.as_str().and_then(crate::update::fork_order).is_some_and(|(base, build)| {
        base.len() == 3 && build.len() == 2
            && (base.as_slice(), build.as_slice()) >= (&[0, 1, 23][..], &[43, 1][..])
    })
}

pub fn legacy_child_lifetime(version: &Value) -> bool {
    version.as_str().is_some_and(|v| semver(v) < (0, 1, 13))
}

/// Whether a core's hello says it can serve this app.
pub fn check(hello: &Value) -> Result<(), Mismatch> {
    let generation = hello.get("generation").and_then(Value::as_u64).unwrap_or(0);
    if generation > GENERATION {
        return Err(Mismatch::Newer { generation });
    }
    let have = hello.get("version").and_then(Value::as_str).unwrap_or("0.0.0").to_owned();
    if generation < GENERATION || semver(&have) < semver(core_min()) {
        return Err(Mismatch::TooOld { have, need: core_min().to_owned() });
    }
    let methods: Vec<&str> = hello.get("methods").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let missing: Vec<String> = USES.iter().filter(|m| !methods.contains(m)).map(|m| m.to_string()).collect();
    if missing.is_empty() { Ok(()) } else { Err(Mismatch::Missing(missing)) }
}

pub struct Core {
    /// What the core said when we connected (generation, version, methods).
    pub hello: Value,
    /// Frames for the writer thread: a core that stops reading never blocks the caller (the UI).
    writer: mpsc::Sender<Vec<u8>>,
    routes: Arc<Mutex<Routes>>,
    next_id: AtomicU64,
    child: Mutex<Child>,
    /// Closes when the connection to the core drops.
    lost: async_channel::Receiver<()>,
}

/// Check the live target Core, not the viewer's Core, before a peer headless launch.
pub fn peer_supports_headless(core: &Core, name: &str) -> bool {
    core.call_timeout("machine.list", json!({}), Duration::from_secs(10)).ok()
        .is_some_and(|listing| peer_headless_from(&listing, name))
}

fn peer_headless_from(listing: &Value, name: &str) -> bool {
    listing["machines"].as_array().is_some_and(|machines| machines.iter().any(|machine|
        machine["name"] == name && machine["state"] == "connected"
            && supports_headless_version(&machine["version"])
    ))
}

/// Recheck the target immediately before arming a direct chat's fallback.
pub fn peer_supports_login_exit_fallback(core: &Core, name: &str) -> bool {
    core.call_timeout("machine.list", json!({}), Duration::from_secs(10)).ok()
        .is_some_and(|listing| peer_login_exit_fallback_from(&listing, name))
}

fn peer_login_exit_fallback_from(listing: &Value, name: &str) -> bool {
    listing["machines"].as_array().is_some_and(|machines| machines.iter().any(|machine|
        machine["name"] == name && machine["state"] == "connected"
            && LOGIN_EXIT_FALLBACK_FEATURES.iter().all(|feature|
                machine["features"].as_array().is_some_and(|features| features.iter().any(|f| f.as_str() == Some(feature))))
    ))
}

/// Read the initiating core's configured machines, independent of live terminals.
pub fn machine_catalog(core: &Core) -> Result<Value, String> {
    let listing = core.call("machine.list", json!({})).map_err(|e| format!("{e:#}"))?;
    machine_catalog_from(&core.hello, &listing)
}

fn machine_catalog_from(hello: &Value, listing: &Value) -> Result<Value, String> {
    let local = &hello["core"];
    let name = local["name"].as_str().ok_or("Core did not report its name")?;
    let id = local["id"].as_str().ok_or("Core did not report its id")?;
    let machines = listing["machines"].as_array().ok_or("Core returned an invalid machine list")?;
    let machines: Result<Vec<_>, String> = machines.iter().filter(|machine| machine["temporary"] != true).map(|machine| {
        let name = machine["name"].as_str().ok_or("Core returned a machine without a name")?;
        Ok(json!({"name":name, "id":machine["id"], "state":machine["state"]}))
    }).collect();
    Ok(json!({"local":{"name":name,"id":id},"machines":machines?}))
}

pub struct Attached {
    pub size_control: bool,
    pub channel: u32,
    pub stream: async_channel::Receiver<Stream>,
    pub terminal: Value,
}

fn encode(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn read_frame(r: &mut impl Read) -> Option<(u32, u8, Vec<u8>)> {
    let mut h = [0u8; HEADER];
    r.read_exact(&mut h).ok()?;
    let channel = u32::from_le_bytes(h[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(h[5..9].try_into().unwrap()) as usize;
    let mut payload = vec![0; len];
    r.read_exact(&mut payload).ok()?;
    Some((channel, h[4], payload))
}

#[derive(Debug)]
pub struct ConnectError(pub String);

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ConnectError {}

fn connect_error(stderr: &str) -> Option<ConnectError> {
    let reply: Value = serde_json::from_str(stderr.trim()).ok()?;
    let error = reply.get("error")?;
    let message = error.get("message")?.as_str()?;
    Some(ConnectError(match error.get("hint").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(hint) => format!("{message}\n\n{hint}"),
        None => message.to_owned(),
    }))
}

fn read_hello(stdin: &mut impl Write, stdout: &mut impl BufRead) -> Result<Value> {
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"hello\",\"params\":{\"framed\":true}}\n")?;
    let mut line = String::new();
    stdout.read_line(&mut line)?;
    serde_json::from_str(&line).context("bad hello reply from core")
}

impl Core {
    /// Connects to the user's core (starting it if needed) and switches to framed mode.
    pub fn connect() -> Result<Arc<Core>> {
        let mut child = crate::core_bin::command()
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run `hc connect`: is herdr-core installed?")?;
        let mut stderr = child.stderr.take().unwrap();
        let (error_tx, errors) = mpsc::channel();
        std::thread::Builder::new().name("hc-stderr".into()).spawn(move || {
            let mut captured = Vec::new();
            let mut buffer = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buffer) {
                if n == 0 { break; }
                let _ = std::io::stderr().write_all(&buffer[..n]);
                captured.extend_from_slice(&buffer[..n.min(65536 - captured.len())]);
            }
            let _ = error_tx.send(String::from_utf8_lossy(&captured).into_owned());
        })?;
        let mut stdin = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let hello = if let Some(distro) = crate::wsl::active() {
            let (send, receive) = mpsc::channel();
            match std::thread::Builder::new().name("hc-wsl-hello".into()).spawn(move || {
                let result = read_hello(&mut stdin, &mut reader).map(|hello| (stdin, reader, hello));
                let _ = send.send(result);
            }) {
                Ok(_) => match receive.recv_timeout(WSL_HELLO_TIMEOUT) {
                    Ok(result) => result,
                    Err(mpsc::RecvTimeoutError::Timeout) => Err(ConnectError(format!(
                        "herdr-core in WSL ({distro}) did not respond within {} seconds. Try again once the distribution is ready.",
                        WSL_HELLO_TIMEOUT.as_secs(),
                    )).into()),
                    Err(error) => Err(error.into()),
                },
                Err(error) => Err(error.into()),
            }
        } else {
            read_hello(&mut stdin, &mut reader).map(|hello| (stdin, reader, hello))
        };
        let (mut stdin, mut reader, hello) = match hello {
            Ok(connected) => connected,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if error.is::<ConnectError>() { return Err(error); }
                if let Some(error) = connect_error(&errors.recv_timeout(Duration::from_secs(1)).unwrap_or_default()) { return Err(error.into()); }
                return Err(error);
            }
        };
        if let Some(err) = hello.get("error") {
            bail!("core refused hello: {err}");
        }
        let size_control_frames = hello.get("result").and_then(|h| h.get("features")).and_then(Value::as_array)
            .is_some_and(|features| features.iter().any(|f| f == "size_control"));

        let (writer, frames) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new().name("hc-writer".into()).spawn(move || {
            while let Ok(frame) = frames.recv() {
                if stdin.write_all(&frame).is_err() {
                    break;
                }
            }
        })?;

        let routes = Arc::new(Mutex::new(Routes { writer: Some(writer.clone()), ..Routes::default() }));
        let (lost_tx, lost) = async_channel::bounded::<()>(1);
        let core = Arc::new(Core {
            hello: hello.get("result").cloned().unwrap_or(Value::Null),
            writer,
            routes: routes.clone(),
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            lost,
        });
        std::thread::Builder::new().name("hc-reader".into()).spawn(move || {
            let _lost_tx = lost_tx;
            while let Some((channel, kind, payload)) = read_frame(&mut reader) {
                let mut r = routes.lock().unwrap();
                if r.closed { break; }
                if channel == 0 {
                    let Ok(msg) = serde_json::from_slice::<Value>(&payload) else { continue };
                    let Some(id) = msg.get("id").and_then(Value::as_u64) else { continue };
                    r.reply(id, match msg.get("error") {
                        Some(e) => Err(e.clone()),
                        None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                    });
                    continue;
                }
                if kind == CREDIT {
                    if let (Some(credit), 4) = (r.credits.get(&channel), payload.len()) {
                        credit.grant(u32::from_le_bytes(payload[..4].try_into().unwrap()) as usize);
                    }
                    continue;
                }
                let item = if kind == SIZE_CONTROL && size_control_frames {
                    let [c0, c1, r0, r1, flags] = payload.as_slice() else { continue };
                    Stream::SizeControl {
                        cols: u16::from_le_bytes([*c0, *c1]),
                        rows: u16::from_le_bytes([*r0, *r1]),
                        leads: flags & 1 != 0,
                    }
                } else {
                    match kind {
                        DATA => Stream::Data(payload),
                        INPUT_REJECTED => Stream::InputRejected(String::from_utf8_lossy(&payload).into_owned()),
                        CLOSE => Stream::Closed(serde_json::from_slice(&payload).unwrap_or(Value::Null)),
                        _ => continue,
                    }
                };
                r.frame(channel, item);
            }
            // The core went away: tell every pane, and fail calls still waiting.
            let mut r = routes.lock().unwrap();
            r.closed = true;
            r.automatic_input.clear();
            for early in r.early.values_mut() {
                if !matches!(early.last(), Some(Stream::Closed(_) | Stream::Lost)) {
                    early.push(Stream::Lost);
                }
            }
            r.opening.clear();
            r.cancelled_openings.clear();
            r.opening_baselines.clear();
            r.clear_speculative_if_idle();
            for (_, tx) in r.streams.drain() {
                let _ = tx.try_send(Stream::Lost);
            }
            for (_, tx) in r.replies.drain() {
                let _ = tx.send(Err(json!({"message": "lost the core"})));
            }
        })?;
        crate::wsl::keep_awake(true);
        Ok(core)
    }

    /// Resolves once the connection to the core is gone.
    pub async fn closed(&self) {
        let _ = self.lost.recv().await;
    }

    pub fn send(&self, channel: u32, kind: u8, payload: &[u8]) {
        let _ = self.writer.send(encode(channel, kind, payload));
    }

    pub fn supports(&self, feature: &str) -> bool {
        self.hello["features"].as_array().is_some_and(|fs| fs.iter().any(|f| f.as_str() == Some(feature)))
    }

    /// Only the Core on this connection can safely authorize a direct chat launch.
    pub fn supports_login_exit_fallback(&self) -> bool {
        LOGIN_EXIT_FALLBACK_FEATURES.iter().all(|feature| self.supports(feature))
    }

    /// Headless RPC relies on the fork's kept-terminal writer fencing fixes.
    pub fn supports_headless_rpc(&self) -> bool {
        supports_headless_version(&self.hello["version"])
    }

    pub fn terminal_get(&self, address: &str, fields: &[&str]) -> Result<Value> {
        self.terminal_get_timeout(address, fields, Duration::from_secs(10))
    }

    pub fn terminal_get_timeout(&self, address: &str, fields: &[&str], timeout: Duration) -> Result<Value> {
        let mut params = json!({"terminal":address});
        let pi_identity = fields.contains(&"labels") && fields.contains(&"pid");
        // Projected Pi reads must include the fact that its process exited. A
        // remote peer may not know this field even when the viewer's Core does.
        if self.supports("terminal_get_fields") && !(pi_identity && address.contains('/')) {
            let mut fields = fields.to_vec();
            if pi_identity && self.supports(EXIT_FALLBACK) && !fields.contains(&"exit_fallback_started") {
                fields.push("exit_fallback_started");
            }
            params["fields"] = json!(fields);
        }
        self.call_timeout("terminal.get", params, timeout)
    }

    /// Most label writers only need the mutation to be acknowledged.
    pub fn terminal_label(&self, params: Value) -> Result<()> {
        self.terminal_label_timeout(params, Duration::from_secs(10))
    }

    pub fn terminal_label_timeout(&self, mut params: Value, timeout: Duration) -> Result<()> {
        if self.supports("terminal_label_return_record") {
            params["return_record"] = json!(false);
        }
        self.call_timeout("terminal.label", params, timeout).map(|_| ())
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_timeout(method, params, Duration::from_secs(10))
    }

    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.call_inner(method, params, timeout, false)
    }

    fn call_inner(&self, method: &str, params: Value, timeout: Duration, opening: bool) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut routes = self.routes.lock().unwrap();
            if routes.closed { bail!("{method}: lost the core"); }
            routes.replies.insert(id, tx);
            if opening {
                routes.opening.insert(id);
                let baseline = routes.highest_channel;
                routes.opening_baselines.insert(id, baseline);
            }
        }
        let req = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(0, DATA, req.to_string().as_bytes());
        match rx.recv_timeout(timeout) {
            Ok(Ok(v)) => {
                self.routes.lock().unwrap().reservations.remove(&id);
                Ok(v)
            },
            Ok(Err(e)) => Err(anyhow::Error::new(RpcError(e)).context(method.to_owned())),
            Err(_) => {
                let mut routes = self.routes.lock().unwrap();
                routes.replies.remove(&id);
                let shutdown = routes.cancel_reservation(id);
                drop(routes);
                if shutdown {
                    // Closing the transport releases every remote channel, including
                    // openings whose replies will never reach us.
                    let _ = self.child.lock().unwrap().kill();
                }
                Err(anyhow!("{method}: no reply from core"))
            },
        }
    }

    /// Starts a program in a new core terminal and returns its address (`tN`).
    /// Starts a terminal, here or on another machine (`on`: its name in `hc machine ls`).
    pub fn run(&self, argv: Vec<String>, cwd: Option<String>, labels: Value, on: Option<&str>, size: Option<(u16, u16)>, display: Value) -> Result<String> {
        self.run_agent(argv, cwd, labels, on, size, display, &Relaunch::default())
    }

    /// `run` for an agent: it also gives the terminal its `name` and, when the core keeps a
    /// durable recovery record, the record that relaunches the agent if its program is lost
    /// before the Pi inside has set its own.
    pub fn run_agent(&self, argv: Vec<String>, cwd: Option<String>, labels: Value, on: Option<&str>, size: Option<(u16, u16)>, display: Value, relaunch: &Relaunch) -> Result<String> {
        let mut env = json!({"TERM": "xterm-256color", "COLORTERM": "truecolor", "TERM_PROGRAM": "herdr"});
        if let Some(saved) = &relaunch.restore_env {
            for (name, value) in saved { env[name] = json!(value); }
        }
        if relaunch.headless { env[crate::helper_relations::HEADLESS_ENV] = json!("1"); }
        if relaunch.guest || argv.iter().any(|arg| arg == "--herdr-guest") || relaunch.command.as_ref().is_some_and(|command| command.iter().any(|arg| arg == "--herdr-guest")) {
            env["HERDR_GUEST"] = json!("1");
        }
        let mut params = json!({"argv": argv, "cwd": cwd, "env": env, "labels": labels, "on": on, "keep": true, "display": display});
        if let Some(parent) = &relaunch.parent {
            params["parent"] = json!(parent);
            params["outlive_parent"] = json!(true);
            params["die_with_parent"] = json!(false);
        }
        // Orchestration reports helper stops; Core must not inject a second notice into the owner.
        if params["labels"]["herdr.helper-paneless"] == "true" { params["no_notify"] = json!(true); }
        if let Some(shell) = &relaunch.exit_shell {
            // Launch preparation can outlive a reconnect. Revalidate immediately
            // before sending; only Core can fence a peer reconnect during forwarding.
            let supported = match on {
                Some(name) => peer_supports_login_exit_fallback(self, name),
                None => self.supports_login_exit_fallback(),
            };
            if !supported {
                bail!("This Core connection cannot start a direct Pi chat. Try opening the chat again.");
            }
            params["exit_fallback"] = json!({"argv":shell, "env_policy":"login"});
        }
        // Released cores ignore unknown display and size parameters.
        if let Some((cols, rows)) = size {
            params["size"] = json!({"cols": cols, "rows": rows});
        }
        if let Some(record) = relaunch.record(&cwd, on).filter(|_| self.supports(RECOVERY_RECORD)) {
            params["recover"] = record;
        }
        // A terminal name is unique among live terminals and limited to a-z 0-9 - _ . : another agent
        // may hold it. Then the next free spelling, and at last no name: the agent still starts.
        let names = relaunch.name.as_deref().map(terminal_names).unwrap_or_default();
        let mut tried = names.into_iter();
        loop {
            let name = tried.next();
            match &name {
                Some(name) => params["name"] = json!(name),
                None => { params.as_object_mut().map(|fields| fields.remove("name")); }
            }
            let r = match self.call("terminal.run", params.clone()) {
                Err(e) if name.is_some() && matches!(error_kind(&e), Some("name_taken" | "invalid_params")) && format!("{e:#}").contains("name") => continue,
                r => r?,
            };
            return r.get("address")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("terminal.run returned no address: {r}"));
        }
    }

    /// One subscription includes local and forwarded remote events.
    /// The event stream, and its snapshot (`seq`, `terminals`) to apply it to.
    pub fn subscribe(&self) -> Result<(u32, async_channel::Receiver<Stream>, Value)> {
        let result = self.call_inner("events.subscribe", json!({}), Duration::from_secs(10), true)?;
        let channel = result["channel"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| anyhow!("subscription returned invalid channel"))?;
        let (tx, rx) = async_channel::unbounded();
        let mut r = self.routes.lock().unwrap();
        r.install(channel, tx);
        drop(r);
        self.credit(channel, 1024 * 1024);
        Ok((channel, rx, result))
    }

    pub fn supports_size_control(&self) -> bool {
        self.hello["features"].as_array().is_some_and(|features| features.iter().any(|f| f == "size_control"))
    }

    pub fn attach(&self, terminal: &str, cols: u16, rows: u16, display: Value, resumed: bool) -> Result<Attached> {
        let size_control = self.supports_size_control();
        let mut params = json!({"terminal": terminal, "cols": cols, "rows": rows, "history": 2000, "display": display, "input_rejections": true});
        if size_control {
            params["size_control"] = true.into();
            params["resumed"] = resumed.into();
        }
        let channel_of = |result: &Value| {
            result["channel"].as_u64().and_then(|ch| u32::try_from(ch).ok()).ok_or_else(|| anyhow!("attach returned invalid channel"))
        };
        let mut result = self.call_inner("terminal.attach", params.clone(), Duration::from_secs(10), true)?;
        let mut channel = channel_of(&result)?;
        if size_control && resumed && result["size_control"] != true {
            // The fallback paint may use another viewer's grid. Claim before
            // replay and keep a viewer attached while making the switch.
            params["resumed"] = false.into();
            params["size_control"] = false.into();
            let active = self.call_inner("terminal.attach", params.clone(), Duration::from_secs(10), true);
            self.detach(channel);
            result = active?;
            channel = channel_of(&result)?;
        }
        let (tx, rx) = async_channel::unbounded();
        let mut r = self.routes.lock().unwrap();
        let closed = r.install(channel, tx);
        if !closed && self.hello["features"].as_array().is_some_and(|features| features.iter().any(|f| f == "automatic_input")) && result["automatic_input"] == true {
            r.automatic_input.insert(channel);
        }
        Ok(Attached { channel, stream: rx, terminal: result["terminal"].clone(), size_control: params["size_control"] == true && result["size_control"] == true })
    }

    /// Starts a program on a machine's core (`on`: its name in `hc machine ls`, none: this
    /// computer's core) that runs until it ends or `detach` is called: its stdout arrives as
    /// `Stream::Data` (give each chunk back with `credit`), its stdin is `send`t as DATA
    /// within `stdin`'s window.
    pub fn exec_stream(&self, argv: Vec<String>, cwd: Option<String>, on: Option<&str>) -> Result<ExecStream> {
        let result = self.call_inner("machine.exec_stream", json!({"argv": argv, "cwd": cwd, "on": on}), Duration::from_secs(30), true)?;
        let channel = result["channel"].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or_else(|| anyhow!("exec_stream returned invalid channel"))?;
        let (tx, rx) = async_channel::unbounded();
        let stdin = StdinCredit::new(STDIN_WINDOW);
        let mut r = self.routes.lock().unwrap();
        if r.closed {
            r.early.remove(&channel);
            bail!("machine.exec_stream: lost the core");
        }
        if !r.install(channel, tx) {
            r.credits.insert(channel, stdin.clone());
        }
        Ok(ExecStream { channel, stream: rx, stdin })
    }

    pub fn input(&self, channel: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.send(channel, DATA, bytes);
        }
    }

    /// Close an exec stream's stdin after its input has been sent.
    pub fn close_input(&self, channel: u32) {
        self.send(channel, DATA, &[]);
    }

    /// Terminal-engine replies are not typing. Older paths require legacy DATA.
    pub fn automatic_input(&self, channel: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            let kind = if self.routes.lock().unwrap().automatic_input.contains(&channel) { AUTOMATIC_INPUT } else { DATA };
            self.send(channel, kind, bytes);
        }
    }

    pub fn credit(&self, channel: u32, n: usize) {
        self.send(channel, CREDIT, &(n as u32).to_le_bytes());
    }

    pub fn resize(&self, channel: u32, cols: u16, rows: u16) {
        let mut p = cols.to_le_bytes().to_vec();
        p.extend(rows.to_le_bytes());
        self.send(channel, RESIZE, &p);
    }

    /// This viewer's display facts changed (colors, cell size): the core
    /// answers the program's queries with them.
    pub fn facts(&self, channel: u32, display: &Value) {
        self.send(channel, FACTS, display.to_string().as_bytes());
    }

    pub fn focus(&self, channel: u32, focused: bool) {
        self.send(channel, FOCUS, &[focused as u8]);
    }

    pub fn detach(&self, channel: u32) {
        let mut routes = self.routes.lock().unwrap();
        if let Some(stream) = routes.streams.get(&channel) {
            stream.close();
        } else if !routes.closed && !routes.early.remove(&channel).is_some_and(|items| items.iter().any(|item| matches!(item, Stream::Closed(_)))) {
            // Discard frames already on the wire until CLOSE acknowledges the detach.
            let (discard, _) = async_channel::bounded(1);
            routes.streams.insert(channel, discard);
        }
        routes.automatic_input.remove(&channel);
        routes.credits.remove(&channel);
        drop(routes);
        self.send(channel, CLOSE, &[]);
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A core that is never there, for tests that open the window: every call
/// fails at once, and it never reports the loss (so nothing reconnects).
#[cfg(test)]
pub fn offline() -> Arc<Core> {
    test_core(true).0
}

#[cfg(test)]
fn test_core(closed: bool) -> (Arc<Core>, mpsc::Receiver<Vec<u8>>) {
    let (writer, frames) = mpsc::channel();
    let (lost_tx, lost) = async_channel::bounded(1);
    std::mem::forget(lost_tx);
    let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let core = Arc::new(Core {
        hello: Value::Null,
        writer,
        routes: Arc::new(Mutex::new(Routes { closed, ..Default::default() })),
        next_id: AtomicU64::new(1),
        child: Mutex::new(child),
        lost,
    });
    (core, frames)
}

#[cfg(test)]
fn offline_with_frames() -> (Arc<Core>, mpsc::Receiver<Vec<u8>>) {
    test_core(true)
}

/// An offline core that records the terminal input frames it receives.
#[cfg(test)]
pub fn offline_with_input() -> (Arc<Core>, impl Fn() -> Vec<(u32, Vec<u8>)>) {
    let (core, frames) = offline_with_frames();
    (core, move || frames.try_iter().filter_map(|frame| {
        let (channel, kind, payload) = read_frame(&mut frame.as_slice()).unwrap();
        (channel != 0 && kind == DATA).then_some((channel, payload))
    }).collect())
}

/// A request/reply transport for tests. The handler sees the actual RPCs from Core.
#[cfg(test)]
pub fn test_rpc(handle: impl FnMut(&Value) -> Result<Value, Value> + Send + 'static) -> Arc<Core> {
    test_rpc_with_hello(Value::Null, handle)
}

#[cfg(test)]
pub fn test_rpc_with_hello(hello: Value, mut handle: impl FnMut(&Value) -> Result<Value, Value> + Send + 'static) -> Arc<Core> {
    let (writer, frames) = mpsc::channel::<Vec<u8>>();
    let (lost_tx, lost) = async_channel::bounded(1);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let routes = Arc::new(Mutex::new(Routes::default()));
    let replies = routes.clone();
    std::thread::spawn(move || {
        let _lost = lost_tx;
        while let Ok(frame) = frames.recv() {
            let (channel, kind, payload) = read_frame(&mut frame.as_slice()).unwrap();
            assert_eq!((channel, kind), (0, DATA));
            let request: Value = serde_json::from_slice(&payload).unwrap();
            let reply = replies.lock().unwrap().replies.remove(&request["id"].as_u64().unwrap());
            if let Some(reply) = reply {
                let _ = reply.send(handle(&request));
            }
        }
    });
    Arc::new(Core { hello, writer, routes, next_id: AtomicU64::new(1), child: Mutex::new(child), lost })
}

/// A framed exec-stream peer for tests of stdin, stdout and close ordering.
#[cfg(test)]
pub fn test_exec_stream(output: Vec<u8>) -> (Arc<Core>, mpsc::Receiver<Vec<u8>>) {
    let (writer, frames) = mpsc::channel::<Vec<u8>>();
    let (input_tx, input_rx) = mpsc::channel();
    let (lost_tx, lost) = async_channel::bounded(1);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let routes = Arc::new(Mutex::new(Routes::default()));
    let peer = routes.clone();
    std::thread::spawn(move || {
        let _lost = lost_tx;
        let mut input = Vec::new();
        while let Ok(frame) = frames.recv() {
            let (channel, kind, payload) = read_frame(&mut frame.as_slice()).unwrap();
            if channel == 0 {
                let request: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(request["method"], "machine.exec_stream");
                peer.lock().unwrap().reply(request["id"].as_u64().unwrap(), Ok(json!({"channel":9})));
            } else if channel == 9 && kind == DATA && !payload.is_empty() {
                input.extend(payload);
            } else if channel == 9 && kind == DATA {
                let _ = input_tx.send(input.clone());
                let mut routes = peer.lock().unwrap();
                let events = [Stream::Data(output.clone()), Stream::Closed(json!({"code":0}))];
                for event in events {
                    routes.frame(channel, event);
                }
            }
        }
    });
    (Arc::new(Core { hello: json!({"features":["exec_stream"]}), writer, routes,
        next_id: AtomicU64::new(1), child: Mutex::new(child), lost }), input_rx)
}

#[cfg(test)]
pub fn with_test_rpc(mut rpc: impl FnMut(Value) -> Option<std::result::Result<Value, Value>> + Send + 'static) -> Arc<Core> {
    let (core, frames) = test_core(false);
    let routes = core.routes.clone();
    std::thread::spawn(move || {
        for frame in frames {
            if frame[..5] != [0, 0, 0, 0, DATA] { continue; }
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            let id = request["id"].as_u64().unwrap();
            if let Some(result) = rpc(request)
                && let Some(reply) = routes.lock().unwrap().replies.remove(&id)
            {
                let _ = reply.send(result);
            }
        }
    });
    core
}

#[cfg(test)]
mod tests {
    #[test]
    fn headless_rpc_requires_a_core_with_fork_writer_fencing() {
        for version in ["0.1.23-fork.43.1", "0.1.23-fork.44.1", "0.1.24-fork.1.1"] {
            assert!(super::supports_headless_version(&serde_json::json!(version)), "{version}");
        }
        for version in ["0.1.23-fork.43.0", "0.1.23-fork.42.9", "0.1.22-fork.99.1", "0.1.24", "invalid"] {
            assert!(!super::supports_headless_version(&serde_json::json!(version)), "{version}");
        }
    }
    use super::*;

    #[test]
    fn generic_stream_calls_do_not_reserve_or_buffer_channels() {
        for method in ["terminal.attach", "events.subscribe", "machine.exec_stream"] {
            for timed in [false, true] {
                let (core, frames) = fixture_core(Value::Null);
                let routes = core.routes.clone();
                let peer = std::thread::spawn(move || {
                    let frame = frames.recv().unwrap();
                    let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
                    let mut routes = routes.lock().unwrap();
                    routes.reply(request["id"].as_u64().unwrap(), Ok(json!({"channel":9})));
                    routes.frame(9, Stream::Data(vec![1]));
                });
                let result = if timed {
                    core.call_timeout(method, json!({}), Duration::from_secs(1))
                } else {
                    core.call(method, json!({}))
                };
                assert_eq!(result.unwrap()["channel"], 9);
                peer.join().unwrap();
                let routes = core.routes.lock().unwrap();
                assert!(routes.opening.is_empty());
                assert!(routes.reservations.is_empty());
                assert!(routes.early.is_empty());
            }
        }
    }

    #[test]
    fn stream_wrappers_receive_frames_between_reply_and_install() {
        for method in ["terminal.attach", "events.subscribe", "machine.exec_stream"] {
            let (core, frames) = fixture_core(Value::Null);
            let routes = core.routes.clone();
            let peer = std::thread::spawn(move || {
                let frame = frames.recv().unwrap();
                let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
                let mut routes = routes.lock().unwrap();
                routes.reply(request["id"].as_u64().unwrap(), Ok(json!({"channel":9})));
                routes.frame(9, Stream::Data(b"first".to_vec()));
                routes.frame(9, Stream::Closed(json!({"code":0})));
            });
            let stream = match method {
                "terminal.attach" => core.attach("t1", 80, 24, json!({}), false).unwrap().stream,
                "events.subscribe" => core.subscribe().unwrap().1,
                _ => core.exec_stream(vec!["true".into()], None, None).unwrap().stream,
            };
            peer.join().unwrap();
            assert!(matches!(stream.try_recv(), Ok(Stream::Data(data)) if data == b"first"));
            assert!(matches!(stream.try_recv(), Ok(Stream::Closed(_))));
            let routes = core.routes.lock().unwrap();
            assert!(routes.opening.is_empty() && routes.reservations.is_empty() && routes.early.is_empty());
            assert!(!routes.streams.contains_key(&9));
        }
    }

    #[test]
    fn subscription_receives_events_before_its_reply_in_order() {
        let (core, frames) = fixture_core(Value::Null);
        let routes = core.routes.clone();
        let peer = std::thread::spawn(move || {
            let frame = frames.recv().unwrap();
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            let mut routes = routes.lock().unwrap();
            routes.frame(9, Stream::Data(b"before".to_vec()));
            routes.reply(request["id"].as_u64().unwrap(), Ok(json!({"channel":9, "seq":0, "terminals":[]})));
            routes.frame(9, Stream::Data(b"after".to_vec()));
        });
        let (_, stream, _) = core.subscribe().unwrap();
        peer.join().unwrap();
        assert!(matches!(stream.try_recv(), Ok(Stream::Data(data)) if data == b"before"));
        assert!(matches!(stream.try_recv(), Ok(Stream::Data(data)) if data == b"after"));
        assert!(core.routes.lock().unwrap().speculative.is_empty());
    }

    #[test]
    fn concurrent_openings_keep_their_own_events_when_replies_are_reversed() {
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for id in 1..=2 {
            let (tx, rx) = mpsc::channel();
            routes.replies.insert(id, tx);
            routes.opening.insert(id);
            routes.opening_baselines.insert(id, 0);
            receivers.push(rx);
        }
        routes.frame(9, Stream::Data(vec![9]));
        routes.frame(10, Stream::Data(vec![10]));
        routes.reply(2, Ok(json!({"channel":10})));
        routes.reply(1, Ok(json!({"channel":9})));
        for rx in receivers { rx.recv().unwrap().unwrap(); }
        for channel in [9, 10] {
            let (tx, rx) = async_channel::unbounded();
            assert!(!routes.install(channel, tx));
            assert!(matches!(rx.try_recv(), Ok(Stream::Data(data)) if data == vec![channel as u8]));
        }
        assert!(routes.speculative.is_empty());
    }

    #[test]
    fn ambiguous_reused_channel_and_overflow_report_loss() {
        for overflow in [false, true] {
            let mut routes = Routes::default();
            routes.highest_channel = if overflow { 0 } else { 9 };
            let (reply_tx, reply_rx) = mpsc::channel();
            routes.replies.insert(1, reply_tx);
            routes.opening.insert(1);
            let baseline = routes.highest_channel;
            routes.opening_baselines.insert(1, baseline);
            routes.frame(9, Stream::Data(vec![1; if overflow { SPECULATIVE_BYTES + 1 } else { 1 }]));
            routes.reply(1, Ok(json!({"channel":9})));
            reply_rx.recv().unwrap().unwrap();
            let (tx, rx) = async_channel::unbounded();
            assert!(routes.install(9, tx));
            assert!(matches!(rx.try_recv(), Ok(Stream::Lost)));
            assert!(routes.speculative.is_empty());
        }
    }

    #[test]
    fn cancelled_opening_discards_unknown_frames_and_taints_later_ambiguity() {
        let mut routes = Routes::default();
        routes.opening.insert(1);
        routes.frame(9, Stream::Data(vec![1]));
        routes.cancel_reservation(1);
        assert!(routes.speculative.is_empty());
        let (reply_tx, reply_rx) = mpsc::channel();
        routes.replies.insert(2, reply_tx);
        routes.opening.insert(2);
        routes.frame(9, Stream::Data(vec![2]));
        routes.reply(2, Ok(json!({"channel":9})));
        reply_rx.recv().unwrap().unwrap();
        let (tx, rx) = async_channel::unbounded();
        assert!(routes.install(9, tx));
        assert!(matches!(rx.try_recv(), Ok(Stream::Lost)));
    }

    #[test]
    fn resolved_cancelled_openings_stop_tainting_new_streams() {
        let (writer, frames) = mpsc::channel();
        let mut routes = Routes { writer: Some(writer), ..Routes::default() };
        for id in 1..=2 {
            routes.opening.insert(id);
            assert!(!routes.cancel_reservation(id));
        }
        routes.reply(2, Err(json!({"message":"failed"})));
        routes.reply(1, Ok(json!({"channel":9})));
        assert_eq!(read_frame(&mut frames.recv().unwrap().as_slice()).unwrap().0, 9);
        assert!(routes.cancelled_openings.is_empty());

        let (reply_tx, reply_rx) = mpsc::channel();
        routes.replies.insert(3, reply_tx);
        routes.opening.insert(3);
        let baseline = routes.highest_channel;
        routes.opening_baselines.insert(3, baseline);
        routes.frame(10, Stream::Data(vec![42]));
        routes.reply(3, Ok(json!({"channel":10})));
        reply_rx.recv().unwrap().unwrap();
        let (tx, rx) = async_channel::unbounded();
        assert!(!routes.install(10, tx));
        assert!(matches!(rx.try_recv(), Ok(Stream::Data(data)) if data == vec![42]));
    }

    #[test]
    fn cancellation_taints_existing_frames_even_if_its_reply_arrives_first() {
        let mut routes = Routes::default();
        let (reply_tx, reply_rx) = mpsc::channel();
        routes.opening.extend([1, 2]);
        routes.replies.insert(2, reply_tx);
        routes.frame(10, Stream::Data(vec![42]));
        routes.cancel_reservation(1);
        routes.reply(1, Ok(json!({"channel":9})));
        routes.reply(2, Ok(json!({"channel":10})));
        reply_rx.recv().unwrap().unwrap();
        let (tx, rx) = async_channel::unbounded();
        assert!(routes.install(10, tx));
        assert!(matches!(rx.try_recv(), Ok(Stream::Lost)));
    }

    #[test]
    fn unanswered_cancelled_openings_close_connection_at_the_limit() {
        let (core, _frames) = fixture_core(Value::Null);
        {
            let mut routes = core.routes.lock().unwrap();
            for id in 1..CANCELLED_OPENINGS_LIMIT as u64 {
                routes.opening.insert(id);
                assert!(!routes.cancel_reservation(id));
            }
        }
        // The next actual timed-out call shuts down the connection, and calls
        // that were already in flight cannot grow the set after shutdown.
        core.next_id.store(CANCELLED_OPENINGS_LIMIT as u64, Ordering::Relaxed);
        assert!(core.call_inner("events.subscribe", json!({}), Duration::ZERO, true).is_err());
        let mut routes = core.routes.lock().unwrap();
        assert!(routes.closed);
        assert_eq!(routes.cancelled_openings.len(), CANCELLED_OPENINGS_LIMIT);
        routes.opening.insert(1000);
        assert!(!routes.cancel_reservation(1000));
        assert_eq!(routes.cancelled_openings.len(), CANCELLED_OPENINGS_LIMIT);
        drop(routes);
        assert!(core.call_inner("events.subscribe", json!({}), Duration::ZERO, true).is_err());
    }

    #[test]
    fn synthetic_loss_and_cancel_close_remote_channels_once() {
        let (writer, frames) = mpsc::channel();
        let mut routes = Routes { writer: Some(writer), ..Routes::default() };
        let (tx, rx) = mpsc::channel();
        routes.replies.insert(1, tx);
        routes.opening.insert(1);
        routes.frame(9, Stream::Data(vec![0; SPECULATIVE_BYTES + 1]));
        routes.reply(1, Ok(json!({"channel":9})));
        rx.recv().unwrap().unwrap();
        let (channel, kind, _) = read_frame(&mut frames.recv().unwrap().as_slice()).unwrap();
        assert_eq!((channel, kind), (9, CLOSE));
        routes.cancel_reservation(1);
        assert!(frames.try_recv().is_err());

        let (tx, _rx) = mpsc::channel();
        routes.replies.insert(2, tx);
        routes.opening.insert(2);
        routes.replies.remove(&2);
        routes.cancel_reservation(2);
        routes.reply(2, Ok(json!({"channel":10})));
        let (channel, kind, _) = read_frame(&mut frames.recv().unwrap().as_slice()).unwrap();
        assert_eq!((channel, kind), (10, CLOSE));
        assert!(routes.cancelled_openings.is_empty());
    }

    #[test]
    fn post_reply_buffer_is_bounded_and_closes_on_overflow() {
        let (writer, frames) = mpsc::channel();
        let mut routes = Routes { writer: Some(writer), ..Routes::default() };
        let (reply_tx, reply_rx) = mpsc::channel();
        routes.replies.insert(1, reply_tx);
        routes.opening.insert(1);
        routes.reply(1, Ok(json!({"channel":9})));
        reply_rx.recv().unwrap().unwrap();
        for _ in 0..=SPECULATIVE_FRAMES { routes.frame(9, Stream::Data(vec![])); }
        routes.frame(9, Stream::Data(vec![1]));
        let (channel, kind, _) = read_frame(&mut frames.recv().unwrap().as_slice()).unwrap();
        assert_eq!((channel, kind), (9, CLOSE));
        assert!(frames.try_recv().is_err());
        let (tx, rx) = async_channel::unbounded();
        assert!(routes.install(9, tx));
        assert!(matches!(rx.try_recv(), Ok(Stream::Lost)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn speculative_budget_is_reclaimed_when_a_reply_arrives() {
        let mut routes = Routes::default();
        let mut receivers = Vec::new();
        for id in 1..=2 {
            let (tx, rx) = mpsc::channel();
            routes.replies.insert(id, tx);
            routes.opening.insert(id);
            receivers.push(rx);
        }
        routes.frame(9, Stream::Data(vec![0; SPECULATIVE_BYTES]));
        routes.reply(1, Ok(json!({"channel":9})));
        assert_eq!((routes.speculative_bytes, routes.speculative_frames), (0, 0));
        routes.frame(10, Stream::Data(vec![1]));
        assert!(!routes.speculative_lost);
        assert_eq!((routes.speculative_bytes, routes.speculative_frames), (1, 1));
    }

    #[test]
    fn detached_frames_are_discarded_and_reused_channel_gets_only_new_frames() {
        let mut routes = Routes::default();
        let (old_tx, old_rx) = async_channel::unbounded();
        routes.streams.insert(9, old_tx);
        routes.frame(9, Stream::Data(b"old".to_vec()));
        assert!(matches!(old_rx.try_recv(), Ok(Stream::Data(data)) if data == b"old"));
        routes.streams.remove(&9); // detach
        for _ in 0..1000 { routes.frame(9, Stream::Data(vec![0; 1024])); }
        routes.frame(9, Stream::Closed(Value::Null));
        assert!(routes.early.is_empty());

        let (reply_tx, reply_rx) = mpsc::channel();
        routes.replies.insert(1, reply_tx);
        routes.opening.insert(1);
        routes.reply(1, Ok(json!({"channel":9})));
        reply_rx.recv().unwrap().unwrap();
        routes.frame(9, Stream::Data(b"new".to_vec()));
        routes.frame(9, Stream::Closed(json!({"code":0})));
        routes.frame(9, Stream::Data(b"late".to_vec()));
        let (tx, rx) = async_channel::unbounded();
        assert!(routes.install(9, tx));
        assert!(matches!(rx.try_recv(), Ok(Stream::Data(data)) if data == b"new"));
        assert!(matches!(rx.try_recv(), Ok(Stream::Closed(_))));
        assert!(rx.try_recv().is_err());
        assert!(!routes.streams.contains_key(&9));
        assert!(routes.early.is_empty());
    }

    #[test]
    fn abandoned_opening_cannot_leave_a_reservation() {
        let mut routes = Routes::default();
        let (tx, rx) = mpsc::channel();
        routes.replies.insert(1, tx);
        routes.opening.insert(1);
        routes.reply(1, Ok(json!({"channel":9})));
        routes.frame(9, Stream::Data(vec![1]));
        routes.cancel_reservation(1); // receive timed out while the reply won the lock
        assert!(routes.early.is_empty());
        assert!(routes.reservations.is_empty());
        drop(rx);
        let (tx, rx) = mpsc::channel();
        routes.replies.insert(2, tx);
        routes.opening.insert(2);
        drop(rx);
        routes.reply(2, Ok(json!({"channel":10})));
        assert!(routes.early.is_empty());
        assert!(routes.reservations.is_empty());
    }

    #[test]
    fn machine_catalog_includes_empty_and_disconnected_machines_and_rejects_bad_lists() {
        let hello = json!({"core":{"name":"workstation","id":"abc"}});
        let listing = json!({"machines":[{"name":"remote","id":"def","state":"disconnected","secret":"not exposed"}, {"name":"sandbox","temporary":true}]});
        assert_eq!(machine_catalog_from(&hello, &listing).unwrap(), json!({
            "local":{"name":"workstation","id":"abc"},
            "machines":[{"name":"remote","id":"def","state":"disconnected"}]
        }));
        assert!(machine_catalog_from(&hello, &json!({})).is_err());
        assert!(machine_catalog_from(&hello, &json!({"machines":[{}]})).is_err());
    }

    #[test]
    fn startup_errors_keep_the_cores_message_and_recovery_hint() {
        let stderr = json!({"error": {
            "kind": "unavailable", "message": "the core pipe cannot be accessed",
            "hint": "stop it with hc server stop in an elevated terminal"
        }}).to_string();
        assert_eq!(connect_error(&stderr).unwrap().to_string(), "the core pipe cannot be accessed\n\nstop it with hc server stop in an elevated terminal");
        assert!(connect_error("not JSON").is_none());
    }

    #[test]
    fn the_event_stream_keeps_the_terminals_as_the_core_has_them() {
        let event = |seq: u64, kind: &str, t: &str, data: Value| {
            format!("{}\n", json!({"method": "event", "params": {"seq": seq, "type": kind, "terminal": t, "data": data}}))
        };
        let rec = |a: &str| json!({"address": a, "state": "live", "title": "", "labels": {}, "status": null});
        let mut lines = EventLines::new(&json!({"seq": 5, "terminals": [rec("t1")]}));
        let addresses = |l: &EventLines| l.live()["terminals"].as_array().unwrap().iter().map(|t| t["address"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(addresses(&lines), ["t1"]);
        assert!(!lines.push(event(5, "title", "t1", json!({"title": "old"})).as_bytes()).terminals, "not newer than the snapshot");
        let got = lines.push(format!("{}{}", event(6, "created", "t2", rec("t2")), event(7, "title", "t1", json!({"title": "hi"}))).as_bytes());
        assert!(got.terminals && !got.docs);
        assert_eq!(addresses(&lines), ["t1", "t2"]);
        assert_eq!(lines.live()["terminals"][0]["title"], "hi");
        lines.push(event(8, "status", "t2", json!({"status": {"state": "working"}, "records": {}, "reported": true})).as_bytes());
        lines.push(event(9, "foreground", "t2", json!({"pid": 7, "name": "vim", "argv": ["vim"], "cwd": "/src"})).as_bytes());
        assert_eq!(lines.live()["terminals"][1]["status"]["state"], "working");
        assert_eq!(lines.live()["terminals"][1]["foreground"]["cwd"], "/src");
        lines.push(event(10, "finished", "t1", json!({"reason": "exited", "exit_code": 0, "signal": null, "finished_ms": 1})).as_bytes());
        assert_eq!(addresses(&lines), ["t2"], "finished: no longer live");
        lines.push(event(11, "removed", "t2", json!({})).as_bytes());
        assert!(addresses(&lines).is_empty());
        let missed = format!("{}\n", json!({"method": "missed", "params": {"seq": 20, "terminals": [rec("t9")]}}));
        let got = lines.push(missed.as_bytes());
        assert!(got.terminals && got.docs, "missed: everything again");
        assert_eq!(addresses(&lines), ["t9"]);
        assert!(lines.push(format!("{}\n", json!({"method": "event", "params": {"seq": 21, "type": "doc"}})).as_bytes()).docs);
    }

    #[test]
    fn shell_recovery_keeps_signal_for_the_pi_that_died_but_not_its_replacement() {
        let rec = |pid, pi_pid| json!({"address":"t1","state":"live","pid":pid,"labels":{
            "herdr.pi":json!({"version":1,"pid":pi_pid,"session":"helper-session"}).to_string(),
        }});
        let event = |seq, kind, data| format!("{}\n", json!({
            "method":"event","params":{"seq":seq,"type":kind,"terminal":"t1","data":data},
        }));
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":[rec(7, 7)]}));
        lines.push(event(2, "lost", json!({"reason":"signaled","signal":9})).as_bytes());
        lines.push(event(3, "restarted", rec(8, 7)).as_bytes());
        let current = lines.live()["terminals"][0].clone();
        assert_eq!(crate::agents::summary("t1", &current, None)["exit"], json!({"kind":"signal","signal":9}));
        lines.push(event(4, "labels", json!({"record":rec(9, 9)})).as_bytes());
        assert!(lines.live()["terminals"][0].get(crate::agents::PI_CRASH).is_none());
    }

    #[test]
    fn a_shell_fallback_replaces_the_terminal_record_without_removing_it() {
        let before = json!({"address":"t4","state":"live","pid":77,"status":{"state":"working","app":"pi"}});
        let after = json!({"address":"t4","state":"live","pid":80,"argv":["/bin/bash","-li"],
            "exit_fallback_started":{"previous_pid":77,"exit":{"code":0,"signal":null}}});
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":[before]}));
        assert!(lines.apply(&json!({"type":"exit_fallback_started","terminal":"t4","data":{
            "record":after, "exit":{"code":0,"signal":null}
        }})));
        assert_eq!(lines.live()["terminals"], json!([after]));
    }

    #[test]
    fn sleeping_terminals_remain_in_order_and_follow_wake_events() {
        let mut lines = EventLines::new(&json!({"seq": 1, "terminals": [
            {"address":"t1", "state":"live", "pid":7},
            {"address":"t2", "state":"asleep"},
            {"address":"t3", "state":"finished"}
        ]}));
        let event = |seq, kind, data| format!("{}\n", json!({"method":"event","params":{"seq":seq,"type":kind,"terminal":"t1","data":data}}));
        for (seq, kind, data, expected, attempt) in [
            (2, "slept", json!({"at":123}), "asleep", None),
            (3, "waking", json!({"wake_attempt_id":"attempt-a"}), "waking", Some("attempt-a")),
            (4, "wake_failed", json!({"reason":"spawn failed","wake_attempt_id":"attempt-a"}), "asleep", Some("attempt-a")),
            (5, "waking", json!({"wake_attempt_id":"attempt-b"}), "waking", Some("attempt-b")),
            (6, "wake_failed", json!({"reason":"spawn failed","wake_attempt_id":"attempt-b"}), "asleep", Some("attempt-b")),
            (7, "waking", json!({"wake_attempt_id":"attempt-c"}), "waking", Some("attempt-c")),
            (8, "woke", json!({"wake_attempt_id":"attempt-c"}), "live", None),
        ] {
            let pushed = lines.push(event(seq, kind, data).as_bytes());
            assert!(pushed.terminals);
            assert_eq!(pushed.woke, kind == "woke");
            let records = lines.live();
            let terminals = records["terminals"].as_array().unwrap();
            assert_eq!(terminals.len(), 2);
            assert_eq!(terminals[0]["state"], expected);
            assert_eq!(terminals[0]["wake_attempt_id"].as_str(), attempt);
            assert_eq!(terminals[1]["address"], "t2");
            if kind == "woke" { assert!(terminals[0]["slept_at"].is_null()); }
            else { assert_eq!(terminals[0]["slept_at"], 123); }
            if kind == "wake_failed" { assert_eq!(terminals[0]["wake_error"], "spawn failed"); }
            else { assert!(terminals[0]["wake_error"].is_null()); }
        }
    }

    #[test]
    fn restart_support_follows_eligibility_without_inventing_support_on_old_cores() {
        let mut lines = EventLines::new(&json!({"terminals":[
            {"address":"new/t1","state":"live","keep":true,"recover":["pi"],"sleeping":true,"restartable":false},
            {"address":"old/t1","state":"live","keep":true,"recover":["pi"]}
        ]}));
        let apply = |lines: &mut EventLines, kind, data, expected| {
            for address in ["new/t1", "old/t1"] {
                assert!(lines.apply(&json!({"type":kind,"terminal":address,"data":data})));
            }
            assert_eq!(lines.terminals[0]["restartable"], expected);
            assert!(lines.terminals[1].get("restartable").is_none());
        };
        apply(&mut lines, "keep", json!({"keep":true}), false);
        apply(&mut lines, "slept", json!({"at":123}), true);
        apply(&mut lines, "waking", json!({}), false);
        apply(&mut lines, "wake_failed", json!({"reason":"program missing"}), true);
        apply(&mut lines, "waking", json!({}), false);
        apply(&mut lines, "woke", json!({"pid":42}), true);
        apply(&mut lines, "keep", json!({"keep":false,"recover":[]}), false);
        apply(&mut lines, "keep", json!({"keep":true,"recover":["pi"]}), true);
        apply(&mut lines, "finished", json!({}), false);
    }

    #[test]
    fn wake_with_a_pid_does_not_need_a_fresh_snapshot() {
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":[{"address":"host/t1","state":"waking","slept_at":1}]}));
        let event = json!({"method":"event","params":{"seq":2,"type":"woke","terminal":"host/t1","data":{"pid":42}}});
        let pushed = lines.push(format!("{event}\n").as_bytes());
        assert!(pushed.terminals);
        assert!(!pushed.woke);
        let terminals = lines.live();
        let record = &terminals["terminals"][0];
        assert_eq!(record["state"], "live");
        assert_eq!(record["pid"], 42);
        assert!(record["slept_at"].is_null());
    }

    #[test]
    fn sleep_override_updates_the_terminal_projection() {
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":[{"address":"t1","state":"live","sleep_after":null,"sleep_after_source":"machine"}]}));
        let event = |seq, value, source| format!("{}\n", json!({"method":"event","params":{"seq":seq,"type":"sleep_options","terminal":"t1","data":{"sleep_after":value,"effective_sleep_after":0,"sleep_after_source":source,"hold":false}}}));
        assert!(lines.push(event(2, json!(0), "override").as_bytes()).terminals);
        assert_eq!(lines.live()["terminals"][0]["sleep_after"], 0);
        assert!(lines.push(event(3, Value::Null, "machine").as_bytes()).terminals);
        assert!(lines.live()["terminals"][0]["sleep_after"].is_null());
        assert_eq!(lines.live()["terminals"][0]["sleep_after_source"], "machine");
    }

    #[test]
    fn finished_helper_candidates_include_old_records_and_follow_events() {
        let mut records: Vec<Value> = (0..260).map(|i| json!({
            "address": format!("t{i}"), "state": "finished", "name": format!("helper-{i}"),
            "finished_ms": i, "labels": {"herdr.helper-owner": "owner"}
        })).collect();
        records.push(json!({"address":"remote/tlive", "state":"live", "name":"early", "labels":{"herdr.helper-owner":"owner"}}));
        records.push(json!({"address":"tother", "state":"finished", "finished_ms":999, "labels":{}}));
        records.push(json!({"address":"ttamed", "state":"finished", "finished_ms":998, "labels":{"herdr.pi":"identity"}}));
        let mut lines = EventLines::new(&json!({"seq":1, "terminals":records}));
        let candidates = lines.finished_helpers();
        let candidates = candidates.as_array().unwrap();
        assert_eq!(candidates.len(), 261);
        assert_eq!(candidates[0]["address"], "ttamed");
        assert_eq!(candidates[1]["address"], "t259");
        assert_eq!(candidates[260]["address"], "t0");
        assert_eq!(candidates[1]["labels"]["herdr.helper-owner"], "owner");
        assert_eq!(candidates[1]["name"], "helper-259");
        let event = |seq, kind, data| format!("{}\n", json!({"method":"event","params":{"seq":seq,"type":kind,"terminal":"remote/tlive","data":data}}));
        lines.push(event(2, "finished", json!({"finished_ms":1000})).as_bytes());
        assert_eq!(lines.finished_helpers()[0]["address"], "remote/tlive");
        assert!(lines.live()["terminals"].as_array().unwrap().is_empty());
        lines.push(event(3, "removed", json!({})).as_bytes());
        assert_eq!(lines.finished_helpers()[0]["address"], "ttamed");
        lines.push(format!("{}\n", json!({"method":"missed","params":{"seq":4,"terminals":[]}})).as_bytes());
        assert_eq!(lines.finished_helpers(), json!([]));
    }

    #[test]
    fn finished_helper_refresh_tracks_lifecycle_without_scanning_on_live_events() {
        let mut records: Vec<Value> = (0..260).map(|i| json!({
            "address": format!("old/{i}"), "state": "finished", "finished_ms": i,
            "labels": {"herdr.helper-owner": "owner"}
        })).collect();
        records.push(json!({"address":"live/1", "state":"live", "labels":{"herdr.helper-owner":"owner"}}));
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":records}));
        let mut published = lines.finished_helpers();
        let event = |seq, kind, address, data| format!("{}\n", json!({"method":"event","params":{
            "seq":seq,"type":kind,"terminal":address,"data":data
        }}));
        let mut projected = 0;
        for seq in 2..102 {
            let pushed = lines.push(event(seq, "title", "live/1", json!({"title":seq})).as_bytes());
            assert!(pushed.terminals);
            if pushed.finished_helpers { projected += 1; published = lines.finished_helpers(); }
        }
        // The old projection scanned 261 rows per event; the new path scans none.
        let old_rows = 100 * 261;
        let new_rows = projected * 261;
        assert_eq!((old_rows, new_rows), (26_100, 0));
        assert_eq!(published.as_array().unwrap().len(), 260);

        let pushed = lines.push(event(102, "finished", "live/1", json!({"finished_ms":999})).as_bytes());
        assert!(pushed.finished_helpers);
        published = lines.finished_helpers();
        assert_eq!(published[0]["address"], "live/1");
        let pushed = lines.push(event(103, "labels", "live/1", json!({"labels":{}})).as_bytes());
        assert!(pushed.finished_helpers);
        assert_ne!(lines.finished_helpers()[0]["address"], "live/1");
        let pushed = lines.push(event(104, "restarted", "live/1", json!({"address":"live/1","state":"live"})).as_bytes());
        assert!(pushed.finished_helpers);
        let pushed = lines.push(event(105, "created", "new/1", json!({"address":"new/1","state":"finished","labels":{"herdr.pi":"identity"}})).as_bytes());
        assert!(pushed.finished_helpers);
        let pushed = lines.push(event(106, "removed", "new/1", json!({})).as_bytes());
        assert!(pushed.finished_helpers);
        let pushed = lines.push(format!("{}\n", json!({"method":"missed","params":{"seq":107,"terminals":[]}})).as_bytes());
        assert!(pushed.finished_helpers);
        assert_eq!(lines.finished_helpers(), json!([]));
    }

    #[test]
    fn retained_shell_keeps_its_session_after_holder_loss_and_reports_it_on_close() {
        let labels = json!({"herdr.retained-pi":json!({"version":1,"pid":17,"session":"saved-chat"}).to_string()});
        let marker = json!({"previous_pid":17,"exit":{"code":0,"signal":null}});
        let mut lines = EventLines::new(&json!({"terminals":[{"address":"t1","state":"live","pid":18,"labels":labels,"exit_fallback_started":marker}]}));
        let event = |kind, data| json!({"terminal":"t1","type":kind,"data":data});
        lines.apply(&event("lost", json!({"reason":"lost_holder"})));
        lines.apply(&event("restarted", json!({"address":"t1","state":"live","pid":19,"labels":labels,"exit_fallback_started":marker})));
        lines.apply(&event("keep", json!({"keep":true})));
        lines.apply(&event("finished", json!({"reason":"closed","finished_ms":100})));
        let finished = lines.finished_helpers();
        assert_eq!(finished[0]["dormant_pi_session"], "saved-chat");
        assert!(finished[0]["labels"]["herdr.pi"].is_null());

        lines.apply(&event("keep", json!({"keep":true,"exit_fallback_started":null})));
        assert_eq!(lines.finished_helpers(), json!([]));
    }

    #[test]
    fn agent_times_follow_state_words_and_support_older_cores() {
        let mut lines = EventLines::new(&json!({"terminals": [
            {"address": "t1", "state": "live", "status": {"state": "working"}, "status_ms": 123},
            {"address": "remote/t1", "state": "live", "status": {"state": "working"}}
        ]}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(123));
        assert_eq!(agent_since(&lines.terminals[1]), None);

        let status = |lines: &mut EventLines, address: &str, data: Value| {
            assert!(lines.apply(&json!({"terminal": address, "type": "status", "data": data})));
        };
        status(&mut lines, "t1", json!({"status": {"state": "working", "app": "pi"}}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(123));
        status(&mut lines, "t1", json!({"status": {"state": "idle"}, "status_ms": 456}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(456));
        status(&mut lines, "remote/t1", json!({"status": {"state": "blocked"}}));
        let observed = agent_since(&lines.terminals[1]).unwrap();
        assert!(observed > 0);
        assert!(lines.apply(&json!({"terminal": "remote/t1", "type": "labels", "data": {
            "record": {"address": "remote/t1", "state": "live", "status": {"state": "blocked"}, "labels": {"herdr.seen": "1"}}
        }})));
        assert_eq!(agent_since(&lines.terminals[1]), Some(observed));
        assert!(lines.apply(&json!({"terminal": "t1", "type": "labels", "data": {
            "record": {"address": "t1", "state": "live", "status": {"state": "idle"}, "status_ms": 455, "labels": {"herdr.seen": "1"}}
        }})));
        assert_eq!(agent_since(&lines.terminals[0]), Some(456));
    }

    #[test]
    fn a_seen_write_stays_known_under_a_later_lower_one() {
        let labels = |seq: u64, seen: &str| {
            format!("{}\n", json!({"method": "event", "params": {"seq": seq, "type": "labels", "terminal": "t1", "data": {"labels": {"herdr.seen": seen}}}}))
        };
        let mut lines = EventLines::new(&json!({"seq": 1, "terminals": [{"address": "t1", "state": "live", "labels": {}}]}));
        assert_eq!(lines.take_seen(), (HashMap::new(), true), "a snapshot: can't tell");
        // Ours (5), then another client's mark unread (4), in one drain.
        lines.push(format!("{}{}", labels(2, "5"), labels(3, "4")).as_bytes());
        assert_eq!(lines.live()["terminals"][0]["labels"]["herdr.seen"], "4");
        assert_eq!(lines.take_seen(), (HashMap::from([("t1".to_owned(), 5)]), false));
        assert_eq!(lines.take_seen(), (HashMap::new(), false));
        lines.push(format!("{}\n", json!({"method": "missed", "params": {"seq": 9, "terminals": []}})).as_bytes());
        assert!(lines.take_seen().1, "missed: can't tell");
    }

    #[test]
    fn parent_addresses_match_the_viewing_cores_terminal_addresses() {
        let lines = EventLines::new(&json!({"terminals": [
            {"address": "beta/t2", "state": "live", "parent": "host-local/t1"},
            {"address": "beta/t3", "state": "live", "parent": "host-alpha/t4"},
            {"address": "beta/t6", "state": "live", "parent": "t7"},
            {"address": "t10", "state": "live", "parent": "alpha-id/t4"},
            {"address": "t11", "state": "live", "parent": "local-id/t1"},
            {"address": "t12", "state": "live", "parent": "alpha/t4"},
            {"address": "t13", "state": "live", "parent": "unknown/t1"},
            {"address": "t14", "state": "live", "parent": null},
            {"address": "t15", "state": "live", "parent": "shared-host/t4"},
            {"address": "t16", "state": "live", "parent": "beta/t4"}
        ]}));
        let hello = json!({"core": {"id": "local-id", "name": "host-local"}});
        let machines = json!({"machines": [
            {"name": "alpha", "id": "alpha-id", "host": "host-alpha"},
            {"name": "beta", "id": "beta-id", "host": "host-beta"},
            {"name": "gamma", "id": "gamma-id", "host": "shared-host"},
            {"name": "delta", "id": "delta-id", "host": "shared-host"},
            {"name": "epsilon", "id": "epsilon-id", "host": "beta"}
        ]});
        let parents = |machines: &Value| lines.live_for(&hello, machines)["terminals"].as_array().unwrap()
            .iter().map(|t| t["parent"].clone()).collect::<Vec<_>>();
        assert_eq!(parents(&machines), vec![
            json!("t1"), json!("alpha/t4"), json!("t7"), json!("alpha/t4"),
            json!("t1"), json!("alpha/t4"), json!("unknown/t1"), Value::Null,
            json!("shared-host/t4"), json!("beta/t4"),
        ]);
    }

    #[test]
    fn document_and_missed_events_survive_arbitrary_frame_boundaries() {
        for line in [b"{\"method\":\"event\",\"params\":{\"type\":\"doc\"}}\n".as_slice(), b"{\"method\":\"missed\",\"params\":{\"terminals\":[]}}\n".as_slice()] {
            for at in 1..line.len() {
                let mut lines = EventLines::default();
                assert!(!lines.push(&line[..at]).docs);
                assert!(lines.push(&line[at..]).docs);
                assert!(lines.pending.is_empty());
            }
            let mut lines = EventLines::default();
            let mut refresh = false;
            for chunk in line.chunks(3) { refresh |= lines.push(chunk).docs; }
            assert!(refresh);
        }
        let mut old = EventLines::default();
        old.push(b"{\"method\":\"mis");
        let mut replacement = EventLines::default();
        assert!(replacement.push(b"{\"method\":\"missed\"}\n").docs);
    }

    #[test]
    fn only_layout_writes_refresh_the_machine_they_came_from() {
        let mut lines = EventLines::default();
        let event = |name, machine, seq, version| {
            let mut line = json!({"method":"event","params":{
                "seq":seq,"type":"doc","machine":machine,"data":{"name":name,"version":version}
            }}).to_string();
            line.push('\n');
            line
        };
        let mut pushed = lines.push(event("ho.fixture", "remote", 1, 21).as_bytes());
        assert!(pushed.layout_versions.is_empty() && !pushed.docs);
        pushed.merge(lines.push(event("herdr-app", "remote", 2, 22).as_bytes()));
        pushed.merge(lines.push(event("herdr-app", "", 3, 5).as_bytes()));
        pushed.merge(lines.push(event("herdr-app", "remote", 4, 0).as_bytes()));
        assert_eq!(pushed.layout_versions, HashMap::from([("remote".into(), 0), (String::new(), 5)]));
        assert!(!pushed.docs && !pushed.terminals);
    }

    #[test]
    fn only_local_parked_documents_wake_parked_readers() {
        let mut lines = EventLines::default();
        let event = |name: &str, machine: &str, seq| {
            format!("{}\n", json!({"method":"event","params":{
                "seq":seq,"type":"doc","machine":machine,"data":{"name":name,"version":seq}
            }}))
        };
        let name = crate::parked::doc_name("owner");
        let mut pushed = lines.push(event(&name, "remote", 1).as_bytes());
        pushed.merge(lines.push(event("hp.malformed", "", 2).as_bytes()));
        assert!(!pushed.parked_docs);
        pushed.merge(lines.push(event(&name, "", 3).as_bytes()));
        assert!(pushed.parked_docs);
        assert!(pushed.layout_versions.is_empty() && pushed.ownership_docs.is_empty());
        assert!(!pushed.docs && !pushed.terminals);
    }

    #[test]
    fn remote_watch_document_events_keep_their_machine_and_coalesce() {
        let mut lines = EventLines::default();
        let event = |name: &str, machine: &str, seq| format!("{}\n", json!({
            "method":"event", "params":{"seq":seq, "type":"doc", "machine":machine,
                "data":{"name":name, "version":seq}}
        }));
        let mut pushed = lines.push(event("rw.t1", "parent", 1).as_bytes());
        pushed.merge(lines.push(event("rw.t1", "parent", 2).as_bytes()));
        pushed.merge(lines.push(event("rw.t1", "", 3).as_bytes()));
        pushed.merge(lines.push(event("other", "parent", 4).as_bytes()));
        assert_eq!(pushed.remote_watch_docs, std::collections::HashSet::from([
            ("parent".into(), "rw.t1".into()), (String::new(), "rw.t1".into())
        ]));
        assert!(!pushed.docs && !pushed.terminals);
    }

    #[test]
    fn explicit_removed_event_is_preserved_for_document_cleanup() {
        let mut lines = EventLines::new(&json!({"seq":1,"terminals":[
            {"address":"parent/t1","state":"live"}
        ]}));
        let pushed = lines.push(format!("{}\n", json!({"method":"event","params":{
            "seq":2,"type":"removed","terminal":"parent/t1","data":{}
        }})).as_bytes());
        assert_eq!(pushed.removed_terminals, std::collections::HashSet::from(["parent/t1".into()]));
        assert!(pushed.terminals);
    }

    #[test]
    fn calls_after_disconnect_fail_without_waiting_for_a_reply() {
        let (writer, _frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null,
            writer,
            routes: Arc::new(Mutex::new(Routes { closed: true, ..Default::default() })),
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            lost,
        };
        let start = std::time::Instant::now();
        assert!(core.call("doc.get", json!({"name":"herdr-app"})).unwrap_err().to_string().contains("lost the core"));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(core.routes.lock().unwrap().replies.is_empty());
    }

    #[test]
    fn run_sends_initial_size_and_display_together() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null, writer, routes: Arc::new(Mutex::new(Routes::default())),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        let routes = core.routes.clone();
        let display = json!({"fg": "#25272c", "bg": "#ffffff", "cursor": "#25272c", "cell": [9, 18]});
        let expected = display.clone();
        let peer = std::thread::spawn(move || {
            let frame = frames.recv().unwrap();
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            assert_eq!(request["method"], "terminal.run");
            assert_eq!(request["params"]["size"], json!({"cols": 80, "rows": 24}));
            assert_eq!(request["params"]["display"], expected);
            routes.lock().unwrap().replies.remove(&request["id"].as_u64().unwrap()).unwrap()
                .send(Ok(json!({"address": "t1"}))).unwrap();
        });
        assert_eq!(core.run(vec![], None, json!({}), None, Some((80, 24)), display).unwrap(), "t1");
        peer.join().unwrap();
    }

    fn fixture_core(hello: Value) -> (Core, mpsc::Receiver<Vec<u8>>) {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        (Core { hello, writer, routes: Arc::new(Mutex::new(Routes::default())), next_id: AtomicU64::new(1), child: Mutex::new(child), lost }, frames)
    }

    #[test]
    fn stream_openings_reject_out_of_range_channels_without_replacing_routes() {
        for method in ["events.subscribe", "terminal.attach", "machine.exec_stream"] {
            for channel in [u32::MAX as u64, u32::MAX as u64 + 2] {
                let (core, frames) = fixture_core(Value::Null);
                let (existing_tx, existing_rx) = async_channel::unbounded();
                core.routes.lock().unwrap().streams.insert(1, existing_tx);
                let routes = core.routes.clone();
                let peer = std::thread::spawn(move || {
                    let frame = frames.recv().unwrap();
                    let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
                    assert_eq!(request["method"], method);
                    routes.lock().unwrap().reply(request["id"].as_u64().unwrap(), Ok(json!({"channel":channel})));
                });
                let opened = match method {
                    "events.subscribe" => core.subscribe().map(|(channel, stream, _)| (channel, stream)),
                    "terminal.attach" => core.attach("t1", 80, 24, json!({}), false).map(|a| (a.channel, a.stream)),
                    "machine.exec_stream" => core.exec_stream(vec!["true".into()], None, None).map(|s| (s.channel, s.stream)),
                    _ => unreachable!(),
                };
                peer.join().unwrap();
                if channel <= u32::MAX as u64 {
                    let (opened_channel, stream) = opened.ok().expect("maximum channel is valid");
                    assert_eq!(opened_channel, u32::MAX);
                    core.routes.lock().unwrap().frame(opened_channel, Stream::Data(vec![42]));
                    assert!(matches!(stream.try_recv(), Ok(Stream::Data(bytes)) if bytes == [42]));
                } else {
                    assert!(opened.is_err(), "{method} accepted an out-of-range channel");
                }
                core.routes.lock().unwrap().frame(1, Stream::Data(vec![7]));
                assert!(matches!(existing_rx.try_recv(), Ok(Stream::Data(bytes)) if bytes == [7]), "{method} replaced an existing route");
            }
        }
    }

    /// Answers the expected launches and returns the params they carried.
    fn answer(core: &Core, frames: mpsc::Receiver<Vec<u8>>, count: usize, reply: impl Fn(&Value) -> Result<Value, Value> + Send + 'static) -> std::thread::JoinHandle<Vec<Value>> {
        let routes = core.routes.clone();
        std::thread::spawn(move || (0..count).map(|_| {
            let frame = frames.recv().unwrap();
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            assert_eq!(request["method"], "terminal.run");
            routes.lock().unwrap().replies.remove(&request["id"].as_u64().unwrap()).unwrap()
                .send(reply(&request["params"])).unwrap();
            request["params"].clone()
        }).collect())
    }

    #[test]
    fn an_agent_start_carries_its_name_and_the_recovery_record_only_for_a_core_that_has_it() {
        let relaunch = Relaunch { name: Some("Exec LPT-2249".into()), command: Some(vec!["node".into(), "pi.js".into(), "--herdr-workflow-recovery".into()]), ..Relaunch::default() };
        for (hello, durable) in [(json!({"features": ["recovery_record"]}), true), (json!({"features": []}), false)] {
            let (core, frames) = fixture_core(hello);
            let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
            assert_eq!(core.run_agent(vec!["pi".into(), "the task".into()], Some("/work".into()), json!({}), None, None, json!({}), &relaunch).unwrap(), "t1");
            let params = &peer.join().unwrap()[0];
            assert_eq!(params["name"], "exec-lpt-2249");
            assert_eq!(params["argv"], json!(["pi", "the task"]));
            assert_eq!(params.get("recover").is_some(), durable);
            if durable {
                assert_eq!(params["recover"]["command"], json!(["node", "pi.js", "--herdr-workflow-recovery"]));
                assert_eq!(params["recover"]["folder"], "/work");
                assert!(params["recover"]["command"].to_string().find("the task").is_none(), "the first task is never replayed");
            }
        }
    }

    #[test]
    fn paneless_parent_is_forwarded_with_independent_lifetime() {
        for (on, parent, paneless) in [(None, None, false), (None, Some("t1"), true), (Some("peer"), Some("t2"), true), (Some("peer"), None, true)] {
            let (core, frames) = fixture_core(json!({"features": []}));
            let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t3"})));
            let relaunch = Relaunch { parent: parent.map(str::to_owned), ..Relaunch::default() };
            let labels = if paneless { json!({"herdr.helper-paneless":"true"}) } else { json!({}) };
            core.run_agent(vec!["pi".into()], None, labels, on, None, json!({}), &relaunch).unwrap();
            let params = &peer.join().unwrap()[0];
            if paneless { assert_eq!(params["no_notify"], true); } else { assert!(params.get("no_notify").is_none()); }
            if let Some(parent) = parent {
                assert_eq!(params["parent"], parent);
                assert_eq!(params["outlive_parent"], true);
                assert_eq!(params["die_with_parent"], false);
            } else {
                assert!(params.get("parent").is_none());
                assert!(params.get("outlive_parent").is_none());
                assert!(params.get("die_with_parent").is_none());
            }
        }
    }

    #[test]
    fn a_headless_agent_start_sets_the_variable_in_its_environment_and_in_its_recovery_record() {
        let relaunch = Relaunch { command: Some(vec!["node".into(), "pi.js".into(), "--herdr-workflow-recovery".into()]), headless: true, ..Relaunch::default() };
        for (on, exit_shell) in [(None, None), (Some("peer"), None), (None, Some(vec!["/bin/zsh".into(), "-li".into()]))] {
            let relaunch = Relaunch { exit_shell: exit_shell.clone(), ..relaunch.clone() };
            let features = if exit_shell.is_some() { json!(["recovery_record", "exit_fallback", "exit_fallback_ready", "exit_fallback_fenced_recovery"]) } else { json!(["recovery_record"]) };
            let (core, frames) = fixture_core(json!({"features": features}));
            let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
            core.run_agent(vec!["pi".into()], Some("/work".into()), json!({}), on, None, json!({}), &relaunch).unwrap();
            let params = &peer.join().unwrap()[0];
            assert_eq!(params["env"]["HERDR_HEADLESS"], "1", "{on:?} {exit_shell:?}");
            assert_eq!(params["recover"]["env"]["HERDR_HEADLESS"], "1", "a recovered Pi keeps the mark: {on:?} {exit_shell:?}");
        }
        // A visible agent gets neither.
        let (core, frames) = fixture_core(json!({"features": ["recovery_record"]}));
        let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
        core.run_agent(vec!["pi".into()], None, json!({}), None, None, json!({}), &Relaunch { headless: false, ..relaunch }).unwrap();
        let params = &peer.join().unwrap()[0];
        assert!(params["env"].get("HERDR_HEADLESS").is_none() && params["recover"]["env"].get("HERDR_HEADLESS").is_none());
    }

    #[test]
    fn guest_launch_and_recovery_set_the_guest_environment() {
        for on in [None, Some("peer")] {
            let command = vec!["node".into(), "pi.js".into(), "--herdr-guest".into()];
            let relaunch = Relaunch { command: Some(command.clone()), ..Relaunch::default() };
            let (core, frames) = fixture_core(json!({"features": ["recovery_record"]}));
            let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
            core.run_agent(command, Some("/work".into()), json!({}), on, None, json!({}), &relaunch).unwrap();
            let params = &peer.join().unwrap()[0];
            assert_eq!(params["env"]["HERDR_GUEST"], "1");
            assert_eq!(params["recover"]["env"]["HERDR_GUEST"], "1");
            assert!(params["labels"].get("herdr.guest").is_none());
        }
        let relaunch = Relaunch { command: Some(vec!["node".into(), "pi.js".into()]), ..Relaunch::default() };
        let (core, frames) = fixture_core(json!({"features": ["recovery_record"]}));
        let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
        core.run_agent(vec!["pi".into()], None, json!({}), Some("peer"), None, json!({}), &relaunch).unwrap();
        let params = &peer.join().unwrap()[0];
        assert!(params["env"].get("HERDR_GUEST").is_none());
        assert!(params["recover"]["env"].get("HERDR_GUEST").is_none());
    }

    #[test]
    fn windows_peer_fallback_sets_guest_environment_with_wrapped_command() {
        for guest in [false, true] {
            let relaunch = Relaunch { guest, ..Relaunch::default() };
            let (core, frames) = fixture_core(json!({"features": ["recovery_record"]}));
            let peer = answer(&core, frames, 1, |_| Ok(json!({"address": "t1"})));
            let line = if guest { "& pi --herdr-guest" } else { "& pi" };
            let command = vec!["powershell.exe".into(), "-Command".into(), line.into()];
            core.run_agent(command, None, json!({}), Some("peer"), None, json!({}), &relaunch).unwrap();
            let params = &peer.join().unwrap()[0];
            assert_eq!(params["env"].get("HERDR_GUEST").and_then(Value::as_str), guest.then_some("1"));
            assert!(params.get("recover").is_none());
        }
    }

    #[test]
    fn a_restored_headless_agent_keeps_recorded_environment_on_launch_and_recovery() {
        let recorded = json!({"PI_OFFLINE":"1", "PI_CODING_AGENT_DIR":"/agent"});
        let relaunch = Relaunch {
            command: Some(vec!["node".into(), "pi.js".into()]),
            headless: true,
            restore_env: restore_env(Some(&recorded)).unwrap(),
            ..Relaunch::default()
        };
        let (core, frames) = fixture_core(json!({"features":["recovery_record"]}));
        let peer = answer(&core, frames, 1, |_| Ok(json!({"address":"t1"})));
        core.run_agent(vec!["pi".into()], Some("/work".into()), json!({}), None, None, json!({}), &relaunch).unwrap();
        let params = &peer.join().unwrap()[0];
        // terminal.run overlays these values on the Core environment, even if it changed.
        let mut changed_core = std::collections::BTreeMap::from([
            ("PI_OFFLINE".to_owned(), "0".to_owned()),
            ("PI_CODING_AGENT_DIR".to_owned(), "/agent".to_owned()),
        ]);
        for (name, value) in params["env"].as_object().unwrap() {
            changed_core.insert(name.clone(), value.as_str().unwrap().to_owned());
        }
        assert_eq!(changed_core["PI_OFFLINE"], "1");
        for key in ["PI_OFFLINE", "PI_CODING_AGENT_DIR"] {
            assert_eq!(params["env"][key], recorded[key]);
            assert_eq!(params["recover"]["env"][key], recorded[key]);
        }
        assert_eq!(params["env"]["HERDR_HEADLESS"], "1");
    }

    #[test]
    fn restored_environment_rejects_untrusted_variables_and_invalid_values() {
        assert!(restore_env(Some(&json!({"PI_OFFLINE":"1", "API_TOKEN":"secret"}))).is_err());
        assert!(restore_env(Some(&json!({"PI_OFFLINE":7}))).is_err());
        assert!(restore_env(Some(&json!({"PI_OFFLINE":"1\u{0000}"}))).is_err());
        assert!(restore_env(None).unwrap().is_none());
    }

    #[test]
    fn peer_headless_requires_a_live_compatible_target() {
        // machine.list does not expose a peer's hello features.
        let mut listing = json!({"machines":[{"name":"peer","state":"connected","version":"0.1.23-fork.43.1"}]});
        assert!(super::peer_headless_from(&listing, "peer"));
        assert!(!super::peer_headless_from(&listing, "other"));
        listing["machines"][0]["state"] = json!("unreachable");
        assert!(!super::peer_headless_from(&listing, "peer"));
        listing["machines"][0]["state"] = json!("connected");
        listing["machines"][0]["version"] = json!("0.1.23-fork.43.0");
        assert!(!super::peer_headless_from(&listing, "peer"));
    }

    #[test]
    fn local_recovery_readiness_alone_does_not_enable_login_exit_fallback() {
        let (core, _frames) = fixture_core(json!({"features":["exit_fallback","exit_fallback_ready"]}));
        assert!(!core.supports_login_exit_fallback());
    }

    #[test]
    fn prepared_login_launch_cannot_cross_to_an_unsupported_connection() {
        let relaunch = Relaunch { exit_shell: Some(vec!["/bin/bash".into(), "-li".into()]), ..Relaunch::default() };
        let (core, frames) = fixture_core(json!({"features":["exit_fallback", "exit_fallback_ready"]}));
        let error = core.run_agent(vec!["pi".into()], None, json!({}), None, None, json!({}), &relaunch).unwrap_err();
        assert!(error.to_string().contains("cannot start a direct Pi chat"));
        assert!(matches!(frames.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }

    #[test]
    fn peer_direct_launch_checks_target_capabilities_before_running() {
        for supported in [false, true] {
            let (core, frames) = fixture_core(json!({"features":["recovery_record"]}));
            let routes = core.routes.clone();
            let peer = std::thread::spawn(move || {
                let frame = frames.recv().unwrap();
                let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
                assert_eq!(request["method"], "machine.list");
                let features = if supported { json!(["exit_fallback", "exit_fallback_ready", "exit_fallback_fenced_recovery"]) } else { json!(["exit_fallback", "exit_fallback_ready"]) };
                routes.lock().unwrap().reply(request["id"].as_u64().unwrap(), Ok(json!({"machines":[{"name":"peer","state":"connected","features":features}]})));
                if supported {
                    let frame = frames.recv().unwrap();
                    let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
                    assert_eq!(request["method"], "terminal.run");
                    assert_eq!(request["params"]["on"], "peer");
                    assert_eq!(request["params"]["exit_fallback"]["env_policy"], "login");
                    routes.lock().unwrap().reply(request["id"].as_u64().unwrap(), Ok(json!({"address":"peer/t1"})));
                } else {
                    assert!(frames.recv_timeout(Duration::from_millis(100)).is_err());
                }
            });
            let relaunch = Relaunch { exit_shell: Some(vec!["/bin/bash".into(), "-li".into()]), ..Relaunch::default() };
            let result = core.run_agent(vec!["pi".into()], None, json!({}), Some("peer"), None, json!({}), &relaunch);
            assert_eq!(result.is_ok(), supported);
            peer.join().unwrap();
        }
    }

    #[test]
    fn peer_fallback_requires_the_named_connected_target_and_all_features() {
        let mut listing = json!({"machines":[{"name":"peer","state":"connected","features":["exit_fallback","exit_fallback_ready","exit_fallback_fenced_recovery"]}]});
        assert!(super::peer_login_exit_fallback_from(&listing, "peer"));
        assert!(!super::peer_login_exit_fallback_from(&listing, "other"));
        listing["machines"][0]["state"] = json!("disconnected");
        assert!(!super::peer_login_exit_fallback_from(&listing, "peer"));
        listing["machines"][0]["state"] = json!("connected");
        listing["machines"][0]["features"] = json!(["exit_fallback","exit_fallback_ready"]);
        assert!(!super::peer_login_exit_fallback_from(&listing, "peer"));
    }

    #[test]
    fn local_capabilities_enable_run_to_arm_its_shell_atomically() {
        let (core, frames) = fixture_core(json!({"features":["recovery_record","exit_fallback","exit_fallback_ready","exit_fallback_fenced_recovery"]}));
        assert!(core.supports_login_exit_fallback());
        let peer = answer(&core, frames, 1, |_| Ok(json!({"address":"t3"})));
        let argv = ["/bin/sh", "/private/login-exec.sh", "/bin/zsh", "/opt/node", "/opt/pi.js"].map(str::to_owned);
        let relaunch = Relaunch {
            name: None,
            command: Some(argv.iter().cloned().chain(["--herdr-workflow-recovery".into()]).collect()),
            exit_shell: Some(vec!["/bin/zsh".into(), "-li".into()]),
            headless: false,
            guest: false,
            restore_env: None,
            parent: None,
        };
        let address = core.run_agent(argv.to_vec(), Some("/work".into()), json!({}), None, None, json!({}), &relaunch).unwrap();
        assert_eq!(address, "t3");
        let calls = peer.join().unwrap();
        let launch = &calls[0];
        assert!(launch["on"].is_null());
        assert_eq!(launch["keep"], true);
        assert_eq!(launch["exit_fallback"], json!({"argv":["/bin/zsh","-li"],"env_policy":"login"}));
        assert_eq!(launch["recover"]["env"], json!({}));
        assert_eq!(launch["recover"]["command"][1], "/private/login-exec.sh");
    }

    #[test]
    fn a_taken_name_gets_the_next_spelling_and_at_last_no_name() {
        let relaunch = Relaunch { name: Some("conductor".into()), ..Relaunch::default() };
        let (core, frames) = fixture_core(Value::Null);
        let taken = |params: &Value| match params["name"].as_str() {
            Some("conductor" | "conductor-2") => Err(json!({"message": "a live terminal is already named", "data": {"kind": "name_taken"}})),
            _ => Ok(json!({"address": "t2"})),
        };
        let peer = answer(&core, frames, 3, taken);
        assert_eq!(core.run_agent(vec!["pi".into()], None, json!({}), None, None, json!({}), &relaunch).unwrap(), "t2");
        let names: Vec<_> = peer.join().unwrap().iter().map(|params| params["name"].clone()).collect();
        assert_eq!(names, [json!("conductor"), json!("conductor-2"), json!("conductor-3")]);

        let (core, frames) = fixture_core(Value::Null);
        let peer = answer(&core, frames, 5, |params| if params.get("name").is_some() {
            Err(json!({"message": "a live terminal is already named", "data": {"kind": "name_taken"}}))
        } else { Ok(json!({"address": "t3"})) });
        assert_eq!(core.run_agent(vec!["pi".into()], None, json!({}), None, None, json!({}), &relaunch).unwrap(), "t3");
        assert!(peer.join().unwrap().last().unwrap().get("name").is_none(), "the agent starts unnamed rather than not at all");
    }

    #[test]
    fn terminal_names_follow_the_core_rules() {
        assert_eq!(terminal_names("Exec LPT-2249"), ["exec-lpt-2249", "exec-lpt-2249-2", "exec-lpt-2249-3", "exec-lpt-2249-4"]);
        assert_eq!(terminal_names("  —Reviewer.1  ")[0], "reviewer.1");
        assert!(terminal_names("T7").iter().all(|name| name != "t7"), "an address-shaped name is refused by the core");
        assert!(terminal_names("---").is_empty());
        assert!(terminal_names("").is_empty());
        let long = terminal_names(&"abcdefghij".repeat(5));
        assert!(long.iter().all(|name| name.len() <= 32), "{long:?}");
        assert_ne!(long[0], long[1]);
    }

    #[test]
    fn a_keep_event_with_the_durable_record_still_marks_the_terminal_restartable() {
        let mut lines = EventLines::new(&json!({"terminals":[{"address":"t1","state":"live","keep":false,"restartable":false}]}));
        assert!(lines.apply(&json!({"type":"keep","terminal":"t1","data":{"keep":true,"recover":{"command":["pi","--session","a"],"env":{}}}})));
        assert_eq!(lines.terminals[0]["recover"], json!(["pi", "--session", "a"]));
        assert_eq!(lines.terminals[0]["restartable"], true);
        assert!(lines.apply(&json!({"type":"keep","terminal":"t1","data":{"keep":true,"recover":{"command":[]}}})));
        assert_eq!(lines.terminals[0]["restartable"], false);
    }

    #[test]
    fn an_older_relay_path_gets_an_active_attach_before_its_paint_is_drawn() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let routes = Arc::new(Mutex::new(Routes::default()));
        let core = Core {
            hello: json!({"features": ["size_control"]}), writer, routes: routes.clone(),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        let peer = std::thread::spawn(move || {
            let request = || {
                let frame = frames.recv_timeout(Duration::from_secs(1)).unwrap();
                serde_json::from_slice::<Value>(&frame[HEADER..]).unwrap()
            };
            let first = request();
            assert_eq!(first["params"]["resumed"], true);
            assert_eq!(first["params"]["size_control"], true);
            let reply = |request: Value, channel, paint: &[u8]| {
                let mut routes = routes.lock().unwrap();
                routes.early.insert(channel, vec![Stream::Data(paint.to_vec())]);
                routes.replies.remove(&request["id"].as_u64().unwrap()).unwrap()
                    .send(Ok(json!({"channel": channel, "size_control": false}))).unwrap();
            };
            reply(first, 7, b"wrong grid");
            let second = request();
            assert_eq!(second["params"]["resumed"], false);
            assert_eq!(second["params"]["size_control"], false);
            assert_eq!(second["params"]["cols"], 120);
            assert_eq!(second["params"]["rows"], 40);
            reply(second, 8, b"fitted grid");
            assert_eq!(frames.recv_timeout(Duration::from_secs(1)).unwrap(), encode(7, CLOSE, &[]));
        });
        let attached = core.attach("older/t1", 120, 40, json!({}), true).unwrap();
        assert!(!attached.size_control);
        assert_eq!(attached.channel, 8);
        assert!(matches!(attached.stream.try_recv(), Ok(Stream::Data(bytes)) if bytes == b"fitted grid"));
        peer.join().unwrap();
    }

    #[test]
    fn replies_are_tagged_only_on_capable_attach_channels() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null, writer, routes: Arc::new(Mutex::new(Routes::default())),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        core.routes.lock().unwrap().automatic_input.insert(7);
        core.automatic_input(7, b"\x1b");
        core.automatic_input(7, b"[48;24;80t");
        core.input(7, b"x");
        core.automatic_input(8, b"old core reply");
        core.automatic_input(7, b"");
        let sent: Vec<_> = frames.try_iter().map(|frame| (frame[4], frame[HEADER..].to_vec())).collect();
        assert_eq!(sent, vec![
            (AUTOMATIC_INPUT, b"\x1b".to_vec()),
            (AUTOMATIC_INPUT, b"[48;24;80t".to_vec()),
            (DATA, b"x".to_vec()),
            (DATA, b"old core reply".to_vec()),
        ]);
    }

    #[test]
    #[ignore = "requires an isolated HC_SESSION=test-* and a running hc on PATH"]
    fn two_app_viewers_answer_queries_without_idle_size_theft() {
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        let root = std::path::PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap());
        std::fs::create_dir_all(&root).unwrap();
        let core = Core::connect().unwrap();
        let program = format!(
            "stty raw -echo; cat </dev/tty > {0}/received & printf ready; for n in 0 1 2; do \
             while [ ! -e {0}/query$n ]; do sleep 0.02; done; \
             printf '\\033[?2048l\\033[?2048h\\033_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\\033\\\\'; done; wait",
            root.display()
        );
        let result = core.call("terminal.run", json!({"argv": ["sh", "-c", program]})).unwrap();
        let t = result["address"].as_str().unwrap();
        let idle = core.attach(t, 80, 24, json!({}), false).unwrap();
        let leader = core.attach(t, 100, 30, json!({}), false).unwrap();
        let capable = core.routes.lock().unwrap().automatic_input.contains(&idle.channel);
        let mut idle_vt = crate::vt::Vt::new(80, 24);
        let mut leader_vt = crate::vt::Vt::new(100, 30);
        idle_vt.resize(80, 24, 10, 20);
        leader_vt.resize(100, 30, 10, 20);
        idle_vt.set_core_size_reports(idle.size_control);
        leader_vt.set_core_size_reports(leader.size_control);
        for round in 0..3 {
            std::fs::write(root.join(format!("query{round}")), "").unwrap();
            for (name, viewer, vt, expected) in [
                ("idle", &idle, &mut idle_vt, if capable { 100 } else { 80 }),
                ("leader", &leader, &mut leader_vt, 100),
            ] {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut replies = Vec::new();
                while !replies.windows(3).any(|w| w == b";OK") {
                    assert!(std::time::Instant::now() < deadline, "query never reached {name}");
                    match viewer.stream.try_recv() {
                        Ok(Stream::Data(bytes)) => {
                            vt.write(&bytes);
                            core.credit(viewer.channel, bytes.len());
                            replies.extend(vt.take_replies());
                        }
                        Ok(Stream::SizeControl { cols, rows, .. }) => vt.resize(cols, rows, 10, 20),
                        Ok(_) => panic!("viewer disconnected"),
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
                core.automatic_input(viewer.channel, &replies);
                let size = core.call("terminal.get", json!({"terminal": t})).unwrap();
                eprintln!("round {round} {name}: {}x{}, replies {:?}", size["cols"], size["rows"], String::from_utf8_lossy(&replies));
                assert_eq!(size["cols"], expected);
            }
        }
        core.automatic_input(leader.channel, b"done");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let received = std::fs::read(root.join("received")).unwrap_or_default();
            if received.ends_with(b"done") {
                assert_eq!(received.windows(3).filter(|w| *w == b";OK").count(), 3, "{received:?}");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        core.call("terminal.kill", json!({"terminal": t})).unwrap();
    }

    fn hello(generation: u64, version: &str, methods: &[&str]) -> Value {
        json!({ "generation": generation, "version": version, "methods": methods })
    }

    #[test]
    fn a_core_serves_the_app_by_generation_version_and_methods() {
        assert_eq!(check(&hello(1, "9.9.9", USES)), Ok(()));
        assert_eq!(check(&hello(1, "0.0.1", USES)), Err(Mismatch::TooOld { have: "0.0.1".into(), need: core_min().into() }));
        assert_eq!(check(&hello(2, "9.9.9", USES)), Err(Mismatch::Newer { generation: 2 }));
        assert_eq!(check(&hello(1, "9.9.9", &["terminal.run"])), Err(Mismatch::Missing(USES[1..].iter().map(|m| m.to_string()).collect())));
        // 0.10 is newer than 0.9 (numbers, not text).
        assert!(semver("0.10.0") > semver("0.9.3"));
    }

    #[test]
    fn cores_without_the_new_child_lifetime_default_can_still_serve_the_app() {
        for have in ["0.1.11", "0.1.12"] {
            assert_eq!(check(&hello(GENERATION, have, USES)), Ok(()));
        }
        assert!(matches!(check(&hello(GENERATION, "0.1.10", USES)), Err(Mismatch::TooOld { .. })));
    }
}
