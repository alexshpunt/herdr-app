//! The owner tree below an agent, for `agent.descendants`.
//!
//! Ownership is stored per child (see `helper_relations`), so a parent's children exist only as the set
//! of agents whose owner is that parent. This resolves the owner of every candidate terminal in bulk and
//! walks the edges. Nothing here changes ownership.
use crate::helper_relations as relations;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

/// A terminal worth resolving: a Pi, or anything launched with an owner. A tamed agent carries no launch
/// label, so every Pi counts.
pub fn candidate(record: &Value) -> bool {
    crate::agents::pi_label(record).is_some()
        || record
            .pointer("/labels/herdr.helper-owner")
            .is_some_and(|label| !label.is_null())
}

struct Edge {
    owner: String,
    session: Option<String>,
    kind: Option<String>,
}

/// The same terminal under any spelling: a bare id matches that id on any machine, a qualified one only its machine.
fn same(a: &str, b: &str) -> bool {
    fn split(address: &str) -> (Option<&str>, &str) {
        address
            .split_once('/')
            .map_or((None, address), |(m, id)| (Some(m), id))
    }
    let ((ma, ia), (mb, ib)) = (split(a), split(b));
    ia == ib && (ma == mb || ma.is_none() || mb.is_none())
}

fn key_of(live: &HashMap<String, Value>, address: &str) -> Option<String> {
    if live.contains_key(address) {
        return Some(address.to_owned());
    }
    let mut matches = live.keys().filter(|key| same(key, address));
    let first = matches.next()?;
    matches.next().is_none().then(|| first.clone())
}

/// What the resolved relation says about the owner, else what the launch labels say.
fn edge(record: &Value, relation: Option<&Value>) -> Option<Edge> {
    if let Some(relation) = relation
        && let Some(owner) = relation["owner"].as_str()
    {
        return Some(Edge {
            owner: owner.to_owned(),
            session: relation["ownerSession"].as_str().map(str::to_owned),
            kind: relation["kind"].as_str().map(str::to_owned),
        });
    }
    // An explicit release is final; only an unresolved read falls back to the launch label.
    if relation.is_some_and(|relation| {
        relation.get("owner").is_some()
            && relation["pending"] != true
            && relation.get("error").is_none()
    }) {
        return None;
    }
    let owner = relations::label(record, "herdr.helper-owner")
        .ok()
        .flatten()?;
    Some(Edge {
        owner: owner["terminal"].as_str()?.to_owned(),
        session: owner["session"].as_str().map(str::to_owned),
        kind: record["labels"]["herdr.relation"]
            .as_str()
            .map(str::to_owned),
    })
}

/// A live terminal whose Pi exited; a finished one is gone as well. An asleep or waking one is alive.
pub fn record_gone(record: &Value) -> bool {
    record["state"] == "finished"
        || (record["state"] == "live" && crate::agents::summary("", record, None)["exited"] == true)
}

/// The owner is gone: its terminal vanished, finished, or its Pi exited. An asleep owner is alive.
fn gone(live: &HashMap<String, Value>, owner: &str) -> bool {
    live.get(owner).is_none_or(record_gone)
}

fn state(record: &Value) -> &'static str {
    match record["state"].as_str() {
        Some("finished") => "finished",
        Some("asleep") => "asleep",
        Some("waking") => "waking",
        _ => "live",
    }
}

fn node(address: &str, record: &Value) -> Value {
    let summary = crate::agents::summary(address, record, None);
    let pi = crate::agents::pi_label(record);
    json!({
        "terminal": address,
        "name": record["name"].as_str().filter(|name| !name.is_empty()),
        "state": state(record),
        "status": summary["status"].as_str(),
        "exited": summary["exited"] == true,
        "pid": pi.as_ref().map(|pi| pi["pid"].clone()),
        "session": pi.as_ref().map(|pi| pi["session"].clone()),
    })
}

fn child(address: &str, record: &Value, edge: &Edge, depth: Option<usize>, orphan: bool) -> Value {
    let mut value = node(address, record);
    value["parent"] = json!(edge.owner);
    value["depth"] = json!(depth);
    value["relation"] = json!(match edge.kind.as_deref() {
        Some(kind @ ("subagent" | "replica" | "tamed")) => kind,
        _ => "unclassified",
    });
    value["orphan"] = json!(orphan);
    value
}

/// `{target, descendants}` for `terminal`, or `{descendants}` with every owned agent when there is none.
pub fn build(
    live: &HashMap<String, Value>,
    resolved: &Value,
    terminal: Option<&str>,
) -> Result<Value, String> {
    let mut edges: HashMap<String, Edge> = HashMap::new();
    for (address, record) in live {
        if !candidate(record) {
            continue;
        }
        let Some(mut found) = edge(record, resolved.get(address)) else {
            continue;
        };
        found.owner = key_of(live, &found.owner).unwrap_or(found.owner);
        if found.owner != *address {
            edges.insert(address.clone(), found);
        }
    }
    let Some(terminal) = terminal else {
        let mut all: Vec<Value> = edges
            .iter()
            .filter_map(|(address, edge)| {
                let orphan = gone(live, &edge.owner);
                Some(child(address, live.get(address)?, edge, None, orphan))
            })
            .collect();
        all.sort_by(|a, b| a["terminal"].as_str().cmp(&b["terminal"].as_str()));
        return Ok(json!({"descendants": all}));
    };
    let (root, target) = match key_of(live, terminal) {
        Some(root) => {
            let mut target = node(&root, &live[&root]);
            target["owner"] = match edges.get(&root) {
                Some(edge) => json!({"terminal": edge.owner, "session": edge.session}),
                None => Value::Null,
            };
            target["orphan"] = json!(edges.get(&root).is_some_and(|edge| gone(live, &edge.owner)));
            (root, target)
        }
        None => {
            // A terminal that vanished with its Pi still owns, on record, the agents it started.
            let root = edges
                .values()
                .map(|edge| edge.owner.as_str())
                .find(|owner| same(owner, terminal))
                .map(str::to_owned)
                .ok_or_else(|| format!("Cannot inspect {terminal}: terminal not found"))?;
            let target = json!({
                "terminal": root, "name": null, "state": "finished", "status": null,
                "exited": true, "pid": null, "session": null, "owner": null, "orphan": false,
            });
            (root, target)
        }
    };
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for (address, edge) in &edges {
        children
            .entry(edge.owner.as_str())
            .or_default()
            .push(address);
    }
    for list in children.values_mut() {
        list.sort_unstable();
    }
    let mut descendants = Vec::new();
    let mut seen: HashSet<&str> = HashSet::from([root.as_str()]);
    let mut queue: VecDeque<(&str, usize)> = VecDeque::from([(root.as_str(), 0)]);
    while let Some((owner, depth)) = queue.pop_front() {
        for &address in children.get(owner).into_iter().flatten() {
            if !seen.insert(address) {
                continue;
            }
            let edge = &edges[address];
            descendants.push(child(
                address,
                &live[address],
                edge,
                Some(depth + 1),
                gone(live, &edge.owner),
            ));
            queue.push_back((address, depth + 1));
        }
    }
    Ok(json!({"target": target, "descendants": descendants}))
}

/// Resolve every candidate's owner on `core`, then build the tree. Runs off the UI thread.
pub fn compute(
    core: &crate::hc::Core,
    live: &HashMap<String, Value>,
    terminal: Option<&str>,
) -> Result<Value, String> {
    let candidates: Vec<String> = live
        .iter()
        .filter(|(_, record)| candidate(record))
        .map(|(address, _)| address.clone())
        .collect();
    let resolved = relations::Cache::default().read(core, &candidates, &HashMap::new());
    build(live, &resolved, terminal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pi(pid: u64, session: &str) -> String {
        json!({"version":1,"pid":pid,"session":session}).to_string()
    }
    /// A live Pi terminal, optionally launched with an owner.
    fn live(pid: u64, owner: Option<&str>) -> Value {
        let mut record = json!({"state":"live","pid":pid,"name":format!("n{pid}"),"status":"idle","labels":{"herdr.pi":pi(pid, &format!("s{pid}"))}});
        if let Some(owner) = owner {
            record["labels"]["herdr.helper-owner"] =
                json!(json!({"terminal":owner,"session":format!("s{}", &owner[1..])}).to_string());
            record["labels"]["herdr.relation"] = json!("replica");
        }
        record
    }
    fn terminals(records: Vec<(&str, Value)>) -> HashMap<String, Value> {
        records
            .into_iter()
            .map(|(address, record)| (address.to_owned(), record))
            .collect()
    }
    fn relation(owner: &str, kind: &str) -> Value {
        json!({"owner":owner,"ownerSession":format!("s{}", &owner[1..]),"kind":kind})
    }
    /// t1 owns t2 and t3 (tamed); t4 sits under t2; t5 is nobody's.
    fn tree() -> (HashMap<String, Value>, Value) {
        let live = terminals(vec![
            ("t1", live(1, None)),
            ("t2", live(2, Some("t1"))),
            ("t3", live(3, None)),
            ("t4", live(4, Some("t2"))),
            ("t5", live(5, None)),
        ]);
        let resolved = json!({
            "t1": {"owner":null,"ownerSession":null,"kind":null},
            "t2": relation("t1", "replica"),
            "t3": relation("t1", "tamed"),
            "t4": relation("t2", "subagent"),
            "t5": {"owner":null,"ownerSession":null,"kind":null},
        });
        (live, resolved)
    }
    fn terminal_list(value: &Value) -> Vec<String> {
        value["descendants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["terminal"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn lists_every_depth_with_depth_relation_and_identity() {
        let (live, resolved) = tree();
        let reply = build(&live, &resolved, Some("t1")).unwrap();
        assert_eq!(terminal_list(&reply), ["t2", "t3", "t4"]);
        let by = |terminal: &str| {
            reply["descendants"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["terminal"] == terminal)
                .unwrap()
                .clone()
        };
        assert_eq!(
            (by("t2")["depth"].clone(), by("t4")["depth"].clone()),
            (json!(1), json!(2))
        );
        assert_eq!(by("t4")["parent"], "t2");
        assert_eq!(by("t3")["relation"], "tamed");
        assert_eq!(by("t4")["relation"], "subagent");
        assert_eq!(
            (by("t2")["pid"].clone(), by("t2")["session"].clone()),
            (json!(2), json!("s2"))
        );
        assert_eq!(by("t2")["orphan"], false);
        assert_eq!(reply["target"]["owner"], Value::Null);
        assert_eq!(reply["target"]["orphan"], false);
    }

    #[test]
    fn an_agent_nobody_owns_is_no_descendant() {
        let (live, resolved) = tree();
        assert!(
            !terminal_list(&build(&live, &resolved, Some("t1")).unwrap())
                .contains(&"t5".to_owned())
        );
        assert_eq!(
            build(&live, &resolved, Some("t5")).unwrap()["descendants"],
            json!([])
        );
    }

    #[test]
    fn a_subtree_starts_below_its_target() {
        let (live, resolved) = tree();
        let reply = build(&live, &resolved, Some("t2")).unwrap();
        assert_eq!(terminal_list(&reply), ["t4"]);
        assert_eq!(reply["descendants"][0]["depth"], 1);
        assert_eq!(
            reply["target"]["owner"],
            json!({"terminal":"t1","session":"s1"})
        );
    }

    #[test]
    fn an_owner_that_finished_or_vanished_leaves_orphans() {
        let (mut live, resolved) = tree();
        live.get_mut("t2").unwrap()["state"] = json!("finished");
        let reply = build(&live, &resolved, Some("t2")).unwrap();
        assert_eq!(reply["descendants"][0]["orphan"], true);
        assert_eq!(reply["target"]["orphan"], false);
        live.remove("t1");
        let reply = build(&live, &resolved, Some("t2")).unwrap();
        assert_eq!(reply["target"]["orphan"], true);
        // A node reached through a finished owner is still listed, so its own children are found.
        assert_eq!(
            terminal_list(&build(&live, &resolved, None).unwrap()),
            ["t2", "t3", "t4"]
        );
    }

    #[test]
    fn an_owner_whose_pi_exited_leaves_orphans_but_a_sleeping_owner_does_not() {
        let (mut live, resolved) = tree();
        // The Pi died and the terminal now runs a shell.
        live.get_mut("t2").unwrap()["pid"] = json!(999);
        live.get_mut("t2").unwrap()["foreground"] = json!({"pid":999});
        live.get_mut("t2").unwrap()["status"] = Value::Null;
        assert_eq!(
            build(&live, &resolved, Some("t2")).unwrap()["descendants"][0]["orphan"],
            true
        );
        let (mut live, resolved) = tree();
        live.get_mut("t2").unwrap()["state"] = json!("asleep");
        assert_eq!(
            build(&live, &resolved, Some("t2")).unwrap()["descendants"][0]["orphan"],
            false
        );
    }

    #[test]
    fn a_session_change_of_a_live_owner_is_no_orphan() {
        let (mut live, resolved) = tree();
        live.get_mut("t2").unwrap()["labels"]["herdr.pi"] = json!(pi(2, "replaced"));
        assert_eq!(
            build(&live, &resolved, Some("t2")).unwrap()["descendants"][0]["orphan"],
            false
        );
    }

    #[test]
    fn an_unresolved_read_falls_back_to_the_launch_label_but_a_release_stays_released() {
        let (live, mut resolved) = tree();
        resolved["t2"] = json!({"pending":true});
        resolved["t4"] = json!({"error":"ownership read deadline exceeded"});
        assert_eq!(
            terminal_list(&build(&live, &resolved, Some("t1")).unwrap()),
            ["t2", "t3", "t4"]
        );
        resolved["t2"] = json!({"owner":null,"ownerSession":null,"kind":null});
        assert_eq!(
            terminal_list(&build(&live, &resolved, Some("t1")).unwrap()),
            ["t3"]
        );
    }

    #[test]
    fn a_bare_owner_address_finds_its_machine_qualified_terminal() {
        let live = terminals(vec![("m/t1", live(1, None)), ("m/t2", live(2, Some("t1")))]);
        let resolved = json!({"m/t2": relation("t1", "replica")});
        let reply = build(&live, &resolved, Some("t1")).unwrap();
        assert_eq!(reply["target"]["terminal"], "m/t1");
        assert_eq!(reply["descendants"][0]["parent"], "m/t1");
    }

    #[test]
    fn a_terminal_that_vanished_still_lists_the_agents_it_owned() {
        let (mut live, resolved) = tree();
        live.remove("t2");
        let reply = build(&live, &resolved, Some("t2")).unwrap();
        assert_eq!(terminal_list(&reply), ["t4"]);
        assert_eq!(reply["descendants"][0]["orphan"], true);
        assert_eq!(reply["descendants"][0]["depth"], 1);
        let target = &reply["target"];
        assert_eq!(target["terminal"], "t2");
        assert_eq!(target["state"], "finished");
        assert_eq!((target["pid"].clone(), target["session"].clone()), (Value::Null, Value::Null));
        // Nobody recorded as owned by it: a mistyped address stays an error.
        assert!(build(&live, &resolved, Some("t99")).is_err());
    }

    #[test]
    fn a_cycle_is_walked_once() {
        let (live, mut resolved) = tree();
        resolved["t1"] = relation("t4", "replica");
        let reply = build(&live, &resolved, Some("t1")).unwrap();
        assert_eq!(terminal_list(&reply), ["t2", "t3", "t4"]);
    }

    #[test]
    fn without_a_terminal_every_owned_agent_is_listed_flat() {
        let (live, resolved) = tree();
        let reply = build(&live, &resolved, None).unwrap();
        assert_eq!(terminal_list(&reply), ["t2", "t3", "t4"]);
        assert_eq!(reply["descendants"][0]["depth"], Value::Null);
        assert!(reply.get("target").is_none());
    }

    #[test]
    fn an_unknown_terminal_is_refused() {
        let (live, resolved) = tree();
        assert!(
            build(&live, &resolved, Some("t99"))
                .unwrap_err()
                .starts_with("Cannot inspect ")
        );
    }
}
