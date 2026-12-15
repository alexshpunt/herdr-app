//! Reverse App requests over the existing authenticated core connection.
//! The route stays in private terminal labels; tools never expose it.
use crate::{
    hc::{self, Core},
    mods,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasher, Hasher},
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 900 * 1024;
const MIN_ENTRY_BYTES: usize = 512;
const TTL: u64 = 120_000;
const DELETE_TIMEOUT: Duration = Duration::from_secs(90);
const IMPORT_RETRY: Duration = Duration::from_secs(15);

fn random_id() -> String {
    let random = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    format!("{:016x}{:016x}", random(), random())
}
fn identity() -> &'static (String, String) {
    static ID: OnceLock<(String, String)> = OnceLock::new();
    ID.get_or_init(|| {
        let host = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_default();
        let home = mods::app_dir();
        (
            format!(
                "{:x}",
                Sha256::digest(format!("{host}\n{}", home.display()))
            ),
            random_id(),
        )
    })
}
pub fn new_route() -> Value {
    let (app, epoch) = identity();
    json!({"version":1,"app":app,"epoch":epoch,"mailbox":format!("ho.{}", &random_id()[..28]),"receipts":1,"ownershipReports":1,"ownershipEpoch":epoch})
}
fn route(record: &Value) -> Option<Value> {
    let value: Value = serde_json::from_str(record["labels"]["herdr.app"].as_str()?).ok()?;
    let name = value["mailbox"].as_str()?;
    (value["version"] == 1
        && value["app"].is_string()
        && value["epoch"].is_string()
        && name.strip_prefix("ho.").is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 28
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        }))
    .then_some(value)
}
pub(crate) fn coordinates_ownership(record: &Value) -> bool {
    let (app, epoch) = identity();
    route(record).is_some_and(|route| route["app"] == *app
        && route["epoch"] == *epoch
        && route["ownershipReports"] == 1
        && route["ownershipEpoch"] == *epoch)
}
/// Re-read ownership before updating a cached route. terminal.run puts routes
/// on newly created terminals atomically; this path covers adoption/restart.
pub fn publish(core: &Core, address: &str, expected: &Value) -> anyhow::Result<()> {
    let record = core.terminal_get(address, &["labels"])?;
    if let Some(raw) = record["labels"]["herdr.app"].as_str() {
        let previous: Value = serde_json::from_str(raw)?;
        anyhow::ensure!(
            previous["app"] == expected["app"],
            "This terminal is routed to another App"
        );
    }
    core.terminal_label(json!({"terminal":address,"labels":{"herdr.app":expected.to_string()}}))?;
    Ok(())
}
pub enum Work {
    Route(Value),
    Request(Value),
}
#[derive(Default)]
pub struct State {
    routes: HashMap<String, Value>,
    routing: HashSet<String>,
    triggers: HashMap<String, String>,
    draining: HashSet<String>,
}
impl State {
    pub fn retain(&mut self, live: &HashMap<String, Value>) {
        self.routes.retain(|address, _| live.contains_key(address));
        self.routing.retain(|address| live.contains_key(address));
        self.triggers
            .retain(|address, _| live.contains_key(address));
    }
    pub fn reconnected(&mut self) {
        self.routing.clear();
        self.triggers.clear();
        self.draining.clear();
    }
    pub fn routed(&mut self, address: &str) {
        self.routing.remove(address);
    }
    pub fn drained(&mut self, address: &str, retry: bool) {
        self.draining.remove(address);
        if retry {
            self.triggers.remove(address);
        }
    }
    pub fn plan(&mut self, address: &str, record: &Value) -> Option<Work> {
        let (app, epoch) = identity();
        let existing = route(record);
        // An explicit route belonging to another App/home is never taken over,
        // even if its protocol version is unknown to us.
        if let Some(raw) = record["labels"]["herdr.app"].as_str() {
            let parsed: Value = serde_json::from_str(raw).ok()?;
            if parsed["app"] != *app {
                return None;
            }
        }
        let mut desired = existing
            .clone()
            .or_else(|| self.routes.get(address).cloned())
            .unwrap_or_else(new_route);
        desired["epoch"] = json!(epoch);
        desired["receipts"] = json!(1);
        desired["ownershipReports"] = json!(1);
        desired["ownershipEpoch"] = json!(epoch);
        self.routes.insert(address.into(), desired.clone());
        if existing.as_ref() != Some(&desired) {
            if self.routing.insert(address.into()) {
                return Some(Work::Route(desired));
            }
            return None;
        }
        let trigger = record["labels"]["herdr.app.request"].as_str()?;
        if trigger.is_empty()
            || self.draining.contains(address)
            || self.triggers.get(address).is_some_and(|old| old == trigger)
        {
            return None;
        }
        self.triggers.insert(address.into(), trigger.into());
        self.draining.insert(address.into());
        Some(Work::Request(desired))
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
fn on(address: &str) -> Option<&str> {
    address.split_once('/').map(|(machine, _)| machine)
}
fn document(core: &Core, address: &str, route: &Value) -> anyhow::Result<(Value, u64)> {
    let result = core.call("doc.get", json!({"name":route["mailbox"],"on":on(address)}))?;
    let version = result["version"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("Mailbox response has no version"))?;
    Ok((result["value"].clone(), version))
}
fn write(
    core: &Core,
    address: &str,
    route: &Value,
    value: &Value,
    version: u64,
) -> anyhow::Result<Value> {
    core.call(
        "doc.set",
        json!({"name":route["mailbox"],"on":on(address),"version":version,"value":value}),
    )
}
fn valid_document(value: &Value, route: &Value) -> bool {
    value["version"] == 1
        && value["epoch"] == route["epoch"]
        && value["requests"].is_object()
        && serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= LIMIT)
}
fn valid_wire(wire: &Value) -> bool {
    let Some(fields) = wire.as_object() else {
        return false;
    };
    if wire["ls"] == true {
        return fields.len() == 1;
    }
    fields.len() == 2
        && wire["args"].is_object()
        && matches!(
            wire["do"].as_str(),
            Some(
                "workflow.get"
                    | "workflow.snapshot"
                    | "machine.list"
                    | "agent.list"
                    | "agent.inspect"
                    | "agent.descendants"
                    | "agent.history"
                    | "agent.send"
                    | "agent.stop"
                    | "agent.remove"
                    | "agent.park"
                    | "agent.restore"
                    | "agent.parked"
                    | "agent.parked.forget"
                    | "agent.ownership.rpc"
                    | "agent.ownership.report"
                    | "space.new"
                    | "tab.new"
            )
        )
}
fn receipt_name(id: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(id.as_bytes()));
    format!("hr.{}", &digest[..28])
}
/// Retire legacy null receipts. A non-null receipt can still be the only
/// recovery evidence on a different machine, even if its process has exited.
fn sweep_receipts(
    methods: &Value,
    machine: Option<&str>,
    mut call: impl FnMut(&str, Value, Duration) -> anyhow::Result<Value>,
    mut retry_import: impl FnMut(),
) -> anyhow::Result<()> {
    let supports = |method| methods.as_array().is_some_and(|methods| {
        methods.iter().any(|entry| entry.as_str() == Some(method))
    });
    if !supports("doc.list") || !supports("doc.delete") {
        return Ok(());
    }

    let listing = match call("doc.list", json!({"prefix":"hr.","on":machine}), Duration::from_secs(10)) {
        Err(error) if hc::error_kind(&error) == Some("unknown_method") => return Ok(()),
        result => result?,
    };
    let entries = listing["docs"].as_array().ok_or_else(|| anyhow::anyhow!("Receipt listing has no documents"))?;
    for entry in entries {
        let Some(name) = entry["name"].as_str() else { continue };
        let Some(suffix) = name.strip_prefix("hr.") else { continue };
        if suffix.len() != 28 || !suffix.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
            continue;
        }
        let current = call("doc.get", json!({"name":name,"on":machine}), Duration::from_secs(10))?;
        let Some(version) = current["version"].as_u64().filter(|v| *v != 0) else { continue };
        if !current.get("value").is_some_and(Value::is_null) || current["version"] != entry["version"] {
            continue;
        }
        let params = json!({"name":name,"on":machine,"version":version});
        let result = call("doc.delete", params.clone(), DELETE_TIMEOUT);
        let result = match result {
            Err(error) if hc::error_kind(&error) == Some("unavailable") => {
                // A routed call can time out before the peer finishes importing.
                // The same version cannot delete a replacement document.
                retry_import();
                call("doc.delete", params, DELETE_TIMEOUT)
            }
            result => result,
        };
        match result {
            Ok(_) => {}
            Err(error) if hc::error_kind(&error) == Some("conflict") => {}
            Err(error) if hc::error_kind(&error) == Some("unknown_method") => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// At most once per core and route in an App process. The RPCs and the import
/// wait stay off the window thread. A failed sweep may be retried on reconnect.
pub fn sweep_legacy_receipts(core: std::sync::Arc<Core>, machine: Option<(&str, &Value)>) {
    type CoreIdentity = (String, String);
    type SweepKey = (CoreIdentity, Option<CoreIdentity>);
    static SWEEPS: OnceLock<std::sync::Mutex<HashSet<SweepKey>>> = OnceLock::new();
    let identity = |id: &Value, version: &Value| {
        Some((id.as_str()?.to_owned(), version.as_str()?.to_owned()))
    };
    let Some(local) = identity(&core.hello["core"]["id"], &core.hello["version"]) else { return };
    let remote = machine.and_then(|(_, fields)| identity(&fields["id"], &fields["version"]));
    if machine.is_some() && remote.is_none() { return; }
    let on = machine.map(|(name, _)| name.to_owned());
    let key = (local, remote);
    let sweeps = SWEEPS.get_or_init(Default::default);
    if !sweeps.lock().expect("receipt sweep state").insert(key.clone()) {
        return;
    }
    std::thread::spawn(move || {
        if let Err(error) = sweep_receipts(
            &core.hello["methods"],
            on.as_deref(),
            |method, params, timeout| core.call_timeout(method, params, timeout),
            || std::thread::sleep(IMPORT_RETRY),
        ) {
            sweeps.lock().expect("receipt sweep state").remove(&key);
            tracing::warn!("Cannot sweep legacy App receipts: {error:#}");
        }
    });
}

fn rpc_launch(request: &Value, record: &Value, label: &Value) -> bool {
    matches!(request["wire"]["do"].as_str(), Some("space.new" | "tab.new"))
        && label["pid"] != record["pid"]
        && (label.get("rpcOwner").is_some() || record["labels"]["herdr.view"] == "gui-v2")
}

fn process_token(request: &Value) -> Option<&str> {
    request["processToken"].as_str().filter(|token| {
        token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

fn valid_request(id: &str, request: &Value, record: &Value, now: u64) -> bool {
    let label = crate::agents::pi_label(record);
    let Some(label) = label else { return false };
    !id.is_empty()
        && id.len() <= 80
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && crate::agents::current_pi(record)
        && request["pid"] == label["pid"]
        && request["session"] == label["session"]
        && (request.get("processToken").is_none() || process_token(request).is_some())
        && (!rpc_launch(request, record, &label)
            || (record["keep"] == true
                && record["labels"]["herdr.view"] == "gui-v2"
                && record["labels"]["herdr.rpc.transition"].as_str().is_none_or(str::is_empty)
                && label["inspect"] == 1
                && crate::agents::rpc_pane(record).is_some()
                && process_token(request).is_some()))
        && (request.get("receipt").is_none()
            || request["receipt"].as_str() == Some(receipt_name(id).as_str()))
        && request["expires"]
            .as_u64()
            .is_some_and(|expires| expires > now && expires <= now.saturating_add(TTL))
        && valid_wire(&request["wire"])
}
pub fn targets_caller(wire: &Value, address: &str) -> bool {
    matches!(
        wire["do"].as_str(),
        Some("agent.send" | "agent.stop" | "agent.remove" | "agent.park")
    ) && wire["args"]["terminal"] == address
}
pub struct Claim {
    pub id: String,
    pub wire: Value,
    accepted: Value,
}
impl Claim {
    pub fn current_extension_revision(&self) -> bool {
        self.accepted["extensionRevision"].as_str() == Some(crate::pi_install::orchestration_revision())
    }
    pub fn session(&self) -> &str {
        self.accepted["session"].as_str().expect("validated mailbox caller")
    }
    pub fn pid(&self) -> u64 {
        self.accepted["pid"].as_u64().expect("validated mailbox caller PID")
    }
    pub fn deadline(&self) -> u64 {
        self.accepted["expires"].as_u64().unwrap_or(0).saturating_sub(5_000)
    }
    pub fn remaining(&self) -> Duration {
        Duration::from_millis(self.accepted["expires"].as_u64().unwrap_or(0).saturating_sub(now_ms()))
    }
    /// Extract the internal helper flag and bind ownership to the validated mailbox caller.
    pub fn helper_launch(&self, address: &str) -> anyhow::Result<Option<(Value, Value)>> {
        let mut wire = self.wire.clone();
        let Some(flag) = wire["args"].as_object_mut().and_then(|args| args.remove("helper")) else {
            return Ok(None);
        };
        anyhow::ensure!((flag == true || matches!(flag.as_str(), Some("subagent" | "replica"))) && matches!(wire["do"].as_str(), Some("space.new" | "tab.new")), "Invalid helper launch request");
        let session = self.accepted["session"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| anyhow::anyhow!("Missing caller session"))?;
        let mut owner = json!({"terminal":address,"session":session});
        if let Some(relation) = flag.as_str() { owner["relation"] = json!(relation); }
        // `askUser` only asks for a headless helper; the App decides at launch (`helper_relations::bind_headless`).
        if let Some(ask) = wire["args"].as_object_mut().and_then(|args| args.remove("askUser")) {
            anyhow::ensure!(ask.is_boolean(), "askUser must be true or false");
            owner["askUser"] = ask;
        }
        Ok(Some((wire, owner)))
    }
}
fn claim_document(
    value: &mut Value,
    route: &Value,
    record: &Value,
    now: u64,
    take: usize,
) -> anyhow::Result<(Vec<Claim>, bool)> {
    anyhow::ensure!(
        valid_document(value, route),
        "Mailbox version, epoch or bounds are invalid"
    );
    let mut claims = Vec::new();
    let mut changed = false;
    // The successful document CAS determines the order. JSON object keys
    // are random IDs and do not reflect the caller's submission order.
    let requests = value["requests"].as_object_mut().expect("validated");
    let mut ready: Vec<_> = requests.iter_mut().filter(|(_, request)| request["state"] == "ready").collect();
    ready.sort_by_key(|(_, request)| request["sequence"].as_u64().unwrap_or(0));
    for (id, request) in ready.into_iter().take(take) {
        changed = true;
        if valid_request(id, request, record, now) {
            request["state"] = json!("accepted");
            claims.push(Claim {
                id: id.clone(),
                wire: request["wire"].clone(),
                accepted: request.clone(),
            });
        } else {
            request["state"] = json!("done");
            request["result"] = if request["expires"].as_u64().is_some_and(|expiry| expiry <= now) {
                deadline_refusal()
            } else {
                json!({"error":"The App could not validate the request's caller or command. Inspect the initiating terminal before retrying."})
            };
        }
    }
    anyhow::ensure!(
        serde_json::to_vec(value)?.len() <= LIMIT,
        "Mailbox needs space for its acceptance records"
    );
    Ok((claims, changed))
}
pub fn deadline_refusal() -> Value {
    json!({
        "error":"The Herdr App could not start this request before its deadline. This request was not run. Wait for the App to respond, then retry.",
        "code":"HERDR_DEADLINE_BEFORE_DISPATCH",
        "effect":"not-applied"
    })
}

fn valid_receipt(value: &Value, claim: &Claim) -> bool {
    value["version"] == 1
        && value["id"] == claim.id
        && value["pid"] == claim.accepted["pid"]
        && value["session"] == claim.accepted["session"]
        && value["state"] == "pending"
}
fn ensure_receipt(core: &Core, address: &str, claim: &Claim) -> anyhow::Result<()> {
    let Some(name) = claim.accepted["receipt"].as_str() else {
        return Ok(());
    };
    anyhow::ensure!(name == receipt_name(&claim.id), "Invalid App receipt name");
    let current = core.call("doc.get", json!({"name":name,"on":on(address)}))?;
    anyhow::ensure!(
        valid_receipt(&current["value"], claim),
        "App receipt is missing or belongs to another request"
    );
    Ok(())
}
fn ensure_caller_process(
    core: &Core,
    address: &str,
    record: &Value,
    claim: &Claim,
) -> anyhow::Result<()> {
    // Older Workflow can still read/control a live RPC pane. Launches require
    // proof, because a queued request may outlive the process in the route.
    let Some(token) = process_token(&claim.accepted) else {
        return Ok(());
    };
    let pid = claim.accepted["pid"].as_u64().ok_or_else(|| anyhow::anyhow!("Missing caller PID"))?;
    anyhow::ensure!(crate::agents::rpc_pane(record).is_some(), "The GUI v2 route changed");
    let result = core.call_timeout(
        "terminal.process",
        json!({"terminal":address,"pid":pid,"token":token}),
        Duration::from_secs(3),
    )?;
    anyhow::ensure!(result["in_front"] == true, "The GUI v2 caller is no longer on this terminal");
    Ok(())
}

fn validate_claims(
    value: &mut Value,
    claims: Vec<Claim>,
    mut validate: impl FnMut(&Claim) -> anyhow::Result<()>,
) -> Vec<Claim> {
    claims
        .into_iter()
        .filter(|claim| match validate(claim) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!("App request {} cannot be verified: {error:#}", claim.id);
                value["requests"][&claim.id]["state"] = json!("done");
                value["requests"][&claim.id]["result"] = json!({"error":"App could not verify this request's caller or receipt; this request was not dispatched.","code":"HERDR_RECEIPT_REFUSED","effect":"not-applied"});
                false
            }
        })
        .collect()
}
pub enum NextClaim {
    Request(Claim),
    Skipped,
    Empty,
    Contended,
}
/// Only an explicit CAS conflict is retried. Unknown writes never dispatch.
pub fn claim(core: &Core, address: &str, expected: &Value) -> anyhow::Result<NextClaim> {
    for _ in 0..16 {
        let (mut value, version) = document(core, address, expected)?;
        anyhow::ensure!(valid_document(&value, expected), "Mailbox version, epoch or bounds are invalid");
        if !has_ready_requests(&value) {
            return Ok(NextClaim::Empty);
        }
        let record = core.terminal_get(address, &["labels", "state", "pid", "foreground", "keep"])?;
        anyhow::ensure!(
            route(&record).as_ref() == Some(expected),
            "The App route changed"
        );
        let before = value.clone();
        let (claims, changed) = claim_document(&mut value, expected, &record, now_ms(), 1)?;
        let claims = validate_claims(&mut value, claims, |claim| {
            ensure_receipt(core, address, claim)?;
            ensure_caller_process(core, address, &record, claim)
        });
        anyhow::ensure!(serde_json::to_vec(&value)?.len() <= LIMIT, "Mailbox needs space for receipt refusals");
        // Claim refusals before writing their receipts. A concurrent claimant
        // must not dispatch while a pre-claim refusal is being published.
        let mut rejected = Vec::new();
        if let Some(requests) = value["requests"].as_object_mut() {
            for (id, request) in requests {
                if before["requests"][id]["state"] != "ready" || request["state"] != "done" {
                    continue;
                }
                let result = request["result"].take();
                request["state"] = json!("accepted");
                request.as_object_mut().expect("request object").remove("result");
                rejected.push((Claim {
                    id: id.clone(),
                    wire: request["wire"].clone(),
                    accepted: request.clone(),
                }, result));
            }
        }
        if !changed {
            return Ok(NextClaim::Empty);
        }
        match write(core, address, expected, &value, version) {
            Ok(_) => {
                for (rejected, result) in rejected {
                    if let Err(error) = finish_refusal(core, address, expected, rejected, result) {
                        tracing::warn!("Cannot publish App request refusal for {address}: {error:#}");
                    }
                }
                return Ok(claims.into_iter().next().map_or(NextClaim::Skipped, NextClaim::Request));
            }
            Err(error) if hc::error_kind(&error) == Some("conflict") => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(NextClaim::Contended)
}
fn finish_receipt(core: &Core, address: &str, claim: &Claim, result: &Value) -> anyhow::Result<()> {
    let Some(name) = claim.accepted["receipt"].as_str() else {
        return Ok(());
    };
    anyhow::ensure!(name == receipt_name(&claim.id), "Invalid App receipt name");
    for _ in 0..16 {
        let current = core.call("doc.get", json!({"name":name,"on":on(address)}))?;
        let version = current["version"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("Receipt has no version"))?;
        let mut value = current["value"].clone();
        anyhow::ensure!(
            value["version"] == 1
                && value["id"] == claim.id
                && value["pid"] == claim.accepted["pid"]
                && value["session"] == claim.accepted["session"],
            "Receipt identity changed"
        );
        if value["state"] == "done" {
            anyhow::ensure!(value["result"] == *result, "Receipt result changed");
            return Ok(());
        }
        anyhow::ensure!(value["state"] == "pending", "Receipt is not pending");
        value["state"] = json!("done");
        value["result"] = result.clone();
        if serde_json::to_vec(&value)?.len() > LIMIT {
            value["result"] = json!({"error":"App handled the request, but its result exceeds the receipt limit. Inspect Herdr before repeating a mutation.","outcome":"unknown"});
        }
        match core.call(
            "doc.set",
            json!({"name":name,"on":on(address),"version":version,"value":value}),
        ) {
            Ok(_) => return Ok(()),
            Err(error) if hc::error_kind(&error) == Some("conflict") => continue,
            Err(error) => return Err(error),
        }
    }
    anyhow::bail!("App receipt completion could not be confirmed")
}
fn publish_completion<T>(
    receipt: impl FnOnce() -> anyhow::Result<()>,
    mailbox: impl FnOnce() -> anyhow::Result<T>,
    receipt_required: bool,
) -> anyhow::Result<T> {
    if let Err(error) = receipt() {
        if receipt_required { return Err(error); }
        tracing::warn!("Cannot publish App request refusal receipt: {error:#}");
    }
    mailbox()
}

fn finish_refusal(core: &Core, address: &str, route: &Value, claim: Claim, result: Value) -> anyhow::Result<bool> {
    publish_completion(
        || finish_receipt(core, address, &claim, &result),
        || finish_mailbox(core, address, route, &claim, &result),
        false,
    )
}

const STALE_WARNING: &str = "The orchestration extension is outdated. Run reload_pi.";
fn result_with_revision_warning(claim: &Claim, mut result: Value) -> Value {
    if claim.current_extension_revision() {
        return result;
    }
    if let Some(fields) = result.as_object_mut() {
        fields.insert("orchestrationWarning".into(), json!({"code":"HERDR_EXTENSION_STALE","message":STALE_WARNING}));
        if let Some(error) = fields.get("error").and_then(Value::as_str).map(str::to_owned) {
            fields.insert("error".into(), json!(format!("{error} {STALE_WARNING}")));
        }
    }
    result
}
/// Complete a claim and return whether the committed snapshot has more work.
pub fn finish(core: &Core, address: &str, route: &Value, claim: Claim, result: Value) -> anyhow::Result<bool> {
    let result = result_with_revision_warning(&claim, result);
    publish_completion(
        || finish_receipt(core, address, &claim, &result),
        || finish_mailbox(core, address, route, &claim, &result),
        true,
    )
}

fn completion_fits(value: &Value) -> anyhow::Result<bool> {
    let reserved = value["requests"].as_object().into_iter().flatten()
        .filter(|(_, entry)| entry["state"] != "done")
        .try_fold(0, |sum, (_, entry)| -> serde_json::Result<usize> {
            Ok(sum + MIN_ENTRY_BYTES.saturating_sub(serde_json::to_vec(entry)?.len()))
        })?;
    Ok(serde_json::to_vec(value)?.len().saturating_add(reserved) <= LIMIT)
}
fn has_ready_requests(value: &Value) -> bool {
    value["requests"].as_object().is_some_and(|requests| requests.values().any(|entry| entry["state"] == "ready"))
}

fn finish_mailbox(core: &Core, address: &str, route: &Value, claim: &Claim, result: &Value) -> anyhow::Result<bool> {
    for _ in 0..16 {
        let (mut value, version) = document(core, address, route)?;
        anyhow::ensure!(
            valid_document(&value, route),
            "The mailbox epoch changed before completion"
        );
        anyhow::ensure!(
            value["requests"][&claim.id] == claim.accepted,
            "The accepted request changed before completion"
        );
        let entry = value["requests"][&claim.id].as_object_mut().expect("accepted request");
        entry.remove("wire"); // No longer needed once the result can be read.
        entry.insert("state".into(), json!("done"));
        entry.insert("result".into(), result.clone());
        if !completion_fits(&value)? {
            value["requests"][&claim.id]["result"] = json!({"error":"App handled the request, but its result exceeds the mailbox limit. Inspect Herdr; do not repeat an unconfirmed mutation.","outcome":"unknown"});
        }
        anyhow::ensure!(completion_fits(&value)?, "App completed the request, but its response cannot fit in the mailbox; completion is unconfirmed");
        match write(core, address, route, &value, version) {
            Ok(_) => return Ok(has_ready_requests(&value)),
            Err(error) if hc::error_kind(&error) == Some("conflict") => continue,
            Err(error) => return Err(error),
        }
    }
    anyhow::bail!("Mailbox completion could not be confirmed")
}
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(105);

#[cfg(test)]
mod tests {
    fn claim_document(value: &mut Value, route: &Value, record: &Value, now: u64) -> anyhow::Result<(Vec<Claim>, bool)> {
        super::claim_document(value, route, record, now, usize::MAX)
    }
    use super::*;
    fn record() -> Value {
        json!({"state":"live","foreground":{"pid":7},"labels":{"herdr.pi":json!({"version":1,"pid":7,"session":"s1","startup":"started"}).to_string()}})
    }
    fn request() -> Value {
        json!({"pid":7,"session":"s1","expires":2000,"state":"ready","extensionRevision":crate::pi_install::orchestration_revision(),"wire":{"do":"agent.inspect","args":{"terminal":"t2"}}})
    }
    fn document(route: &Value) -> Value {
        json!({"version":1,"epoch":route["epoch"],"requests":{"request-1":request()}})
    }
    #[test]
    fn old_snapshot_requests_run_with_a_warning_even_after_reload() {
        let route = new_route();
        for revision in [None, Some("old-revision"), Some(crate::pi_install::orchestration_revision())] {
            let mut value = document(&route);
            let request = &mut value["requests"]["request-1"];
            if let Some(revision) = revision {
                request["extensionRevision"] = json!(revision);
            } else {
                request.as_object_mut().unwrap().remove("extensionRevision");
            }
            // The caller label may already be the reloaded Pi's label.
            let (claims, changed) = claim_document(&mut value, &route, &record(), 1000).unwrap();
            assert!(changed);
            assert_eq!(claims.len(), 1);
            let result = result_with_revision_warning(&claims[0], json!({"ok":true}));
            assert_eq!(result["ok"], true);
            if revision == Some(crate::pi_install::orchestration_revision()) {
                assert!(result.get("orchestrationWarning").is_none());
            } else {
                assert_eq!(result["orchestrationWarning"]["code"], "HERDR_EXTENSION_STALE");
                assert!(result["orchestrationWarning"]["message"].as_str().is_some_and(|s| !s.is_empty()));
            }
        }
    }
    #[test]
    fn old_snapshot_helper_is_admitted_and_derived_before_warning() {
        let route = new_route();
        let mut value = document(&route);
        let request = &mut value["requests"]["request-1"];
        request.as_object_mut().unwrap().remove("extensionRevision");
        request["wire"] = json!({"do":"space.new","args":{"helper":"subagent","folder":"/repo/pkg","argv":["pi"]}});
        let (claims, _) = claim_document(&mut value, &route, &record(), 1000).unwrap();
        let claim = claims.into_iter().next().expect("old request is accepted");
        let (mut wire, owner) = claim.helper_launch("t1").unwrap().unwrap();
        crate::helper_guest::prepare(&mut wire["args"], owner["relation"].as_str(), Some("/repo"), claim.current_extension_revision()).unwrap();
        assert!(wire["args"]["argv"].as_array().unwrap().iter().any(|arg| arg == "--herdr-guest"));
        let result = result_with_revision_warning(&claim, json!({"terminal":"t2"}));
        assert_eq!(result["orchestrationWarning"]["code"], "HERDR_EXTENSION_STALE");
    }
    #[test]
    fn only_the_narrow_app_protocol_is_accepted() {
        let route = new_route();
        let name = route["mailbox"].as_str().unwrap();
        assert!(name.len() <= 32, "core document names are at most 32 bytes");
        assert!(name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_.".contains(&c)));
        assert!(valid_wire(&json!({"ls":true})));
        assert!(valid_wire(&json!({"do":"machine.list","args":{}})));
        assert!(valid_wire(&json!({"do":"agent.history","args":{"terminal":"remote/t1"}})));
        assert!(!targets_caller(&json!({"do":"agent.history","args":{"terminal":"remote/t1"}}), "remote/t1"));
        assert!(valid_wire(&json!({"do":"space.new","args":{}})));
        for wire in [
            json!({"shot":"secret"}),
            json!({"ls":true,"do":"app.quit"}),
            json!({"do":"app.quit","args":{}}),
            json!({"do":"agent.remove","args":null}),
        ] {
            assert!(!valid_wire(&wire));
        }
    }
    #[test]
    fn helper_marker_uses_only_the_authenticated_caller() {
        assert!(valid_wire(&json!({"do":"agent.ownership.rpc","args":{"method":"doc.get","params":{"name":"ho.1234567890123456789012345678"}}})));
        let route = new_route();
        let mut value = document(&route);
        value["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"helper":true,"name":"worker","argv":["pi"]}});
        let (claims, _) = claim_document(&mut value, &route, &record(), 1000).unwrap();
        let (wire, owner) = claims[0].helper_launch("workstation/t1").unwrap().unwrap();
        assert_eq!(wire, json!({"do":"space.new","args":{"name":"worker","argv":["pi"]}}));
        assert_eq!(owner, json!({"terminal":"workstation/t1","session":"s1"}));
        for relation in ["subagent", "replica"] {
            let mut typed = document(&route);
            typed["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"helper":relation}});
            let (claims, _) = claim_document(&mut typed, &route, &record(), 1000).unwrap();
            let (_, owner) = claims[0].helper_launch("workstation/t1").unwrap().unwrap();
            assert_eq!(owner, json!({"terminal":"workstation/t1","session":"s1","relation":relation}));
        }
        let mut ordinary = document(&route);
        let (claims, _) = claim_document(&mut ordinary, &route, &record(), 1000).unwrap();
        assert!(claims[0].helper_launch("workstation/t1").unwrap().is_none());
        let mut forged = document(&route);
        forged["requests"]["request-1"]["session"] = json!("forged");
        forged["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"helper":true}});
        assert!(claim_document(&mut forged, &route, &record(), 1000).unwrap().0.is_empty());
        for name in ["space.new", "tab.new"] {
            assert!(crate::commands::validate_args(crate::commands::find(name).unwrap(), &json!({"helper":true})).is_err());
        }
        let mut invalid = document(&route);
        invalid["requests"]["request-1"]["wire"] = json!({"do":"agent.send","args":{"helper":true}});
        let (claims, _) = claim_document(&mut invalid, &route, &record(), 1000).unwrap();
        assert!(claims[0].helper_launch("workstation/t1").is_err());
    }
    #[test]
    fn ask_user_rides_a_helper_launch_and_is_not_a_launch_argument() {
        let route = new_route();
        for ask in [true, false] {
            let mut value = document(&route);
            value["requests"]["request-1"]["wire"] = json!({"do":"tab.new","args":{"helper":"subagent","askUser":ask,"name":"worker","argv":["pi"]}});
            let (claims, _) = claim_document(&mut value, &route, &record(), 1000).unwrap();
            let (wire, owner) = claims[0].helper_launch("workstation/t1").unwrap().unwrap();
            assert_eq!(wire, json!({"do":"tab.new","args":{"name":"worker","argv":["pi"]}}), "the launch arguments carry no mark");
            assert_eq!(owner, json!({"terminal":"workstation/t1","session":"s1","relation":"subagent","askUser":ask}));
        }
        // Without the field a helper keeps the old owner binding: visible.
        let mut plain = document(&route);
        plain["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"helper":"subagent"}});
        let (claims, _) = claim_document(&mut plain, &route, &record(), 1000).unwrap();
        assert_eq!(claims[0].helper_launch("workstation/t1").unwrap().unwrap().1, json!({"terminal":"workstation/t1","session":"s1","relation":"subagent"}));
        // Only a boolean, and only on a helper launch: an ordinary launch cannot claim the mark.
        let mut bad = document(&route);
        bad["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"helper":"subagent","askUser":"no"}});
        let (claims, _) = claim_document(&mut bad, &route, &record(), 1000).unwrap();
        assert!(claims[0].helper_launch("workstation/t1").is_err());
        let mut ordinary = document(&route);
        ordinary["requests"]["request-1"]["wire"] = json!({"do":"space.new","args":{"askUser":false}});
        let (claims, _) = claim_document(&mut ordinary, &route, &record(), 1000).unwrap();
        assert!(claims[0].helper_launch("workstation/t1").unwrap().is_none());
        assert!(crate::commands::validate_args(crate::commands::find("space.new").unwrap(), &json!({"askUser":false})).is_err());
    }
    #[test]
    fn parked_commands_are_allowed_and_never_take_an_owner_from_the_request() {
        let route = new_route();
        for name in ["agent.park", "agent.restore", "agent.parked", "agent.parked.forget"] {
            assert!(valid_wire(&json!({"do":name,"args":{}})), "{name} is part of the narrow protocol");
        }
        assert!(targets_caller(&json!({"do":"agent.park","args":{"terminal":"remote/t1"}}), "remote/t1"));
        assert!(!targets_caller(&json!({"do":"agent.restore","args":{"id":"pk-1"}}), "remote/t1"));
        // The restore claim names no launch owner: the App derives it from the claim's own terminal and session.
        let mut restore = document(&route);
        restore["requests"]["request-1"]["wire"] = json!({"do":"agent.restore","args":{"id":"pk-1","requestId":"r1"}});
        let (claims, _) = claim_document(&mut restore, &route, &record(), 1000).unwrap();
        assert!(claims[0].helper_launch("workstation/t1").unwrap().is_none());
        assert_eq!(claims[0].session(), "s1");
        // A request from another session or pid is never claimed, whatever its arguments say.
        for (field, forged) in [("session", json!("forged")), ("pid", json!(99))] {
            let mut stranger = document(&route);
            stranger["requests"]["request-1"][field] = forged;
            stranger["requests"]["request-1"]["wire"] = json!({"do":"agent.restore","args":{"id":"pk-1","owner":{"terminal":"t9","session":"other"}}});
            assert!(claim_document(&mut stranger, &route, &record(), 1000).unwrap().0.is_empty());
        }
        // Owner-like fields are not arguments of any parked command.
        for (name, args) in [
            ("agent.restore", json!({"id":"pk-1","owner":{"session":"other"}})),
            ("agent.restore", json!({"id":"pk-1","helper":true})),
            ("agent.park", json!({"terminal":"t5","pid":7,"session":"s","revision":0,"owner":"x"})),
            ("agent.parked.forget", json!({"id":"pk-1","session":"other"})),
        ] {
            assert!(crate::commands::validate_args(crate::commands::find(name).unwrap(), &args).is_err(), "{name} rejects {args}");
        }
    }
    #[test]
    fn rpc_launches_require_a_current_kept_route_and_holder_token() {
        let route = new_route();
        let pi = json!({"version":1,"pid":7,"session":"s1","rpcOwner":6,"inspect":1});
        let rpc = json!({"version":1,"owner":6,"pid":7,"session":"s1","socket":"/tmp/pi-rpc-preview-aBc012/s"});
        let current = json!({"state":"live","keep":true,"pid":6,"foreground":{"pid":6},"labels":{
            "herdr.pi":pi.to_string(),"herdr.rpc":rpc.to_string(),"herdr.view":"gui-v2"
        }});
        for (command, helper) in [("space.new", None), ("tab.new", Some("subagent"))] {
            let mut mailbox = document(&route);
            let request = &mut mailbox["requests"]["request-1"];
            request["wire"] = json!({"do":command,"args":{}});
            if let Some(helper) = helper {
                request["wire"]["args"]["helper"] = json!(helper);
            }
            assert!(claim_document(&mut mailbox.clone(), &route, &current, 1000).unwrap().0.is_empty());
            mailbox["requests"]["request-1"]["processToken"] = json!("c".repeat(32));
            let (claims, _) = claim_document(&mut mailbox.clone(), &route, &current, 1000).unwrap();
            assert_eq!(claims.len(), 1);
            let owner = claims[0].helper_launch("wsl/t1").unwrap().map(|(_, owner)| owner);
            assert_eq!(owner, helper.map(|relation| json!({"terminal":"wsl/t1","session":"s1","relation":relation})));

            let mut ended = current.clone();
            ended["state"] = json!("finished");
            let mut moved = current.clone();
            moved["pid"] = json!(8);
            let mut switching = current.clone();
            switching["labels"]["herdr.rpc.transition"] = json!("Returning to Pi");
            for stale in [ended, moved, switching] {
                assert!(claim_document(&mut mailbox.clone(), &route, &stale, 1000).unwrap().0.is_empty());
            }
            for (field, invalid) in [("pid", json!(8)), ("session", json!("s2")), ("processToken", json!("not a token"))] {
                let mut stale = mailbox.clone();
                stale["requests"]["request-1"][field] = invalid;
                assert!(claim_document(&mut stale, &route, &current, 1000).unwrap().0.is_empty());
            }
            // A foreground TUI still launches with the original protocol.
            mailbox["requests"]["request-1"].as_object_mut().unwrap().remove("processToken");
            assert_eq!(claim_document(&mut mailbox, &route, &record(), 1000).unwrap().0.len(), 1);
        }
    }

    #[test]
    fn a_remote_caller_cannot_mutate_its_own_agent() {
        for action in ["agent.send", "agent.stop", "agent.remove"] {
            assert!(targets_caller(
                &json!({"do":action,"args":{"terminal":"remote/t1"}}),
                "remote/t1"
            ));
            assert!(!targets_caller(
                &json!({"do":action,"args":{"terminal":"other/t1"}}),
                "remote/t1"
            ));
        }
        assert!(!targets_caller(
            &json!({"do":"agent.inspect","args":{"terminal":"remote/t1"}}),
            "remote/t1"
        ));
    }
    #[test]
    fn claims_require_current_pid_session_deadline_and_epoch() {
        let route = new_route();
        let record = record();
        let mut value = document(&route);
        let (claims, changed) = claim_document(&mut value, &route, &record, 1000).unwrap();
        assert!(changed);
        assert_eq!(claims.len(), 1);
        assert_eq!(value["requests"]["request-1"]["state"], "accepted");
        assert!(claim_document(&mut value, &route, &record, 1000)
            .unwrap()
            .0
            .is_empty());
        for (key, invalid) in [
            ("pid", json!(8)),
            ("session", json!("other")),
            ("expires", json!(999)),
            ("expires", json!(200000)),
        ] {
            let mut value = document(&route);
            value["requests"]["request-1"][key] = invalid;
            assert!(claim_document(&mut value, &route, &record, 1000)
                .unwrap()
                .0
                .is_empty());
            assert_eq!(value["requests"]["request-1"]["state"], "done");
        }
        let mut value = document(&route);
        value["epoch"] = json!("old");
        assert!(claim_document(&mut value, &route, &record, 1000).is_err());
        let mut stale = record.clone();
        stale["foreground"]["pid"] = json!(8);
        assert!(claim_document(&mut document(&route), &route, &stale, 1000)
            .unwrap()
            .0
            .is_empty());
    }
    #[test]
    fn a_receipt_must_belong_to_its_request() {
        let route = new_route();
        let record = record();
        let mut value = document(&route);
        assert_eq!(receipt_name("request-1"), "hr.19f1064b619d49d35392eac7261c");
        value["requests"]["request-1"]["receipt"] = json!(receipt_name("request-1"));
        assert_eq!(claim_document(&mut value, &route, &record, 1000).unwrap().0.len(), 1);
        let mut value = document(&route);
        value["requests"]["request-1"]["receipt"] = json!(receipt_name("another-request"));
        assert!(claim_document(&mut value, &route, &record, 1000).unwrap().0.is_empty());
    }
    #[test]
    fn startup_receipt_sweep_reclaims_only_unchanged_legacy_tombstones() {
        let retired = receipt_name("retired");
        let live = receipt_name("live");
        let raced = receipt_name("raced");
        let mut docs = std::collections::BTreeMap::from([
            (retired.clone(), json!({"value":null, "version":4})),
            (live.clone(), json!({"value":{"state":"done"}, "version":1})),
            (raced.clone(), json!({"value":null, "version":3})),
            ("hr.other".to_owned(), json!({"value":null, "version":1})),
        ]);
        let rpc_error = |kind| hc::RpcError(json!({"data":{"kind":kind}})).into();
        let mut delete_attempts = 0;
        let mut retries = 0;
        sweep_receipts(&json!(["doc.list", "doc.delete"]), Some("peer"), |method, params, timeout| {
            assert_eq!(params["on"], "peer");
            match method {
                "doc.list" => {
                    assert_eq!(params["prefix"], "hr.");
                    Ok(json!({"docs":docs.iter().map(|(name, data)| json!({"name":name, "version":data["version"]})).collect::<Vec<_>>()}))
                }
                "doc.get" => Ok(docs[params["name"].as_str().unwrap()].clone()),
                "doc.delete" => {
                    assert!(timeout > Duration::from_secs(37));
                    let name = params["name"].as_str().unwrap();
                    if name == raced {
                        docs.insert(name.to_owned(), json!({"value":{"state":"pending"}, "version":4}));
                        return Err(rpc_error("conflict"));
                    }
                    assert_eq!(name, retired);
                    assert_eq!(docs[name]["version"], params["version"]);
                    delete_attempts += 1;
                    if delete_attempts == 1 { return Err(rpc_error("unavailable")); }
                    docs.remove(name);
                    Ok(json!({"removed":name}))
                }
                _ => panic!("unexpected call: {method}"),
            }
        }, || retries += 1).unwrap();
        assert_eq!(delete_attempts, 2);
        assert_eq!(retries, 1);
        assert!(!docs.contains_key(&retired));
        assert_eq!(docs[&live]["value"]["state"], "done");
        assert_eq!(docs[&raced]["value"]["state"], "pending");
        assert!(docs.contains_key("hr.other"));

        sweep_receipts(&json!(["doc.get", "doc.set"]), None, |_, _, _| panic!("old core"),
            || panic!("old core")).unwrap();
    }
    #[test]
    fn durable_receipt_checks_the_calling_identity() {
        let mut request = request();
        request["state"] = json!("accepted");
        let claim = Claim { id: "request-1".into(), wire: request["wire"].clone(), accepted: request };
        let receipt = json!({"version":1,"id":"request-1","pid":7,"session":"s1","state":"pending"});
        assert!(valid_receipt(&receipt, &claim));
        for (key, invalid) in [("id", json!("other")), ("pid", json!(8)), ("session", json!("other")), ("state", json!("done"))] {
            let mut value = receipt.clone();
            value[key] = invalid;
            assert!(!valid_receipt(&value, &claim));
        }
    }
    #[test]
    fn a_bad_receipt_does_not_strand_other_requests() {
        let route = new_route();
        let mut value = document(&route);
        value["requests"]["request-2"] = request();
        let (claims, _) = claim_document(&mut value, &route, &record(), 1000).unwrap();
        let claims = validate_claims(&mut value, claims, |claim| {
            anyhow::ensure!(claim.id != "request-1", "fixture failure");
            Ok(())
        });
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].id, "request-2");
        assert_eq!(value["requests"]["request-1"]["state"], "done");
        assert_eq!(value["requests"]["request-1"]["result"]["code"], "HERDR_RECEIPT_REFUSED");
        assert_eq!(value["requests"]["request-1"]["result"]["effect"], "not-applied");
        assert_eq!(value["requests"]["request-2"]["state"], "accepted");
    }
    #[test]
    fn a_receipt_refusal_reaches_the_mailbox_even_when_the_receipt_cannot_be_written() {
        for receipt in [Value::Null, json!({"version":1,"id":"someone-else","pid":7,"session":"s1","state":"pending"})] {
            let mut accepted = request();
            accepted["state"] = json!("accepted");
            let claim = Claim { id: "request-1".into(), wire: accepted["wire"].clone(), accepted };
            let mut mailbox_completed = false;
            let mut receipt_modified = false;
            let completed = publish_completion(
                || {
                    anyhow::ensure!(valid_receipt(&receipt, &claim), "invalid receipt");
                    receipt_modified = true;
                    Ok(())
                },
                || { mailbox_completed = true; Ok(()) },
                false,
            );
            assert!(completed.is_ok());
            assert!(mailbox_completed);
            assert!(!receipt_modified);
        }
    }
    #[test]
    fn dispatched_results_require_a_durable_receipt_before_mailbox_completion() {
        let mut mailbox_completed = false;
        let completed = publish_completion(
            || anyhow::bail!("receipt unavailable"),
            || { mailbox_completed = true; Ok(()) },
            true,
        );
        assert!(completed.is_err());
        assert!(!mailbox_completed);
    }
    #[test]
    fn receipt_refusals_still_persist_valid_receipts() {
        let mut receipt_completed = false;
        let mut mailbox_completed = false;
        let completed = publish_completion(
            || { receipt_completed = true; Ok(()) },
            || { mailbox_completed = true; Ok(()) },
            false,
        );
        assert!(completed.is_ok());
        assert!(receipt_completed && mailbox_completed);
    }
    #[test]
    fn a_burst_larger_than_fifty_is_claimed_in_submission_order() {
        let route = new_route();
        let mut value = json!({"version":1,"epoch":route["epoch"],"requests":{}});
        for n in 0..54 {
            let id = format!("request-{}", 54 - n);
            value["requests"][id] = request();
            value["requests"][format!("request-{}", 54 - n)]["sequence"] = json!(n + 1);
            value["requests"][format!("request-{}", 54 - n)]["wire"] = json!({"do":"agent.remove","args":{"terminal":format!("t{n}")}});
        }
        let record = record();
        for n in 0..54 {
            let (claims, changed) = super::claim_document(&mut value, &route, &record, 1000, 1).unwrap();
            assert!(changed);
            assert_eq!(claims.len(), 1);
            assert_eq!(claims[0].wire["args"]["terminal"], format!("t{n}"));
        }
        assert!(!super::claim_document(&mut value, &route, &record, 1000, 1).unwrap().1);
    }
    #[test]
    fn mailbox_document_has_a_byte_limit() {
        let route = new_route();
        let mut value = document(&route);
        value["requests"]["request-1"]["wire"]["args"]["text"] = json!("x".repeat(LIMIT));
        assert!(!valid_document(&value, &route));
    }
    #[test]
    fn routes_do_not_take_over_another_app_and_triggers_are_once_only() {
        let route = new_route();
        let mut state = State::default();
        let mut record = record();
        let mut foreign = route.clone();
        foreign["app"] = json!("other");
        record["labels"]["herdr.app"] = json!(foreign.to_string());
        assert!(state.plan("t1", &record).is_none());
        record["labels"]["herdr.app"] = json!(route.to_string());
        record["labels"]["herdr.app.request"] = json!("one");
        assert!(matches!(state.plan("t1", &record), Some(Work::Request(_))));
        assert!(state.plan("t1", &record).is_none());
        record["labels"]["herdr.app.request"] = json!("two");
        assert!(state.plan("t1", &record).is_none());
        for source in ["t2", "t3", "remote/t1"] {
            assert!(matches!(state.plan(source, &record), Some(Work::Request(_))));
        }
        state.drained("t1", false);
        assert!(matches!(state.plan("t1", &record), Some(Work::Request(_))));
        state.drained("t1", true);
        assert!(matches!(state.plan("t1", &record), Some(Work::Request(_))));
        state.drained("t1", false);
        assert!(state.plan("t1", &record).is_none());
        let mut stale = route.clone();
        stale["epoch"] = json!("old");
        record["labels"]["herdr.app"] = json!(stale.to_string());
        match state.plan("t1", &record) {
            Some(Work::Route(new)) => {
                assert_eq!(new["mailbox"], route["mailbox"]);
                assert_eq!(new["epoch"], route["epoch"]);
            }
            _ => panic!("own route must refresh"),
        }
    }
}
