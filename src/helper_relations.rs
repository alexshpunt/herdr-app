//! Read helper ownership without confusing immutable launch labels with later claims.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const HISTORY: &str = "helper-history";

/// A durable index of captured relations. Ownership documents remain authoritative.
pub fn capture(core: &crate::hc::Core, entry: Value) -> Result<(), String> {
    let terminal = entry
        .get("terminal")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("missing history terminal")?
        .to_owned();
    let (on, id) = address(&terminal)?;
    let mut entry = entry;
    entry["terminal"] = json!(id);
    for _ in 0..16 {
        let current = core
            .call("doc.get", json!({"name":HISTORY,"on":on}))
            .map_err(|e| e.to_string())?;
        let version = current["version"]
            .as_u64()
            .ok_or("invalid history revision")?;
        let mut value = current["value"].clone();
        update_history(&mut value, id, &entry)?;
        match core.call(
            "doc.set",
            json!({"name":HISTORY,"on":on,"version":version,"value":value}),
        ) {
            Ok(_) => return Ok(()),
            Err(e) if crate::hc::error_kind(&e) == Some("conflict") => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("history changed concurrently".into())
}

fn update_history(history: &mut Value, terminal: &str, entry: &Value) -> Result<(), String> {
    if history.is_null() {
        *history = json!({"version":1,"entries":{}});
    }
    if history["version"] != 1 {
        return Err("invalid helper history version".into());
    }
    let entries = history["entries"]
        .as_object_mut()
        .ok_or("invalid helper history entries")?;
    let revision = entry["revision"]
        .as_u64()
        .ok_or("missing history revision")?;
    if entries
        .get(terminal)
        .and_then(|v| v["revision"].as_u64())
        .is_none_or(|old| revision >= old)
    {
        let mut next = entry.clone();
        if let Some(previous) = entries.get(terminal) {
            for key in ["space", "tab", "name"] {
                if next.get(key).is_none() {
                    if let Some(value) = previous.get(key) {
                        next[key] = value.clone();
                    }
                }
            }
        }
        entries.insert(terminal.to_owned(), next);
    }
    Ok(())
}

pub fn history(core: &crate::hc::Core) -> Result<Value, String> {
    let machines = crate::hc::machine_catalog(core)?;
    let mut entries = serde_json::Map::new();
    let mut errors = serde_json::Map::new();
    let mut locations = vec![None];
    locations.extend(
        machines["machines"]
            .as_array()
            .ok_or("invalid machine catalog")?
            .iter()
            .map(|m| m["name"].as_str()),
    );
    for on in locations {
        let result = (|| -> Result<(), String> {
            let doc = core
                .call_timeout(
                    "doc.get",
                    json!({"name":HISTORY,"on":on}),
                    std::time::Duration::from_secs(5),
                )
                .map_err(|e| e.to_string())?;
            let value = &doc["value"];
            if value.is_null() {
                return Ok(());
            }
            if value["version"] != 1 {
                return Err("invalid helper history version".into());
            }
            let stored = value["entries"]
                .as_object()
                .ok_or("invalid helper history entries")?;
            for (id, item) in stored {
                if address(id)?.0.is_some() {
                    return Err("invalid stored terminal".into());
                }
                let terminal = on.map_or_else(|| id.clone(), |name| format!("{name}/{id}"));
                let mut item = item.clone();
                item["terminal"] = json!(terminal);
                entries.insert(terminal, item);
            }
            Ok(())
        })();
        if let Err(error) = result {
            if let Some(name) = on {
                errors.insert(name.to_owned(), json!(error));
            } else {
                return Err(error);
            }
        }
    }
    Ok(json!({"entries":entries,"errors":errors}))
}

fn identity(value: &Value) -> bool {
    ["terminal", "session"].iter().all(|k| {
        value
            .get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    })
}

fn label(record: &Value, key: &str) -> Result<Option<Value>, String> {
    match record.pointer(&format!("/labels/{key}")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => serde_json::from_str(raw)
            .map(Some)
            .map_err(|_| format!("invalid {key} label")),
        _ => Err(format!("invalid {key} label")),
    }
}

fn normalize(record: &Value, doc: &Value) -> Result<Value, String> {
    let version = doc
        .get("version")
        .and_then(Value::as_u64)
        .ok_or("invalid ownership revision")?;
    let stored = doc.get("value").ok_or("missing ownership value")?;
    if version == 0 && !stored.is_null() {
        return Err("invalid empty ownership document".into());
    }
    let pi = label(record, "herdr.pi")?;
    let initial = label(record, "herdr.helper-owner")?;
    if initial.as_ref().is_some_and(|v| !identity(v)) {
        return Err("invalid initial owner".into());
    }
    let state = record
        .get("state")
        .and_then(Value::as_str)
        .ok_or("missing terminal state")?;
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
            if record.get("pid") != pid && record.pointer("/foreground/pid") != pid {
                return Err("target Pi identity is stale".into());
            }
        } else if state != "finished" {
            return Err("target terminal is not available".into());
        }
    }
    let initial = initial.filter(|_| {
        pi.as_ref()
            .and_then(|p| p.get("helperSession"))
            .and_then(Value::as_str)
            .is_none_or(|s| Some(s) == session)
    });
    let (owner, kind) = if stored.is_null() {
        if version != 0 {
            return Err("missing ownership document".into());
        }
        let relation = record
            .pointer("/labels/herdr.relation")
            .and_then(Value::as_str);
        let kind = relation.filter(|s| matches!(*s, "subagent" | "replica"));
        (initial, kind)
    } else {
        if early || stored.get("version").and_then(Value::as_u64) != Some(1) {
            return Err("invalid ownership document".into());
        }
        let target = stored
            .get("targetSession")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or("invalid ownership target")?;
        let owner = stored.get("owner").ok_or("missing ownership owner")?;
        if !owner.is_null() && !identity(owner) {
            return Err("invalid ownership owner".into());
        }
        if Some(target) != session || owner.is_null() {
            (None, None)
        } else {
            (Some(owner.clone()), Some("tamed"))
        }
    };
    Ok(match owner {
        Some(owner) => {
            json!({"owner":owner["terminal"], "ownerSession":owner["session"], "kind":kind})
        }
        None => json!({"owner":null, "ownerSession":null, "kind":null}),
    })
}

fn address(terminal: &str) -> Result<(Option<&str>, &str), String> {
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

pub fn ownership_document(terminal: &str) -> Result<(Option<&str>, String), String> {
    let (on, id) = address(terminal)?;
    let digest = format!("{:x}", Sha256::digest(id.as_bytes()));
    Ok((on, format!("ho.{}", &digest[..28])))
}

/// Every result is independent: an inaccessible core is never interpreted as released.
pub fn read(core: &crate::hc::Core, terminals: &[String]) -> Value {
    let mut out = serde_json::Map::new();
    for terminal in terminals {
        let result = (|| -> Result<Value, String> {
            let (on, id) = address(terminal)?;
            let name = format!("ho.{:x}", Sha256::digest(id.as_bytes()));
            let name = &name[..31];
            let record = core
                .call_timeout(
                    "terminal.get",
                    json!({"terminal":terminal}),
                    std::time::Duration::from_secs(5),
                )
                .map_err(|e| e.to_string())?;
            let doc = core
                .call_timeout(
                    "doc.get",
                    json!({"name":name,"on":on}),
                    std::time::Duration::from_secs(5),
                )
                .map_err(|e| e.to_string())?;
            let after = core
                .call_timeout(
                    "terminal.get",
                    json!({"terminal":terminal}),
                    std::time::Duration::from_secs(5),
                )
                .map_err(|e| e.to_string())?;
            if record.get("state") != after.get("state")
                || record.get("pid") != after.get("pid")
                || record.get("foreground") != after.get("foreground")
                || record.pointer("/labels/herdr.pi") != after.pointer("/labels/herdr.pi")
                || record.pointer("/labels/herdr.helper-owner")
                    != after.pointer("/labels/herdr.helper-owner")
            {
                return Err("target changed during ownership read".into());
            }
            normalize(&after, &doc)
        })();
        out.insert(
            terminal.clone(),
            match result {
                Ok(value) => value,
                Err(error) => json!({"error":error}),
            },
        );
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> Value {
        json!({"state":"live","pid":42,"labels":{"herdr.pi":json!({"version":1,"pid":42,"session":"s1","helperSession":"s1"}).to_string(),"herdr.helper-owner":json!({"terminal":"workstation/t1","session":"owner"}).to_string(),"herdr.relation":"replica"}})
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
    fn history_keeps_newer_release_and_reassignment_when_writes_finish_out_of_order() {
        let mut history = Value::Null;
        let launch = json!({"terminal":"remote/t9","owner":"t1","kind":"replica","requestId":"r1","revision":0});
        let release =
            json!({"terminal":"remote/t9","owner":null,"kind":null,"requestId":"r2","revision":1});
        let reassigned = json!({"terminal":"remote/t9","owner":"t2","kind":"tamed","requestId":"r3","revision":2});
        update_history(&mut history, "remote/t9", &launch).unwrap();
        update_history(&mut history, "remote/t9", &reassigned).unwrap();
        update_history(&mut history, "remote/t9", &release).unwrap();
        assert_eq!(history["entries"]["remote/t9"], reassigned);
        assert!(
            update_history(&mut json!({"version":2,"entries":{}}), "remote/t9", &launch).is_err()
        );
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
