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
        std::iter::once(("gain", &self.request.owner))
            .chain(std::iter::once(("moved", &self.request.target)))
            .chain(self.old_owner.as_ref().map(|old| ("loss", old)))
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
    let mut record = get_record(core, &recipient.terminal)?;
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
        let current = epoch == revision
            && stored["targetSession"] == intent.request.target.session
            && stored["owner"] == json!(intent.request.owner)
            && stored["pending"].is_null()
            && matches!(get_record_raw(core, active), Ok(ref record) if pi_identity(record, &intent.request.target).is_ok()
                && relations::resolve(active, record, &doc).is_ok());
        for (kind, recipient) in intent.recipients() {
            if receipt
                .as_ref()
                .and_then(|r| r.states.get(kind))
                .is_some_and(|ack| ack.final_notice())
            {
                continue;
            }
            if blocked.contains(recipient) {
                remaining = true;
                continue;
            }

            // A pending handoff is not a superseding ownership state. A
            // temporary loss of the active route is likewise not proof of loss.
            let superseded = epoch != revision
                || stored["targetSession"] != intent.request.target.session
                || stored["owner"] != json!(intent.request.owner);
            let result = if current || superseded {
                let accepted =
                    receipt.as_ref().and_then(|r| r.states.get(kind)) == Some(&Ack::Queued);
                dispatch(
                    core, &intent, epoch, kind, recipient, current, active, accepted,
                )
            } else {
                Ok(None)
            };
            let complete = match result {
                Ok(Some(ack)) => {
                    acknowledge(core, &intent, &receipt_key, kind, ack)?;
                    ack.final_notice()
                }
                Ok(None) => false,
                Err(error) => {
                    tracing::debug!(
                        "ownership {kind} for {} remains pending: {error}",
                        recipient.terminal
                    );
                    false
                }
            };
            if !complete {
                remaining = true;
                blocked.insert(recipient.clone());
            }
        }
    }
    Ok(remaining)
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
                    for entry in list["docs"].as_array().into_iter().flatten() {
                        if let Some(name) = entry["name"].as_str() {
                            let key = DocKey {
                                machine: machine.clone(),
                                name: name.to_owned(),
                            };
                            // Mailboxes share the ho prefix. Read their value
                            // once on reconnect, not on every mailbox event.
                            if get_doc(&core, &key)
                                .is_ok_and(|doc| doc["value"].get(INTENTS).is_some())
                            {
                                pending.insert(key);
                            }
                        }
                    }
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

fn report_edge(core: &Core, input: &ReportInput, crash: &Value) -> Result<Option<Edge>, String> {
    let target = &input.target;
    let mut record = match get_record_raw(core, &target.terminal) {
        Ok(record) => record,
        Err(error) if hc::error_kind(&error) == Some("not_found") => return Ok(None),
        Err(error) => return Err(format!("Cannot resolve the report target: {error:#}")),
    };
    if agents::crash_signal(&record, crash).is_some() {
        record[agents::PI_CRASH] = crash.clone();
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
    let Some(edge) = report_edge(core, &input, crash)? else {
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
            && intent.request.owner == *caller
            && input.target.session.as_deref() == Some(intent.request.target.session.as_str())
    }) {
        let (_, receipt) = read_receipt(core, &gain.key(&edge.key))?;
        if !receipt.is_some_and(|receipt| {
            receipt.request == gain.request
                && matches!(
                    receipt.states.get("gain"),
                    Some(Ack::Persisted | Ack::Queued)
                )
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
    match send_event(core, caller, &record, event) {
        Ok(reply)
            if matches!(
                reply["state"].as_str(),
                Some("persisted" | "queued" | "refused")
            ) =>
        {
            Ok(reply)
        }
        _ => Ok(deferred()),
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
