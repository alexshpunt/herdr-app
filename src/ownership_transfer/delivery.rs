//! Durable transfer outbox and fenced, typed delivery to managed Pi sessions.
use super::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Intent {
    request: DropRequest,
    old_owner: Option<Identity>,
    target: Value,
    revision: Option<u64>,
}

impl Intent {
    pub fn new(
        request: DropRequest,
        old_owner: Option<Identity>,
        target: Value,
        revision: Option<u64>,
    ) -> Self {
        Self {
            request,
            old_owner,
            target,
            revision,
        }
    }

    fn key(&self, key: &DocKey) -> DocKey {
        receipt_key(key, &self.request.request_id)
    }

    fn recipients(&self) -> impl Iterator<Item = (&'static str, &Identity)> {
        // Stop the previous watch before a sleeping new owner needs a wake.
        self.old_owner
            .iter()
            .map(|old| ("loss", old))
            .chain(std::iter::once(("moved", &self.request.target)))
            .chain(self.request.owner.iter().map(|owner| ("gain", owner)))
    }
}

fn receipt_key(key: &DocKey, request_id: &str) -> DocKey {
    let digest = fingerprint(&[&key.name, request_id]);
    DocKey {
        machine: key.machine.clone(),
        name: format!("ha.{}", &digest[..28]),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Ack {
    Queued,
    Persisted,
    Superseded,
    RecipientGone,
}

impl Ack {
    fn final_notice(self) -> bool {
        self != Self::Queued
    }
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    request: DropRequest,
    states: BTreeMap<String, Ack>,
}

fn read_receipt(core: &Core, key: &DocKey) -> Result<(u64, Option<Receipt>), String> {
    let current = get_doc(core, key)?;
    let version = current["version"]
        .as_u64()
        .ok_or("Invalid ownership delivery receipt version")?;
    if version == 0 && current["value"].is_null() {
        return Ok((0, None));
    }
    let receipt = serde_json::from_value(current["value"].clone())
        .map_err(|_| "Invalid ownership delivery receipt")?;
    Ok((version, Some(receipt)))
}

fn acknowledge(
    core: &Core,
    intent: &Intent,
    key: &DocKey,
    kind: &str,
    state: Ack,
) -> Result<(), String> {
    let (version, receipt) = read_receipt(core, key)?;
    let mut receipt = receipt.unwrap_or_else(|| Receipt {
        request: intent.request.clone(),
        states: BTreeMap::new(),
    });
    if receipt.request != intent.request {
        return Err("Ownership delivery receipt has a different request".into());
    }
    if receipt
        .states
        .get(kind)
        .is_some_and(|old| old.final_notice() || *old == state)
    {
        return Ok(());
    }
    receipt.states.insert(kind.to_owned(), state);
    core.call_timeout(
        "doc.set",
        cas_params(key, version, json!(receipt)),
        WRITE_TIMEOUT,
    )
    .map_err(|e| format!("Cannot record ownership delivery: {e:#}"))?;
    Ok(())
}

pub(super) fn intents(stored: &Value) -> Result<Vec<Intent>, String> {
    let Some(value) = stored.get(INTENTS) else {
        return Ok(Vec::new());
    };
    let intents: Vec<Intent> =
        serde_json::from_value(value.clone()).map_err(|_| "Invalid ownership delivery intents")?;
    if intents.len() > MAX_INTENTS {
        return Err("Invalid ownership delivery queue length".into());
    }
    Ok(intents)
}

pub(super) fn unresolved(core: &Core, edge: &Edge) -> Result<Vec<Intent>, String> {
    let mut pending = Vec::new();
    for mut intent in intents(edge.stored())? {
        let (_, receipt) = read_receipt(core, &intent.key(&edge.key))?;
        let done = receipt.is_some_and(|receipt| {
            receipt.request == intent.request
                && intent.recipients().all(|(kind, _)| {
                    receipt
                        .states
                        .get(kind)
                        .is_some_and(|ack| ack.final_notice())
                })
        });
        if !done {
            intent.revision.get_or_insert(edge.revision());
            pending.push(intent);
        }
    }
    Ok(pending)
}

pub(super) fn replay(
    core: &Core,
    key: &DocKey,
    stored: &Value,
    request: &DropRequest,
) -> Result<Option<Value>, String> {
    let previous = intents(stored)?
        .into_iter()
        .find(|intent| intent.request.request_id == request.request_id)
        .map(|intent| intent.request);
    let known = match previous {
        Some(previous) => Some(previous),
        None => read_receipt(core, &receipt_key(key, &request.request_id))?
            .1
            .map(|receipt| receipt.request),
    };
    match known {
        Some(previous) if previous == *request => Ok(Some(json!({"state":"committed"}))),
        Some(_) => Err("A different drop already used this request ID".into()),
        None => Ok(None),
    }
}

fn replaced_session(record: &Value, expected: &Identity) -> bool {
    agents::pi_label(record).is_some_and(|pi| {
        pi["session"] != expected.session
            && (current_identity(record, &pi) || record["state"] == "asleep")
    })
}

fn recipient_gone(record: &Value, expected: &Identity) -> bool {
    // Core cannot restart a finished terminal in place. A sleeping or waking
    // recipient can still return in the same terminal and session.
    record["state"] == "finished" || replaced_session(record, expected)
}

fn dispatch(
    core: &Core,
    intent: &Intent,
    revision: u64,
    kind: &str,
    recipient: &Identity,
    current: bool,
    active: &str,
    accepted: bool,
) -> Result<Option<Ack>, String> {
    if kind == "gain" && !current {
        return Ok(Some(Ack::Superseded));
    }
    let mut record = match get_record_raw(core, &recipient.terminal) {
        Ok(record) if !recipient_gone(&record, recipient) => record,
        Ok(_) => return Ok(Some(Ack::RecipientGone)),
        Err(error) if hc::error_kind(&error) == Some("not_found") => {
            return Ok(Some(Ack::RecipientGone));
        }
        Err(error) => return Err(format!("Cannot inspect {}: {error:#}", recipient.terminal)),
    };
    let pi = pi_identity(&record, recipient)?;
    if record["state"] == "asleep" && kind == "gain" && !accepted {
        record = agents::wake_for_ownership(core, &recipient.terminal, &record, &pi)?;
    }
    if !current_identity(&record, &pi_identity(&record, recipient)?) {
        return Ok(None);
    }
    let mut target = intent.target.clone();
    if kind != "gain" {
        // Assignment text belongs only to the gaining owner.
        target
            .as_object_mut()
            .expect("intent has a target object")
            .remove("task");
    } else {
        let refreshed = get_record(core, active)?;
        let pi = pi_identity(&refreshed, &intent.request.target)?;
        target["pid"] = pi["pid"].clone();
        target["terminal"] = json!(active);
    }
    let id = fingerprint(&[
        &intent.request.request_id,
        &intent.request.target.session,
        kind,
        &recipient.terminal,
        &recipient.session,
    ]);
    let event = json!({
        "version":1, "kind":kind, "id":id, "requestId":intent.request.request_id,
        "recipient":recipient, "target":target, "oldOwner":intent.old_owner, "newOwner":intent.request.owner,
        "revision":revision, "superseded":!current,
    });
    let reply = send_event(core, recipient, &record, event)?;
    Ok(match reply["state"].as_str() {
        Some("persisted") => Some(Ack::Persisted),
        Some("queued") => Some(Ack::Queued),
        _ => None,
    })
}

fn drain_key(core: &Core, key: &DocKey) -> Result<bool, String> {
    // Drop and automatic report admission share this boundary with gain. A late
    // gain must not wake B after B lost A.
    let _gate = GATE
        .lock()
        .map_err(|_| "Ownership coordinator unavailable")?;
    if reconcile(core)?.is_some_and(|attempt| attempt.key == *key) {
        return Ok(true);
    }
    let doc = get_doc(core, key)?;
    let stored = &doc["value"];
    let pending = intents(stored)?;
    if pending.is_empty() {
        return Ok(false);
    }
    relations::validate_document(&doc)?;
    let revision = relations::revision(&doc);
    let mut remaining = false;
    let mut blocked = HashSet::new();
    for intent in pending {
        let receipt_key = intent.key(key);
        let receipt = read_receipt(core, &receipt_key)?.1;
        if receipt
            .as_ref()
            .is_some_and(|receipt| receipt.request != intent.request)
        {
            return Err("Ownership delivery receipt has a different request".into());
        }
        let epoch = intent.revision.unwrap_or(revision);
        let active = if stored["version"] == 2 {
            stored["active"]
                .as_str()
                .ok_or("No active helper terminal")?
        } else {
            &intent.request.target.terminal
        };
        let active_record = get_record_raw(core, active);
        // Temporary loss of an active route is not proof of supersession.
        let target_gone = match &active_record {
            Ok(record) => replaced_session(record, &intent.request.target),
            Err(error) => hc::error_kind(error) == Some("not_found") && stored["pending"].is_null(),
        };
        let superseded = epoch != revision
            || stored["targetSession"] != intent.request.target.session
            || stored["owner"] != json!(intent.request.owner)
            || target_gone;
        let current = !superseded
            && stored["pending"].is_null()
            && active_record.is_ok_and(|record| {
                pi_identity(&record, &intent.request.target).is_ok()
                    && relations::resolve(active, &record, &doc).is_ok()
            });
        remaining |= drain_recipients(
            &intent,
            receipt.as_ref(),
            &mut blocked,
            |kind, recipient, accepted| {
                if !current && !superseded {
                    return Ok(None);
                }
                let ack = dispatch(
                    core, &intent, epoch, kind, recipient, current, active, accepted,
                )?;
                if let Some(ack) = ack {
                    acknowledge(core, &intent, &receipt_key, kind, ack)?;
                }
                Ok(ack)
            },
        );
    }
    Ok(remaining)
}

fn drain_recipients(
    intent: &Intent,
    receipt: Option<&Receipt>,
    blocked: &mut HashSet<Identity>,
    mut attempt: impl FnMut(&str, &Identity, bool) -> Result<Option<Ack>, String>,
) -> bool {
    let mut remaining = false;
    for (kind, recipient) in intent.recipients() {
        let previous = receipt.and_then(|r| r.states.get(kind)).copied();
        if previous.is_some_and(Ack::final_notice) {
            continue;
        }
        if blocked.contains(recipient) {
            remaining = true;
            continue;
        }

        let complete = match attempt(kind, recipient, previous == Some(Ack::Queued)) {
            Ok(ack) => ack.is_some_and(Ack::final_notice),
            Err(error) => {
                tracing::debug!(
                    "ownership {kind} for {} remains pending: {error}",
                    recipient.terminal
                );
                false
            }
        };
        // One recipient's delivery or receipt failure must not block the others.
        // But this recipient must not see a newer transition before this one.
        if !complete {
            remaining = true;
            blocked.insert(recipient.clone());
        }
    }
    remaining
}

const DELIVERY_RETRY: Duration = Duration::from_secs(3);
const CONNECTION_RETRY: Duration = Duration::from_secs(15);
#[derive(Default)]
struct DeliveryWork {
    running: bool,
    scans: HashMap<String, Instant>,
    due: HashMap<DocKey, Instant>,
}
static DELIVERY: std::sync::LazyLock<Mutex<DeliveryWork>> =
    std::sync::LazyLock::new(Default::default);

pub(super) fn enqueue(key: DocKey) {
    if let Ok(mut work) = DELIVERY.lock() {
        work.due.insert(key, Instant::now());
    }
}

pub(crate) fn schedule_delivery(
    core: &Arc<Core>,
    scan: bool,
    peers: &[String],
    events: &HashSet<(String, String)>,
) {
    if !doc_listing_supported(core) {
        return;
    }
    let now = Instant::now();
    let Ok(mut work) = DELIVERY.lock() else {
        return;
    };
    if scan {
        work.scans.insert(String::new(), now);
        for peer in peers {
            work.scans.insert(peer.clone(), now);
        }
    }
    for (machine, name) in events {
        if let Some(due) = work.due.get_mut(&DocKey {
            machine: machine.clone(),
            name: name.clone(),
        }) {
            *due = now;
        }
    }
    if work.running
        || !(work
            .scans
            .values()
            .chain(work.due.values())
            .any(|&due| due <= now))
    {
        return;
    }
    work.running = true;
    let scans = take_due(&mut work.scans, now);
    let due = take_due(&mut work.due, now);
    let core = core.clone();
    std::thread::spawn(move || {
        let mut delayed_scans = Vec::new();
        let mut pending: HashSet<_> = due.into_iter().collect();
        for machine in scans {
            match core.call_timeout(
                "doc.list",
                json!({
                    "prefix":"ho.", "on":(!machine.is_empty()).then_some(&machine)
                }),
                READ_TIMEOUT,
            ) {
                Ok(list) => {
                    pending.extend(recovery_keys(&machine, &list, |key| get_doc(&core, key)))
                }
                Err(_) => delayed_scans.push(machine),
            }
        }
        let retry = pending
            .into_iter()
            .filter(|key| !matches!(drain_key(&core, key), Ok(false)))
            .collect::<Vec<_>>();
        let Ok(mut work) = DELIVERY.lock() else {
            return;
        };
        let now = Instant::now();
        for machine in delayed_scans {
            work.scans.entry(machine).or_insert(now + CONNECTION_RETRY);
        }
        for key in retry {
            work.due.entry(key).or_insert(now + DELIVERY_RETRY);
        }
        work.running = false;
    });
}

fn recovery_keys(
    machine: &str,
    list: &Value,
    mut read: impl FnMut(&DocKey) -> Result<Value, String>,
) -> impl Iterator<Item = DocKey> {
    list["docs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |entry| {
            let key = DocKey {
                machine: machine.to_owned(),
                name: entry["name"].as_str()?.to_owned(),
            };
            // Mailboxes share the ho prefix. Skip only a confirmed non-outbox;
            // the worker retries read failures even if no more events arrive.
            match read(&key) {
                Ok(doc) if doc["value"].get(INTENTS).is_none() => None,
                _ => Some(key),
            }
        })
}

fn take_due<K: Clone + Eq + std::hash::Hash>(
    queue: &mut HashMap<K, Instant>,
    now: Instant,
) -> Vec<K> {
    let mut ready = Vec::new();
    queue.retain(|key, &mut due| {
        if due > now {
            true
        } else {
            ready.push(key.clone());
            false
        }
    });
    ready
}

#[derive(Deserialize)]
struct ReportInput {
    id: String,
    target: ReportTarget,
    revision: u64,
    report: ReportBody,
    claimant: Claimant,
}

#[derive(Deserialize, Serialize)]
struct ReportTarget {
    terminal: String,
    session: Option<String>,
    root: String,
    pid: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportBody {
    custom_type: String,
    content: String,
    details: Value,
    wake: bool,
}

#[derive(Deserialize)]
struct Claimant {
    pid: u64,
    session: String,
}

fn startup_timeout(input: &ReportInput) -> bool {
    input.report.details["reason"] == "startup-timeout" && input.target.session.is_none()
}

fn startup_launch_matches(input: &ReportInput, caller: &Identity, record: &Value) -> bool {
    input.revision == 0
        && input.target.pid.is_none()
        && input.target.terminal == input.target.root
        && record["state"] == "live"
        && record[agents::PI_CRASH].is_null()
        // An invalid or stale published label is not an unpublished Pi.
        && record.pointer("/labels/herdr.pi").is_none()
        && record.pointer("/labels/herdr.helper-root").is_none()
        && matches!(record["labels"]["herdr.relation"].as_str(), Some("subagent" | "replica"))
        && relations::label(record, "herdr.helper-owner").ok().flatten() == Some(json!(caller))
}

fn startup_edge(
    core: &Core,
    input: &ReportInput,
    caller: &Identity,
    record: Value,
) -> Result<Option<Edge>, String> {
    if !startup_launch_matches(input, caller, &record) {
        return Ok(None);
    }
    let root = input.target.root.clone();
    let key = DocKey::from_root(&root)?;
    let doc = get_doc(core, &key)?;
    relations::validate_document(&doc)?;
    // A warning before the helper publishes has no session to authorize. The
    // immutable launch relation is sufficient only in the absence of a CAS.
    if doc["version"] != 0 {
        return Ok(None);
    }
    let record = get_record(core, &root)?;
    if !startup_launch_matches(input, caller, &record) {
        return Ok(None);
    }
    Ok(Some(Edge {
        root,
        key,
        record,
        doc,
        owner: Some(caller.clone()),
    }))
}

fn report_edge(
    core: &Core,
    input: &ReportInput,
    caller: &Identity,
    crash: &Value,
) -> Result<Option<Edge>, String> {
    let target = &input.target;
    let mut record = match get_record_raw(core, &target.terminal) {
        Ok(record) => record,
        Err(error) if hc::error_kind(&error) == Some("not_found") => return Ok(None),
        Err(error) => return Err(format!("Cannot resolve the report target: {error:#}")),
    };
    if agents::crash_signal(&record, crash).is_some() {
        record[agents::PI_CRASH] = crash.clone();
    }
    if startup_timeout(input) {
        return startup_edge(core, input, caller, record);
    }
    let pi = agents::pi_label(&record);
    if target.session.is_none() {
        if record["state"] != "finished"
            || pi.is_some()
            || input.revision != 0
            || target.pid.is_some()
        {
            return Err("The helper's Pi session is required".into());
        }
    } else if !pi.is_some_and(|pi| {
        pi["session"].as_str() == target.session.as_deref()
            && target.pid.is_none_or(|pid| pi["pid"] == pid)
    }) {
        return Ok(None);
    }
    edge_from(core, &target.terminal, record).map(Some)
}

fn admit_locked(
    core: &Core,
    caller: &Identity,
    input: ReportInput,
    crash: &Value,
    deadline: u64,
) -> Result<Value, String> {
    let deferred = || json!({"state":"deferred"});
    let refused = || json!({"state":"refused"});
    let key = DocKey::from_root(&input.target.root)?;
    if reconcile(core)?.is_some_and(|attempt| attempt.key == key) {
        return Ok(deferred());
    }
    let Some(edge) = report_edge(core, &input, caller, crash)? else {
        return Ok(refused());
    };
    if edge.owner.as_ref() != Some(caller)
        || edge.revision() != input.revision
        || edge.root != input.target.root
    {
        return Ok(refused());
    }
    if !edge.stored()["pending"].is_null() {
        return Ok(deferred());
    }
    if let Some(gain) = intents(edge.stored())?.into_iter().find(|intent| {
        intent.revision.unwrap_or(input.revision) == input.revision
            && intent.request.owner.as_ref() == Some(caller)
            && input.target.session.as_deref() == Some(intent.request.target.session.as_str())
    }) {
        let (_, receipt) = read_receipt(core, &gain.key(&edge.key))?;
        if !receipt.is_some_and(|receipt| {
            receipt.request == gain.request
                // Working Pi may discard a queued steer on cancel. Do not let
                // a stop arrive before the gain notice enters the session.
                && receipt.states.get("gain") == Some(&Ack::Persisted)
        }) {
            return Ok(deferred());
        }
    }
    if agents::now_ms().saturating_add(14_000) > deadline {
        return Ok(deferred());
    }
    let record = get_record(core, &caller.terminal)?;
    let pi = pi_identity(&record, caller)?;
    if !agents::current_pi(&record) || pi["pid"] != input.claimant.pid {
        return Ok(refused());
    }
    if pi["ownershipEvents"] != 1 {
        return Ok(deferred());
    }
    let event = json!({
        "version":1,"kind":"report","id":input.id,"recipient":caller,
        "target":input.target,"revision":input.revision,"report":input.report,
    });
    Ok(report_receipt(send_event(core, caller, &record, event)))
}

fn report_receipt(result: Result<Value, String>) -> Value {
    // The local Pi may refuse a request during reload, expiry or identity
    // validation. Only the App's edge check can retire this watch.
    match result {
        Ok(reply) if matches!(reply["state"].as_str(), Some("persisted" | "queued")) => reply,
        _ => json!({"state":"deferred"}),
    }
}

pub(crate) fn admit_report(
    core: &Core,
    address: &str,
    session: &str,
    pid: u64,
    input: Value,
    crash: &Value,
    deadline: u64,
) -> Value {
    let Ok(input) = serde_json::from_value::<ReportInput>(input) else {
        return json!({"state":"refused"});
    };
    if input.claimant.session != session
        || input.claimant.pid != pid
        || !valid_user_id(&input.id)
        || relations::address(&input.target.terminal).is_err()
        || relations::address(&input.target.root).is_err()
        || input.report.content.len() > 96 * 1024
        || input.report.custom_type != "herdr-replica"
    {
        return json!({"state":"refused"});
    }
    let caller = Identity {
        terminal: address.to_owned(),
        session: session.to_owned(),
    };
    let result = GATE
        .lock()
        .map_err(|_| "Ownership coordinator unavailable".to_owned())
        .and_then(|_gate| admit_locked(core, &caller, input, crash, deadline));
    result.unwrap_or_else(|error| {
        tracing::debug!("ownership report admission deferred for {address}: {error}");
        json!({"state":"deferred"})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_watch_and_helper_are_not_waiting_for_the_gaining_owner() {
        let id = |terminal: &str| Identity {
            terminal: terminal.into(),
            session: format!("session-{terminal}"),
        };
        let helper = id("t1");
        let gaining = id("t2");
        let losing = id("t3");
        let request = DropRequest {
            request_id: "move-1".into(),
            target: helper.clone(),
            owner: Some(gaining.clone()),
        };
        let intent = Intent::new(request, Some(losing.clone()), json!({}), Some(1));
        let mut blocked = HashSet::new();
        let mut attempted = Vec::new();

        let remains = drain_recipients(&intent, None, &mut blocked, |kind, recipient, _| {
            attempted.push(recipient.clone());
            match kind {
                "loss" => Err("Did not confirm the receipt write".into()),
                "moved" => Ok(Some(Ack::Persisted)),
                "gain" => Ok(None), // Still waiting for the new owner to become ready.
                _ => unreachable!(),
            }
        });

        assert_eq!(attempted, [losing.clone(), helper.clone(), gaining.clone()]);
        assert!(remains);
        assert_eq!(blocked, HashSet::from([losing.clone(), gaining.clone()]));

        let next = Intent::new(
            DropRequest {
                request_id: "move-2".into(),
                target: helper.clone(),
                owner: Some(losing),
            },
            Some(gaining),
            json!({}),
            Some(2),
        );
        let mut attempted = Vec::new();
        assert!(drain_recipients(
            &next,
            None,
            &mut blocked,
            |_, recipient, _| {
                attempted.push(recipient.clone());
                Ok(Some(Ack::Persisted))
            }
        ));
        assert_eq!(attempted, [helper]);
    }

    #[test]
    fn becoming_independent_never_dispatches_a_gain() {
        let target = Identity {
            terminal: "t1".into(),
            session: "helper".into(),
        };
        let old_owner = Identity {
            terminal: "t2".into(),
            session: "old-owner".into(),
        };
        let request = DropRequest {
            request_id: "root-drop".into(),
            target: target.clone(),
            owner: None,
        };
        let intent = Intent::new(request, Some(old_owner.clone()), json!({}), Some(1));
        assert_eq!(
            intent.recipients().collect::<Vec<_>>(),
            [("loss", &old_owner), ("moved", &target)]
        );
    }

    #[test]
    fn reconnect_schedules_an_outbox_even_when_its_initial_read_times_out() {
        let prefix = |name| DocKey {
            machine: "peer".into(),
            name,
        };
        let list = json!({"docs":[
            {"name":"ho.mailbox"}, {"name":"ho.move"}, {"name":"ho.unreadable"}
        ]});
        let recovered = recovery_keys("peer", &list, |key| match key.name.as_str() {
            "ho.mailbox" => Ok(json!({"value":{"requests":[]}})),
            "ho.move" => Ok(json!({"value":{INTENTS:[]}})),
            _ => Err("Lost the peer while reading its document".into()),
        })
        .collect::<Vec<_>>();
        assert_eq!(
            recovered,
            [prefix("ho.move".into()), prefix("ho.unreadable".into())]
        );
    }

    #[test]
    fn a_recipient_route_refusal_does_not_retire_a_current_watch() {
        let refused = report_receipt(Ok(json!({"state":"refused"})));
        assert_eq!(refused["state"], "deferred");
        let queued = report_receipt(Ok(json!({"state":"queued"})));
        assert_eq!(queued["state"], "queued");
    }

    #[test]
    fn startup_timeout_needs_the_exact_unpublished_launch() {
        let caller = Identity {
            terminal: "peer/t2".into(),
            session: "owner".into(),
        };
        let mut input: ReportInput = serde_json::from_value(json!({
            "id":"warning","revision":0,
            "target":{"terminal":"peer/t4","root":"peer/t4","session":null,"pid":null},
            "claimant":{"pid":42,"session":"owner"},
            "report":{"customType":"herdr-replica","content":"fixture","wake":true,
                "details":{"reason":"startup-timeout"}}
        }))
        .unwrap();
        let launch = json!({"state":"live","labels":{
            "herdr.relation":"replica","herdr.helper-owner":json!(caller).to_string()
        }});
        assert!(startup_timeout(&input));
        assert!(startup_launch_matches(&input, &caller, &launch));

        let other_machine = Identity {
            terminal: "t2".into(),
            ..caller.clone()
        };
        assert!(!startup_launch_matches(&input, &other_machine, &launch));
        for record in [
            json!({"state":"finished","labels":launch["labels"]}),
            json!({"state":"live","labels":{
                "herdr.relation":"replica","herdr.helper-owner":json!(caller).to_string(),
                "herdr.pi":"invalid"
            }}),
        ] {
            assert!(!startup_launch_matches(&input, &caller, &record));
        }
        input.revision = 1;
        assert!(!startup_launch_matches(&input, &caller, &launch));
        input.revision = 0;
        input.target.root = "other/t4".into();
        assert!(!startup_launch_matches(&input, &caller, &launch));
        input.target.session = Some("published".into());
        assert!(!startup_timeout(&input));
    }

    #[test]
    fn finished_recipient_releases_its_notice_without_treating_sleep_as_exit() {
        let recipient = Identity {
            terminal: "peer/t5".into(),
            session: "original".into(),
        };
        let record = |state| {
            json!({"state":state,"labels":{
                "herdr.pi":json!({"version":1,"pid":42,"session":"original"}).to_string()
            }})
        };
        assert!(!recipient_gone(&record("asleep"), &recipient));
        assert!(!recipient_gone(&record("waking"), &recipient));
        assert!(recipient_gone(&record("finished"), &recipient));
    }

    #[test]
    fn a_replacement_must_be_current_to_close_a_pending_notice() {
        let recipient = Identity {
            terminal: "peer/t5".into(),
            session: "original".into(),
        };
        let mut record = json!({"state":"live","pid":43,"labels":{
            "herdr.pi":json!({"version":1,"pid":42,"session":"replacement"}).to_string()
        }});
        assert!(!replaced_session(&record, &recipient));
        record["foreground"]["pid"] = json!(42);
        assert!(replaced_session(&record, &recipient));
        record["labels"]["herdr.pi"] = json!({"version":1,"pid":42,"session":"original"})
            .to_string()
            .into();
        assert!(!replaced_session(&record, &recipient));
    }
}
