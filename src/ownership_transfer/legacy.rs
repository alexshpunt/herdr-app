//! The existing Pi tame/release and Teleport writes join the same App gate.
use super::*;

struct Refusal {
    kind: &'static str,
    message: String,
}

impl Refusal {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            kind: "invalid_params",
            message: message.into(),
        }
    }
    fn conflict() -> Self {
        Self {
            kind: "conflict",
            message: "Ownership changed".into(),
        }
    }
    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            kind: "unavailable",
            message: message.into(),
        }
    }
}

fn root_key(params: &Value) -> Result<DocKey, Refusal> {
    let name = params["name"]
        .as_str()
        .ok_or_else(|| Refusal::invalid("Missing ownership document name"))?;
    let machine = params["on"].as_str().unwrap_or_default();
    if name.len() != 31
        || !name.starts_with("ho.")
        || !name[3..]
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || (!machine.is_empty() && relations::address(&format!("{machine}/t0")).is_err())
    {
        return Err(Refusal::invalid("Invalid ownership key"));
    }
    Ok(DocKey {
        machine: machine.to_owned(),
        name: name.to_owned(),
    })
}

fn parse_owner(value: &Value) -> Result<Option<Identity>, Refusal> {
    let owner = serde_json::from_value::<Option<Identity>>(value.clone())
        .map_err(|_| Refusal::invalid("Invalid helper owner"))?;
    if let Some(owner) = &owner {
        validate_identity(owner).map_err(Refusal::invalid)?;
    }
    Ok(owner)
}

fn locate_target(
    core: &Core,
    key: &DocKey,
    params: &Value,
    before: &Value,
    next: &Value,
) -> Result<String, Refusal> {
    if let Some(terminal) = before["active"]
        .as_str()
        .or(params["ownershipTarget"].as_str())
        .or(next["active"].as_str())
    {
        relations::address(terminal).map_err(Refusal::invalid)?;
        return Ok(terminal.to_owned());
    }
    // Older managed extensions sent only the hashed name. Bind it to the only
    // fresh terminal with that session and root instead of trusting an opaque
    // doc.set or guessing a bare ID on a peer.
    let listing = core
        .call_timeout("terminal.list", json!({}), Duration::from_secs(5))
        .map_err(|e| Refusal::unavailable(e.to_string()))?;
    let mut matching = listing["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| {
            let terminal = record["address"].as_str()?;
            let label = agents::pi_label(record)?;
            if label["session"] != next["targetSession"] {
                return None;
            }
            let root = relations::root(terminal, record).ok()?;
            (DocKey::from_root(&root).ok()? == *key).then_some(terminal)
        });
    let terminal = matching.next().ok_or_else(|| {
        Refusal::invalid("The ownership document has no matching active Pi session")
    })?;
    if matching.next().is_some() {
        return Err(Refusal::invalid(
            "The ownership document has ambiguous active terminals",
        ));
    }
    Ok(terminal.to_owned())
}

/// The recorded owner is provably gone: its terminal no longer exists or finished, or its Pi session exited.
/// Anything that cannot be read, a sleeping owner and a replaced session count as alive.
fn owner_gone(core: &Core, owner: &Identity) -> bool {
    match get_record_raw(core, &owner.terminal) {
        Err(error) => hc::error_kind(&error) == Some("not_found"),
        Ok(record) => {
            record["state"] == "finished"
                || (agents::pi_label(&record)
                    .is_some_and(|label| label["session"] == owner.session)
                    && crate::descendants::record_gone(&record))
        }
    }
}

fn write_locked(
    core: &Core,
    caller: &Identity,
    claim_id: &str,
    params: Value,
    deadline: u64,
) -> Result<Value, Refusal> {
    if reconcile(core).map_err(Refusal::unavailable)?.is_some() {
        return Err(Refusal::unavailable(
            "Another ownership change still needs confirmation",
        ));
    }
    validate_identity(caller).map_err(Refusal::invalid)?;
    let key = root_key(&params)?;
    let current = get_doc(core, &key).map_err(Refusal::unavailable)?;
    let base = params["version"]
        .as_u64()
        .ok_or_else(|| Refusal::invalid("Invalid CAS revision"))?;
    if current["version"] != base {
        return Err(Refusal::conflict());
    }
    let mut next = params["value"].clone();
    if !matches!(next["version"].as_u64(), Some(1 | 2)) {
        return Err(Refusal::invalid("Ownership needs a v1 or v2 value"));
    }
    relations::validate_document(&json!({"version":1,"value":next})).map_err(Refusal::invalid)?;
    let session = next["targetSession"]
        .as_str()
        .expect("validated ownership document");
    let stored = &current["value"];
    if stored["version"] == 2 && next["version"] != 2 {
        return Err(Refusal::invalid(
            "Cannot replace the active helper route with v1",
        ));
    }
    let active = locate_target(core, &key, &params, stored, &next)?;
    let target = Identity {
        terminal: active.clone(),
        session: session.to_owned(),
    };
    let edge = read_edge(core, &active).map_err(Refusal::unavailable)?;
    if edge.key != key || edge.doc != current {
        return Err(Refusal::conflict());
    }
    pi_identity(&edge.record, &target).map_err(Refusal::invalid)?;

    let proposed = parse_owner(&next["owner"])?;
    let edge_change = proposed != edge.owner;
    let v2 = next["version"] == 2;
    let route_change = v2
        && (stored["version"] != 2
            || ["active", "pending", "arrival"]
                .iter()
                .any(|field| stored[*field] != next[*field]));
    if edge_change {
        if route_change || !stored["pending"].is_null() {
            return Err(Refusal::invalid(
                "Cannot claim or release an agent with an unsettled route",
            ));
        }
        match (&edge.owner, proposed.as_ref()) {
            (None, Some(owner)) if owner == caller => {
                check_graph(core, &target, owner).map_err(Refusal::invalid)?
            }
            (Some(owner), None) if owner == caller => {}
            // An owner that is gone cannot release its agents or answer for them: another agent may
            // take them over, or free them, under the same revision check.
            (Some(owner), Some(proposed)) if proposed == caller && owner_gone(core, owner) => {
                check_graph(core, &target, proposed).map_err(Refusal::invalid)?
            }
            (Some(owner), None) if owner_gone(core, owner) => {}
            _ => {
                return Err(Refusal::invalid(
                    "An owner must release its agent before another agent claims it",
                ));
            }
        }
    } else if route_change {
        let arrival = next["active"].as_str().expect("validated v2 document");
        if caller.session != target.session || caller.terminal != arrival {
            return Err(Refusal::invalid(
                "Only the acting Pi can move its own helper route",
            ));
        }
        let arriving = get_record(core, arrival).map_err(Refusal::unavailable)?;
        pi_identity(&arriving, caller).map_err(Refusal::invalid)?;
        let arriving_root = relations::root(arrival, &arriving).map_err(Refusal::invalid)?;
        if arrival != active {
            // Validate the staged target's exact route against the proposed
            // binding. The managed client has checked the private token.
            if arriving_root != edge.root
                || stored["pending"].is_null()
                || !next["pending"].is_null()
                || stored["pending"]["operationId"] != next["arrival"]["operationId"]
                || stored["pending"]["tokenHash"] != next["arrival"]["tokenHash"]
                || relations::resolve(arrival, &arriving, &json!({"version":1,"value":next}))
                    .is_err()
            {
                return Err(Refusal::invalid(
                    "The helper handoff did not match its staged terminal",
                ));
            }
        }
        if stored["version"] != 2 {
            next["launchRelation"] = json!(
                relations::launch_relation(&active, &edge.record, &current)
                    .map_err(Refusal::invalid)?
            );
        }
    }
    if v2 {
        let revision = edge
            .revision()
            .checked_add(u64::from(edge_change))
            .ok_or_else(|| Refusal::invalid("Ownership revision exhausted"))?;
        if next["ownerRevision"] != revision {
            return Err(Refusal::conflict());
        }
    }
    if stored["version"] == 2 {
        if let Some(provenance) = stored.get("launchRelation") {
            next["launchRelation"] = provenance.clone();
        } else if let Some(fields) = next.as_object_mut() {
            fields.remove("launchRelation");
        }
    }
    if stored.get(INTENTS).is_some() {
        next[INTENTS] = json!(delivery::unresolved(core, &edge).map_err(Refusal::unavailable)?);
    } else if let Some(fields) = next.as_object_mut() {
        fields.remove(INTENTS);
    }
    let again = get_record(core, &active).map_err(Refusal::unavailable)?;
    if relations::observation(&again) != relations::observation(&edge.record) {
        return Err(Refusal::conflict());
    }
    if agents::now_ms().saturating_add(WRITE_TIMEOUT.as_millis() as u64) > deadline {
        return Err(Refusal::unavailable(
            "The App ownership request expired before commit",
        ));
    }
    let marker = format!(
        "request:{}",
        fingerprint(&[&caller.terminal, &caller.session, claim_id])
    );
    match commit(core, key, base, marker, next) {
        Ok(value) => Ok(value),
        Err(WriteFailure::Conflict) => Err(Refusal::conflict()),
        Err(WriteFailure::Refused(message)) => Err(Refusal::unavailable(message)),
        Err(WriteFailure::Unknown) => Err(Refusal::unavailable(
            "Ownership may have changed; inspect it before retrying",
        )),
    }
}

pub(crate) fn ownership_write(
    core: &Core,
    address: &str,
    session: &str,
    claim_id: &str,
    params: Value,
    deadline: u64,
) -> Value {
    let caller = Identity {
        terminal: address.to_owned(),
        session: session.to_owned(),
    };
    let result = GATE
        .lock()
        .map_err(|_| Refusal::unavailable("Ownership coordinator unavailable"))
        .and_then(|_gate| write_locked(core, &caller, claim_id, params, deadline));
    match result {
        Ok(value) => json!({"value":value}),
        Err(error) => json!({"failure":{"kind":error.kind,"message":error.message}}),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> Identity {
        Identity {
            terminal: "t1".into(),
            session: "alice".into(),
        }
    }
    /// The App's view of `t1` as the core answers `terminal.get`; `None` is a vanished terminal.
    fn gone_with(record: Option<Value>) -> bool {
        let core = crate::hc::test_rpc(move |_| match &record {
            Some(record) => Ok(record.clone()),
            None => Err(json!({"message":"no such terminal","data":{"kind":"not_found"}})),
        });
        owner_gone(&core, &owner())
    }
    fn record(state: &str, pid: u64, foreground: u64, session: &str) -> Value {
        json!({
            "address":"t1","state":state,"pid":pid,"foreground":{"pid":foreground},
            "labels":{"herdr.pi":json!({"version":1,"pid":7,"session":session}).to_string()},
        })
    }

    #[test]
    fn an_owner_that_vanished_finished_or_lost_its_pi_is_gone() {
        assert!(gone_with(None));
        assert!(gone_with(Some(record("finished", 0, 0, "alice"))));
        // The Pi exited and the terminal runs the shell it was started from.
        assert!(gone_with(Some(record("live", 3, 3, "alice"))));
    }

    #[test]
    fn a_running_sleeping_or_replaced_owner_is_alive() {
        assert!(!gone_with(Some(record("live", 7, 7, "alice"))));
        assert!(!gone_with(Some(record("asleep", 0, 0, "alice"))));
        assert!(!gone_with(Some(record("waking", 0, 0, "alice"))));
        assert!(!gone_with(Some(record("live", 3, 3, "replacement"))));
    }

    #[test]
    fn an_owner_that_cannot_be_read_is_alive() {
        let core = crate::hc::test_rpc(|_| {
            Err(json!({"message":"the core pipe cannot be accessed","data":{"kind":"unavailable"}}))
        });
        assert!(!owner_gone(&core, &owner()));
    }
}
