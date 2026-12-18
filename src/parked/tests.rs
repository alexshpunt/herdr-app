use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "linux")]
#[test]
fn private_headless_plan_is_bound_to_the_same_session_and_folder() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let root = crate::test_tmp().join(format!("park-plan-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let folder = root.canonicalize().unwrap();
    let session_file = folder.join("session.jsonl");
    std::fs::write(&session_file, format!("{}\n", json!({"type":"session", "id":"session-a", "cwd":folder}))).unwrap();
    let plan_file = folder.join("plan.json");
    let mut plan = json!({"version":2,"headless":true,"terminal":"t5","sessionId":"session-a", "cwd":folder,
        "sessionFile":session_file, "resumeArgs":["--session",session_file,"--herdr-depth","1"], "env":{"PI_CODING_AGENT_DIR":"/agent"}});
    let write = |plan: &Value| {
        std::fs::write(&plan_file, plan.to_string()).unwrap();
        std::fs::set_permissions(&plan_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    let probe = |session: &str| Command::new("node").args(["-e", HEADLESS_PLAN]).arg(&plan_file)
        .args(["t5", session]).arg(&folder).output().unwrap();
    write(&plan);
    let ok = probe("session-a");
    assert!(ok.status.success());
    let result: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(result["args"], plan["resumeArgs"]);
    assert!(!probe("other-session").status.success());
    std::fs::write(&session_file, format!("{}\n", json!({"type":"session", "id":"session-b", "cwd":folder}))).unwrap();
    assert!(!probe("session-a").status.success());
    std::fs::write(&session_file, format!("{}\n", json!({"type":"session", "id":"session-a", "cwd":folder}))).unwrap();
    plan["terminal"] = json!("t6");
    write(&plan);
    assert!(!probe("session-a").status.success());
    plan["terminal"] = json!("t5");
    plan["resumeArgs"][1] = json!("/other.jsonl");
    write(&plan);
    assert!(!probe("session-a").status.success());
    plan["resumeArgs"][1] = json!(session_file);
    write(&plan);
    std::fs::set_permissions(&plan_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!probe("session-a").status.success());
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn private_visible_plan_is_bound_to_the_installed_runtime_and_session() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    let root = crate::test_tmp().join(format!("park-visible-plan-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let folder = root.canonicalize().unwrap();
    let session_file = folder.join("session.jsonl");
    std::fs::write(&session_file, format!("{}\n", json!({"type":"session", "id":"session-a", "cwd":folder}))).unwrap();
    let profile = folder.join("agent");
    let package = profile.join("pierdr-packages/pi-stereo-view");
    let revision = "a".repeat(40);
    let source = package.join("revisions").join(&revision).join("src");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(package.join("package.json"), json!({"pierdrManaged":{"owner":"pierdr/curated-package-v1","revision":revision}}).to_string()).unwrap();
    std::fs::write(source.join("rpc-switch-contract.json"), json!({"version":1}).to_string()).unwrap();
    let runtime = source.join("rpc-pane-runtime.ts");
    std::fs::write(&runtime, "// runtime").unwrap();
    let other_source = folder.join("other").join("src");
    std::fs::create_dir_all(&other_source).unwrap();
    let other_runtime = other_source.join("rpc-pane-runtime.ts");
    std::fs::write(&other_runtime, "// other runtime").unwrap();
    let plan_file = folder.join("plan.json");
    let mut plan = json!({"version":2,"terminal":"t5","sessionId":"session-a","cwd":folder,
        "sessionFile":session_file,"entry":"/entry.js","env":{"PI_CODING_AGENT_DIR":profile},
        "args":["--session",session_file,"--herdr-depth","1"]});
    let write = |plan: &Value| {
        std::fs::write(&plan_file, plan.to_string()).unwrap();
        std::fs::set_permissions(&plan_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    let probe = |session: &str, recorded: &std::path::Path| Command::new("node").args(["-e", VISIBLE_PLAN])
        .arg(&plan_file).args(["t5", session]).arg(&folder).arg(recorded).output().unwrap();
    write(&plan);
    let ok = probe("session-a", &runtime);
    assert!(ok.status.success());
    let result: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(result["args"], plan["args"]);
    assert_eq!(result["profile"], json!(profile));
    assert!(!probe("session-a", &other_runtime).status.success());
    assert!(!probe("other-session", &runtime).status.success());
    plan["headless"] = json!(true);
    write(&plan);
    assert!(!probe("session-a", &runtime).status.success());
    plan.as_object_mut().unwrap().remove("headless");
    plan.as_object_mut().unwrap().remove("env");
    write(&plan);
    assert!(!probe("session-a", &runtime).status.success());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn agent_dir_flags_follow_pi_rules_and_are_checked_on_restore() {
    let command = |parts: &[&str]| parts.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let args = command(&["node", "pi.js", "--agent-dir", "/old", "--agent-dir", "~/new", "--", "--agent-dir", "/ignored"]);
    assert_eq!(agent_dir_argument(&args).unwrap().map(String::as_str), Some("~/new"));
    assert!(agent_dir_argument(&command(&["node", "--agent-dir"])).is_err());
    assert!(agent_dir_argument(&command(&["node", "--", "--agent-dir", "/ignored"])).unwrap().is_none());

    let (world, id) = parked_world();
    {
        let mut fake = world.state.lock().unwrap();
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&id]["headlessProfile"] = json!("/agent");
        doc["items"][&id]["recover"]["command"].as_array_mut().unwrap().extend([json!("--agent-dir"), json!("/other")]);
    }
    let failure = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap_err();
    assert_eq!(failure.code, "HERDR_PARK_UNAVAILABLE");
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

#[cfg(unix)]
#[test]
fn profile_match_resolves_relative_and_tilde_in_target_environment() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let run = |home: &str, expected: &str, value: &str| {
        let mut child = Command::new("node").args(["-e", MATCH_AGENT_DIR]).current_dir("/tmp")
            .env("HOME", home).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(json!({"expected":expected,"override":value}).to_string().as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["matches"] == true
    };
    assert!(run("/home/first", "/home/first/profile", "~/profile"));
    assert!(!run("/home/second", "/home/first/profile", "~/profile"));
    assert!(run("/home/first", "/tmp/profile", "profile"));
    assert!(!run("/home/first", "/other/profile", "profile"));
}

/// A core that holds documents and terminals in memory and answers the calls the module makes.
#[derive(Default)]
struct Fake {
    docs: BTreeMap<String, (Value, u64)>,
    terminals: BTreeMap<String, Value>,
    /// The next doc.set calls answer `conflict` without applying.
    conflicts: usize,
    /// What the child's Pi answers an inspect with; None: it does not answer.
    snapshot: Option<Value>,
    /// (session file exists, folder exists)
    files: (bool, bool),
    headless_plan: Option<Value>,
    headless_requests: Vec<Value>,
    visible_plan: Option<Value>,
    visible_requests: Vec<Value>,
    core_agent_dir: Option<String>,
    fail_park_commit: bool,
    new_descendant_after_write: Option<Value>,
    close_labels: Vec<Value>,
    machines: Value,
    killed: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

fn conflict() -> Value {
    json!({"message": "conflict", "data": {"kind": "conflict"}})
}

fn b64(value: &Value) -> String {
    base64::engine::general_purpose::STANDARD.encode(value.to_string())
}

fn core(state: &Shared) -> Arc<Core> {
    let state = state.clone();
    crate::hc::test_rpc_with_hello(
        json!({"features":["recovery_record"],"methods":["doc.get","doc.set","doc.list"]}),
        move |rpc| {
            let mut fake = state.lock().unwrap();
            let p = &rpc["params"];
            let name = p["name"].as_str().unwrap_or_default().to_owned();
            match rpc["method"].as_str().unwrap() {
                "doc.get" => {
                    let (value, version) =
                        fake.docs.get(&name).cloned().unwrap_or((Value::Null, 0));
                    Ok(json!({"value": value, "version": version}))
                }
                "doc.set" => {
                    if fake.conflicts > 0 {
                        fake.conflicts -= 1;
                        return Err(conflict());
                    }
                    let current = fake.docs.get(&name).map_or(0, |(_, version)| *version);
                    if p["version"].as_u64() != Some(current) {
                        return Err(conflict());
                    }
                    if is_doc_name(&name) {
                        if fake.fail_park_commit
                            && items(&p["value"]).any(|(_, item)| item["state"] == "parked")
                        {
                            return Err(json!({"message":"bookmark commit unavailable"}));
                        }
                        if items(&p["value"]).any(|(_, item)| item["state"] == "closing")
                            && let Some(descendant) = fake.new_descendant_after_write.take()
                        {
                            fake.terminals
                                .insert(descendant["address"].as_str().unwrap().into(), descendant);
                        }
                    }
                    fake.docs.insert(name, (p["value"].clone(), current + 1));
                    Ok(json!({"version": current + 1}))
                }
                "doc.list" => {
                    let prefix = p["prefix"].as_str().unwrap_or_default();
                    let docs: Vec<Value> = fake
                        .docs
                        .iter()
                        .filter(|(n, _)| n.starts_with(prefix))
                        .map(|(n, (_, v))| json!({"name": n, "version": v}))
                        .collect();
                    Ok(json!({"docs": docs}))
                }
                "terminal.list" => Ok(
                    json!({"terminals":fake.terminals.values().collect::<Vec<_>>(), "machines":fake.machines["machines"]}),
                ),
                "terminal.get" => {
                    let address = p["terminal"].as_str().unwrap();
                    fake.terminals.get(address).cloned().ok_or_else(
                        || json!({"message": "no such terminal", "data": {"kind": "not_found"}}),
                    )
                }
                "terminal.label" => {
                    fake.close_labels.push(p["labels"].clone());
                    Ok(json!({}))
                }
                "terminal.kill" => {
                    let address = p["terminal"].as_str().unwrap().to_owned();
                    fake.killed.push(address.clone());
                    let record = fake.terminals.get_mut(&address).unwrap();
                    record["state"] = json!("finished");
                    record["reason"] = json!("killed");
                    Ok(record.clone())
                }
                "machine.list" => Ok(fake.machines.clone()),
                "machine.exec" => {
                    let argv = p["argv"].as_array().unwrap();
                    let out = if argv[1] == "-e" && argv[2] == HEADLESS_PLAN {
                        fake.headless_requests.push(p.clone());
                        match fake.headless_plan.clone() {
                            Some(plan) => plan,
                            None => return Ok(json!({"code":1,"timed_out":false,"stderr":""})),
                        }
                    } else if argv[1] == "-e" && argv[2] == VISIBLE_PLAN {
                        fake.visible_requests.push(p.clone());
                        match fake.visible_plan.clone() {
                            Some(plan) => plan,
                            None => return Ok(json!({"code":1,"timed_out":false,"stderr":""})),
                        }
                    } else if argv[1] == "-e" && argv[2] == MATCH_AGENT_DIR {
                        let expected = base64::engine::general_purpose::STANDARD.decode(p["input"].as_str().unwrap()).unwrap();
                        let input: Value = serde_json::from_slice(&expected).unwrap();
                        let actual = input["override"].as_str().map(str::to_owned).or_else(|| fake.core_agent_dir.clone()).unwrap_or_else(|| "/home/test/.pi/agent".into());
                        json!({"matches": input["expected"] == actual})
                    } else if argv[1] == "-e" {
                        json!({"file": fake.files.0, "folder": fake.files.1})
                    } else {
                        match fake.snapshot.clone() {
                            Some(snapshot) => json!({"outcome": "inspected", "snapshot": snapshot}),
                            None => {
                                return Ok(json!({"code": 1, "timed_out": false, "stderr": ""}));
                            }
                        }
                    };
                    Ok(json!({"code": 0, "timed_out": false, "stdout": b64(&out)}))
                }
                other => Err(json!({"message": format!("unexpected {other}")})),
            }
        },
    )
}

fn pi(pid: u64, session: &str) -> String {
    json!({"version": 1, "pid": pid, "session": session, "startup": "started", "inspect": 1,
        "socket": "s", "token": "t", "node": "node", "request": "r", "hc": "hc"})
    .to_string()
}

/// t1 is the owner (session owner-s); t5 is its idle replica `worker`; the replica's tab is dedicated.
fn child() -> Value {
    json!({
        "address": "t5", "state": "live", "pid": 7, "foreground": {"pid": 7}, "name": "worker", "hold": false,
        "status": {"state": "idle"},
        "labels": {
            "herdr.pi": pi(7, "child-s"), "herdr.relation": "replica", "herdr.helper-name": "worker",
            "herdr.launch-assignment": "do the work",
            "herdr.helper-owner": json!({"terminal": "t1", "session": "owner-s"}).to_string(),
        },
        "recovery": {
            "command": ["node", "/p/pi.js", "--session", "/s/a.jsonl", "--model", "m/x", "--thinking", "high", "--herdr-depth", "1", "--herdr-workflow-recovery"],
            "folder": "/work", "revision": 3,
            "env": {"PI_CODING_AGENT_DIR": "/agent", "OPENAI_API_KEY": "secret", "PI_TELEMETRY": "0"},
        },
    })
}

fn owner() -> Value {
    json!({"address": "t1", "state": "live", "pid": 3, "foreground": {"pid": 3}, "name": "boss", "labels": {"herdr.pi": pi(3, "owner-s")}})
}

struct World {
    state: Shared,
    core: Arc<Core>,
}

fn world() -> World {
    crate::pi_install::remember_runtime(&json!({"launch": ["node", "/p/pi.js"]}));
    let state: Shared = Arc::new(Mutex::new(Fake {
        files: (true, true),
        core_agent_dir: Some("/agent".into()),
        snapshot: Some(json!({"busy": false, "pending": [], "pendingOmitted": 0, "events": []})),
        machines: json!({"machines": []}),
        ..Default::default()
    }));
    {
        let mut fake = state.lock().unwrap();
        fake.terminals.insert("t5".into(), child());
        fake.terminals.insert("t1".into(), owner());
    }
    World {
        core: core(&state),
        state,
    }
}

impl World {
    fn live(&self) -> HashMap<String, Value> {
        self.state
            .lock()
            .unwrap()
            .terminals
            .iter()
            .map(|(a, r)| (a.clone(), r.clone()))
            .collect()
    }
    fn edit(&self, address: &str, change: impl FnOnce(&mut Value)) {
        change(
            self.state
                .lock()
                .unwrap()
                .terminals
                .get_mut(address)
                .unwrap(),
        );
    }
    fn park_with(
        &self,
        caller: &Caller,
        args: Value,
        hook: &mut dyn FnMut(Step) -> bool,
    ) -> Res<Value> {
        let live = self.live();
        let runtime = |_: Option<&str>| Ok(vec!["node".to_owned(), "/p/pi.js".to_owned()]);
        let ctx = Context {
            core: &self.core,
            live: &live,
            runtime: &runtime,
        };
        park_with(
            &ctx,
            caller,
            &args,
            Some(&json!({"tab": "tb1", "dedicated": true, "space": "sp1", "name": "worker"})),
            &|| true,
            hook,
        )
    }
    fn park(&self, args: Value) -> Res<Value> {
        self.park_with(&OWNER, args, &mut |_| false)
    }
    fn park_in_app(&self, args: Value, current: bool) -> Res<Value> {
        let selection = Selection::parse(args)?;
        let live = self.live();
        let runtime = |_: Option<&str>| Ok(vec!["node".to_owned(), "/p/pi.js".to_owned()]);
        let ctx = Context {
            core: &self.core,
            live: &live,
            runtime: &runtime,
        };
        park_selection(
            &ctx,
            &selection,
            Some(&json!({"tab":"tb1","dedicated":true,"space":"sp1"})),
            &|| current,
        )
    }

    fn doc(&self, session: &str) -> Value {
        self.state
            .lock()
            .unwrap()
            .docs
            .get(&doc_name(session))
            .map_or(Value::Null, |(value, _)| value.clone())
    }
    fn items(&self, session: &str) -> Vec<Value> {
        let doc = self.doc(session);
        if doc.is_null() {
            return Vec::new();
        }
        items(&doc).map(|(_, item)| item.clone()).collect()
    }
}

const OWNER: Caller = Caller {
    terminal: "t1",
    session: "owner-s",
    pid: 3,
};

fn args() -> Value {
    json!({"terminal": "t5", "pid": 7, "session": "child-s", "revision": 0})
}

fn selection() -> Value {
    json!({"owner":{"terminal":"t1","session":"owner-s"},"target":{"terminal":"t5","session":"child-s"},"revision":0})
}

#[test]
fn app_park_validates_the_selection_and_confirms_only_a_durable_bookmark() {
    let app = world();
    {
        let mut selected = selection();
        selected["owner"]["session"] = json!("stale");
        assert_eq!(code(app.park_in_app(selected, true)), "HERDR_PARK_STALE");
        let mut selected = selection();
        selected["revision"] = json!(1);
        assert_eq!(
            code(app.park_in_app(selected, true)),
            "HERDR_PARK_NOT_OWNER"
        );
        let mut selected = selection();
        selected["caller"] = json!({"terminal":"t1"});
        assert_eq!(code(app.park_in_app(selected, true)), "HERDR_PARK_INVALID");
        assert_eq!(
            code(app.park_in_app(selection(), false)),
            "HERDR_PARK_SPLIT_TAB"
        );
        assert!(app.state.lock().unwrap().killed.is_empty());
        assert!(app.items("owner-s").is_empty());
    }
    let reply = app.park_in_app(selection(), true).unwrap();
    assert_eq!(reply["outcome"], "parked");
    assert_eq!(app.state.lock().unwrap().killed, ["t5"]);
    assert_eq!(
        app.state.lock().unwrap().close_labels[0]["herdr.closed_by"],
        "user"
    );
    let book = list(&app.core, None, &Value::Null, &app.live()).unwrap();
    let item = &book["items"][0];
    assert_eq!(item["id"], reply["bookmark"]);
    assert_eq!(item["owner"]["session"], "owner-s");
    assert_eq!(item["ownerClosed"], false);
    assert!(item.get("recover").is_none());
    assert_eq!(item["owner"]["name"], "boss");
    app.state.lock().unwrap().terminals.remove("t1");
    let book = list(&app.core, None, &Value::Null, &app.live()).unwrap();
    assert_eq!(book["items"][0]["ownerClosed"], true);
    assert_eq!(book["items"][0]["owner"]["name"], "boss");

    let changed = world();
    let mut grandchild = child();
    grandchild["address"] = json!("t6");
    grandchild["labels"]["herdr.pi"] = json!(pi(7, "new-child-s"));
    grandchild["labels"]["herdr.helper-owner"] =
        json!(json!({"terminal":"t5","session":"child-s"}).to_string());
    changed.state.lock().unwrap().new_descendant_after_write = Some(grandchild);
    assert_eq!(
        code(changed.park_in_app(selection(), true)),
        "HERDR_PARK_DESCENDANTS"
    );
    assert!(changed.state.lock().unwrap().killed.is_empty());
    assert!(changed.items("owner-s").is_empty());

    let unconfirmed = world();
    unconfirmed.state.lock().unwrap().fail_park_commit = true;
    let refused = unconfirmed.park_in_app(selection(), true).unwrap_err();
    assert_eq!(refused.effect, "unknown");
    assert_eq!(unconfirmed.state.lock().unwrap().killed, ["t5"]);
    assert_eq!(unconfirmed.items("owner-s")[0]["state"], "closing");
}
fn code(result: Res<Value>) -> &'static str {
    result.expect_err("a refusal").code
}

#[test]
fn park_closes_the_child_and_keeps_a_complete_bookmark() {
    let world = world();
    let reply = world.park(args()).unwrap();
    assert_eq!(reply["outcome"], "parked");
    assert_eq!(reply["name"], "worker");
    assert_eq!(reply["session"], "child-s");
    assert_eq!(reply["sessionFile"], "/s/a.jsonl");
    assert_eq!(world.state.lock().unwrap().killed, ["t5"]);
    let items = world.items("owner-s");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["state"], "parked");
    assert_eq!(item["relation"], "replica");
    assert_eq!(item["task"], "do the work");
    assert_eq!(item["child"]["model"], "m/x");
    assert_eq!(item["child"]["thinking"], "high");
    assert_eq!(item["child"]["depth"], 1);
    assert_eq!(item["child"]["folder"], "/work");
    assert_eq!(item["recover"]["command"][3], "/s/a.jsonl");
    assert_eq!(world.doc("owner-s")["owner"]["session"], "owner-s");
}

#[test]
fn a_bookmark_never_keeps_a_credential_environment_variable() {
    let world = world();
    world.park(args()).unwrap();
    let env = &world.items("owner-s")[0]["recover"]["env"];
    assert_eq!(env["PI_CODING_AGENT_DIR"], "/agent");
    assert!(env.get("OPENAI_API_KEY").is_none());
}

#[test]
fn a_repeated_park_returns_the_same_bookmark() {
    let world = world();
    let first = world.park(args()).unwrap();
    let again = world.park(args()).unwrap();
    assert_eq!(again["bookmark"], first["bookmark"]);
    assert_eq!(again["repeated"], true);
    assert_eq!(world.items("owner-s").len(), 1);
    assert_eq!(world.state.lock().unwrap().killed.len(), 1);
}

#[test]
fn park_refuses_anyone_but_the_owner_at_the_current_revision() {
    let world = world();
    let stranger = Caller {
        terminal: "t9",
        session: "other-s",
        pid: 4,
    };
    let refused = world.park_with(&stranger, args(), &mut |_| false);
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_NOT_OWNER");
    assert_eq!(refused.data["owner"]["session"], "owner-s");
    let mut stale = args();
    stale["revision"] = json!(5);
    assert_eq!(code(world.park(stale)), "HERDR_PARK_NOT_OWNER");
    assert!(world.state.lock().unwrap().killed.is_empty());
    assert!(world.doc("owner-s").is_null());
}

#[test]
fn park_refuses_a_tamed_or_user_started_agent() {
    let world = world();
    world.edit("t5", |record| {
        record["labels"]
            .as_object_mut()
            .unwrap()
            .remove("herdr.helper-owner")
            .map(|_| ())
            .unwrap()
    });
    let refused = world.park(args()).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_NOT_HELPER");
    // Claimed with tame: a version 1 ownership document names the claimant.
    let world = self::world();
    let key = crate::helper_relations::DocKey::from_root("t5").unwrap();
    world.state.lock().unwrap().docs.insert(key.name, (json!({"version": 1, "targetSession": "child-s", "owner": {"terminal": "t1", "session": "owner-s"}}), 1));
    let mut tamed = args();
    tamed["revision"] = json!(1);
    let refused = world.park(tamed).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_NOT_HELPER");
    assert_eq!(refused.data["relation"], "tamed");
}

#[test]
fn park_refuses_a_changed_identity_and_a_pi_that_is_gone() {
    let world = world();
    let mut moved = args();
    moved["session"] = json!("other");
    assert_eq!(code(world.park(moved)), "HERDR_PARK_STALE");
    world.edit("t5", |record| {
        record["pid"] = json!(99);
        record["foreground"] = json!({"pid": 99});
    });
    let gone = world.park(args()).unwrap_err();
    assert_eq!(gone.code, "HERDR_PARK_STALE");
    assert_eq!(gone.data["reason"], "pi-gone");
}

#[test]
fn park_refuses_a_split_tab() {
    let world = world();
    let live = world.live();
    let runtime = |_: Option<&str>| Ok(vec!["node".to_owned(), "/p/pi.js".to_owned()]);
    let ctx = Context {
        core: &world.core,
        live: &live,
        runtime: &runtime,
    };
    let split = json!({"tab": "tb1", "dedicated": false});
    let refused = park(&ctx, &OWNER, &args(), Some(&split), &|| true).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_SPLIT_TAB");
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn park_accepts_paneless_helpers_and_rechecks_placement() {
    for headless in [false, true] {
        let world = world();
        world.edit("t5", |record| record["labels"]["herdr.headless"] = json!(headless.to_string()));
        let live = world.live();
        let runtime = |_: Option<&str>| Ok(vec!["node".to_owned(), "/p/pi.js".to_owned()]);
        let ctx = Context { core: &world.core, live: &live, runtime: &runtime };
        let split = json!({"tab":"tb1", "dedicated":false});
        assert_eq!(park(&ctx, &OWNER, &args(), Some(&split), &|| true).unwrap_err().code, "HERDR_PARK_SPLIT_TAB");
        assert_eq!(park(&ctx, &OWNER, &args(), None, &|| false).unwrap_err().code, "HERDR_PARK_SPLIT_TAB");
        assert!(world.state.lock().unwrap().killed.is_empty());
        assert!(world.items("owner-s").is_empty());
        let reply = park(&ctx, &OWNER, &args(), None, &|| true).unwrap();
        assert_eq!(reply["outcome"], "parked");
        assert_eq!(world.state.lock().unwrap().killed, ["t5"]);
        assert_eq!(world.items("owner-s")[0]["headless"], headless);
    }
}

#[test]
fn park_refuses_while_a_descendant_runs_but_not_a_finished_one() {
    let world = world();
    world.state.lock().unwrap().snapshot = Some(json!({
        "busy": false, "events": [], "pendingOmitted": 0,
        "pending": [{"kind": "task", "summary": "LPT-1", "state": "open", "wakes": false, "startedAt": 1}]
    }));
    let mut helper = child();
    helper["address"] = json!("t6");
    helper["labels"]["herdr.pi"] = json!(pi(8, "grand-s"));
    helper["pid"] = json!(8);
    helper["foreground"] = json!({"pid": 8});
    helper["labels"]["herdr.helper-owner"] =
        json!(json!({"terminal": "t5", "session": "child-s"}).to_string());
    world
        .state
        .lock()
        .unwrap()
        .terminals
        .insert("t6".into(), helper);
    let refused = world.park(args()).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_DESCENDANTS");
    assert_eq!(refused.data["nodes"][0]["terminal"], "t6");
    assert_eq!(refused.data["nodes"][0]["state"], "live");
    world.edit("t6", |record| record["state"] = json!("finished"));
    world.park(args()).unwrap();
}

#[test]
fn park_refuses_a_child_that_is_not_idle() {
    let reasons = |world: &World| world.park(args()).unwrap_err();
    let world = world();
    world.edit("t5", |record| {
        record["status"] = json!({"state": "working"})
    });
    assert_eq!(reasons(&world).data["reason"], "turn");
    let world = self::world();
    world.state.lock().unwrap().snapshot = Some(json!({"busy": true, "pending": [], "events": []}));
    assert_eq!(reasons(&world).data["reason"], "busy");
    let world = self::world();
    world.state.lock().unwrap().snapshot =
        Some(json!({"busy": false, "pending": [], "events": [], "pendingQuestion": "which?"}));
    assert_eq!(reasons(&world).data["reason"], "question");
    let world = self::world();
    world.state.lock().unwrap().snapshot = Some(
        json!({"busy": false, "events": [], "pendingOmitted": 0,
        "pending": [{"kind": "shell", "summary": "npm test", "state": "running", "wakes": true, "startedAt": 1}]}),
    );
    let refused = reasons(&world);
    assert_eq!(refused.data["reason"], "pending");
    assert_eq!(refused.data["items"][0]["kind"], "shell");
    let world = self::world();
    world.state.lock().unwrap().snapshot = Some(
        json!({"busy": false, "events": [], "pendingOmitted": 0,
        "pending": [
            {"kind": "task", "summary": "LPT-1 In Progress", "state": "open", "wakes": false, "startedAt": 1},
            {"kind": "shell", "summary": "npm test", "state": "running", "wakes": true, "startedAt": 2}
        ]}),
    );
    world.edit("t5", |record| record["hold"] = json!(true));
    let refused = reasons(&world);
    assert_eq!(refused.data["reason"], "pending");
    assert_eq!(refused.data["items"][0]["kind"], "shell");
    let world = self::world();
    world.edit("t5", |record| record["hold"] = json!(true));
    assert_eq!(reasons(&world).data["reason"], "hold");
    // A finished background item does not block.
    let world = self::world();
    world.state.lock().unwrap().snapshot = Some(
        json!({"busy": false, "events": [], "pendingOmitted": 0,
        "pending": [{"kind": "shell", "summary": "done", "state": "exited", "wakes": false, "startedAt": 1, "endedAt": 2}]}),
    );
    world.park(args()).unwrap();
}

#[test]
fn park_allows_an_idle_bound_task() {
    let world = world();
    world.state.lock().unwrap().snapshot = Some(json!({
        "busy": false, "events": [], "pendingOmitted": 0,
        "pending": [{"kind": "task", "summary": "LPT-1 In Progress", "state": "open", "wakes": false, "startedAt": 1}]
    }));
    world.park(args()).unwrap();
}

#[test]
fn park_refuses_task_items_that_might_wake() {
    for wakes in [json!(true), Value::Null] {
        let world = world();
        world.state.lock().unwrap().snapshot = Some(json!({
            "busy": false, "events": [], "pendingOmitted": 0,
            "pending": [{"kind": "task", "summary": "work", "state": "open", "wakes": wakes, "startedAt": 1}]
        }));
        assert_eq!(world.park(args()).unwrap_err().data["reason"], "pending");
    }
}

#[test]
fn park_refuses_a_hung_child_whose_pi_does_not_answer() {
    let world = world();
    world.state.lock().unwrap().snapshot = None;
    let refused = world.park(args()).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_WORKING");
    assert_eq!(refused.data["reason"], "unreadable");
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn park_refuses_what_cannot_be_reopened() {
    let broken = |change: fn(&mut Value)| {
        let world = world();
        world.edit("t5", change);
        world.park(args()).unwrap_err()
    };
    let missing = broken(|record| {
        record.as_object_mut().unwrap().remove("recovery");
    });
    assert_eq!(missing.code, "HERDR_PARK_NOT_REOPENABLE");
    let shell = broken(|record| record["recovery"]["command"] = json!(["bash", "-lc", "pi"]));
    assert_eq!(shell.code, "HERDR_PARK_NOT_REOPENABLE");
    let relative = broken(|record| record["recovery"]["command"][3] = json!("a.jsonl"));
    assert_eq!(relative.code, "HERDR_PARK_NOT_REOPENABLE");
    let world = world();
    world.state.lock().unwrap().files = (false, true);
    let gone = world.park(args()).unwrap_err();
    assert_eq!(gone.code, "HERDR_PARK_NOT_REOPENABLE");
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn park_refuses_when_the_owners_document_is_full_and_closes_nothing() {
    let world = world();
    let mut doc = empty_document(None);
    for n in 0..ITEM_LIMIT {
        doc["items"][format!("pk-{n:08x}")] =
            json!({"id": format!("pk-{n:08x}"), "name": format!("a{n}"), "state": "parked"});
    }
    world
        .state
        .lock()
        .unwrap()
        .docs
        .insert(doc_name("owner-s"), (doc, 1));
    let refused = world.park(args()).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_FULL");
    assert_eq!(refused.data["items"].as_array().unwrap().len(), ITEM_LIMIT);
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn park_gives_up_after_repeated_document_conflicts_without_closing_anything() {
    let world = world();
    world.state.lock().unwrap().conflicts = 100;
    assert_eq!(code(world.park(args())), "HERDR_PARK_CONFLICT");
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn a_crash_after_the_write_ahead_leaves_a_live_child_and_reconcile_drops_the_item() {
    let world = world();
    assert!(
        world
            .park_with(&OWNER, args(), &mut |step| step == Step::WrittenAhead)
            .is_err()
    );
    assert_eq!(world.items("owner-s")[0]["state"], "closing");
    assert!(world.state.lock().unwrap().killed.is_empty());
    reconcile_document(&world.core, &doc_name("owner-s"), &world.live());
    assert!(world.items("owner-s").is_empty());
    // The repeated park then succeeds without a duplicate.
    world.park(args()).unwrap();
    assert_eq!(world.items("owner-s").len(), 1);
}

#[test]
fn a_crash_after_the_kill_is_promoted_and_a_repeat_returns_it() {
    let world = world();
    assert!(
        world
            .park_with(&OWNER, args(), &mut |step| step == Step::Killed)
            .is_err()
    );
    assert_eq!(world.items("owner-s")[0]["state"], "closing");
    reconcile_document(&world.core, &doc_name("owner-s"), &world.live());
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
    let again = world.park(args()).unwrap();
    assert_eq!(again["repeated"], true);
    assert_eq!(world.items("owner-s").len(), 1);
    assert_eq!(world.state.lock().unwrap().killed.len(), 1);
}

#[test]
fn a_closing_item_whose_terminal_vanished_is_promoted_at_app_start() {
    let world = world();
    assert!(
        world
            .park_with(&OWNER, args(), &mut |step| step == Step::Killed)
            .is_err()
    );
    world.state.lock().unwrap().terminals.remove("t5");
    reconcile_all(&world.core, &HashMap::new());
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

fn parked_world() -> (World, String) {
    let world = world();
    let id = world.park(args()).unwrap()["bookmark"]
        .as_str()
        .unwrap()
        .to_owned();
    // The owner stays; the child terminal is gone from the live set.
    world.state.lock().unwrap().terminals.remove("t5");
    (world, id)
}

fn restore(world: &World, caller: Option<&Caller>, args: Value) -> Res<Prepared> {
    let live = world.live();
    let runtime = |_: Option<&str>| Ok(vec!["node".to_owned(), "/p/pi.js".to_owned()]);
    let ctx = Context {
        core: &world.core,
        live: &live,
        runtime: &runtime,
    };
    prepare_restore(&ctx, caller, &args)
}

fn restoring(id: &str, request: &str) -> Value {
    json!({"id": id, "requestId": request})
}

#[test]
fn restore_checks_only_a_profile_proven_by_a_new_headless_bookmark() {
    let (legacy, old_id) = parked_world();
    legacy.state.lock().unwrap().core_agent_dir = Some("/other-profile".into());
    assert!(restore(&legacy, Some(&OWNER), json!({"id":old_id,"requestId":"r1"})).is_ok());

    let (world, id) = parked_world();
    {
        let mut fake = world.state.lock().unwrap();
        fake.core_agent_dir = Some("/other-profile".into());
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&id]["headlessProfile"] = json!("/agent");
        doc["items"][&id]["recover"]["env"] = json!({});
    }
    let failure = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap_err();
    assert_eq!(failure.code, "HERDR_PARK_UNAVAILABLE");
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
    world.state.lock().unwrap().core_agent_dir = Some("/agent".into());
    assert!(restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r2"})).is_ok());
    let (default_world, default_id) = parked_world();
    {
        let mut fake = default_world.state.lock().unwrap();
        fake.core_agent_dir = None;
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&default_id]["headlessProfile"] = json!("/home/test/.pi/agent");
        doc["items"][&default_id]["recover"]["env"] = json!({});
    }
    assert!(restore(&default_world, Some(&OWNER), json!({"id":default_id,"requestId":"r3"})).is_ok());
}

#[test]
fn restored_profile_uses_saved_override_instead_of_changed_core_environment() {
    let (world, id) = parked_world();
    {
        let mut fake = world.state.lock().unwrap();
        fake.core_agent_dir = Some("/changed".into());
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&id]["headlessProfile"] = json!("/agent");
        doc["items"][&id]["recover"]["env"] = json!({"PI_CODING_AGENT_DIR":"/agent"});
    }
    let prepared = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap();
    assert_eq!(prepared.recovery_env.unwrap()["PI_CODING_AGENT_DIR"], "/agent");
}

#[test]
fn sleeping_headless_agent_with_unknown_profile_is_not_parked() {
    let world = world();
    world.state.lock().unwrap().headless_plan = Some(json!({"args":["--session","/s/a.jsonl"]}));
    world.edit("t5", |child| {
        child["state"] = json!("asleep");
        child["labels"]["herdr.headless"] = json!("true");
        child["labels"]["herdr.rpc.headless"] = json!("true");
        child["recovery"]["command"] = json!(["/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "headless", ""]);
    });
    assert_eq!(code(world.park(args())), "HERDR_PARK_NOT_REOPENABLE");
    assert!(world.state.lock().unwrap().killed.is_empty());
}

#[test]
fn sleeping_headless_agent_uses_the_last_verified_route_profile() {
    let world = world();
    world.state.lock().unwrap().headless_plan = Some(json!({"args":["--session","/s/a.jsonl"]}));
    world.edit("t5", |child| {
        let mut pi: Value = serde_json::from_str(child["labels"]["herdr.pi"].as_str().unwrap()).unwrap();
        pi["pid"] = json!(8);
        pi["rpcOwner"] = json!(7);
        child["labels"]["herdr.pi"] = json!(pi.to_string());
        child["state"] = json!("asleep");
        child["labels"]["herdr.headless"] = json!("true");
        child["labels"]["herdr.rpc.headless"] = json!("true");
        child["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":7,"pid":8,"session":"child-s","socket":"/tmp/pi-rpc-preview-Abc123/s","agentDir":"/home/test/.pi/agent"}).to_string());
        child["recovery"]["command"] = json!(["/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "headless", ""]);
    });
    world.park(json!({"terminal":"t5","pid":8,"session":"child-s","revision":0})).unwrap();
    assert_eq!(world.items("owner-s")[0]["headlessProfile"], "/home/test/.pi/agent");
}

#[test]
fn headless_recovery_reads_the_plan_on_the_terminal_machine() {
    let world = world();
    world.state.lock().unwrap().headless_plan = Some(json!({"args":["--session","/s/a.jsonl"]}));
    let mut record = child();
    let mut pi: Value = serde_json::from_str(record["labels"]["herdr.pi"].as_str().unwrap()).unwrap();
    pi["pid"] = json!(8);
    pi["rpcOwner"] = json!(7);
    record["labels"]["herdr.pi"] = json!(pi.to_string());
    record["labels"]["herdr.rpc.headless"] = json!("true");
    record["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":7,"pid":8,"session":"child-s","socket":"/tmp/pi-rpc-preview-Abc123/s","agentDir":"/agent"}).to_string());
    record["recovery"]["command"] = json!(["/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "headless", ""]);
    let runtime = vec!["node".to_owned(), "/p/pi.js".to_owned()];
    for (address, machine) in [("t5", Value::Null), ("peer/t5", json!("peer"))] {
        let (command, profile) = headless_recovery_command(&world.core, address, &record, "child-s", &runtime).unwrap();
        assert_eq!(command, ["node", "/p/pi.js", "--session", "/s/a.jsonl", "--herdr-workflow-recovery"]);
        assert_eq!(profile, "/agent");
        let request = world.state.lock().unwrap().headless_requests.last().unwrap().clone();
        assert_eq!(request["on"], machine);
        assert_eq!(request["argv"][4], "t5");
    }
    let count = world.state.lock().unwrap().headless_requests.len();
    assert!(headless_recovery_command(&world.core, "peer/t5", &record, "other-session", &runtime).is_err());
    assert_eq!(world.state.lock().unwrap().headless_requests.len(), count);
}

#[test]
fn headless_refresh_fallback_is_bounded_and_never_becomes_the_recovery() {
    let fallback = json!({"entry":"/fallback/pi.js","args":["--session","/other.jsonl"]}).to_string();
    let configure = |plan: Option<Value>, fallback: Value| {
        let world = world();
        world.state.lock().unwrap().headless_plan = plan;
        world.edit("t5", |child| {
            let mut pi: Value = serde_json::from_str(child["labels"]["herdr.pi"].as_str().unwrap()).unwrap();
            pi["pid"] = json!(8);
            pi["rpcOwner"] = json!(7);
            child["labels"]["herdr.pi"] = json!(pi.to_string());
            child["labels"]["herdr.headless"] = json!("true");
            child["labels"]["herdr.rpc.headless"] = json!("true");
            child["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":7,"pid":8,"session":"child-s","socket":"/tmp/pi-rpc-preview-Abc123/s","agentDir":"/agent"}).to_string());
            child["recovery"]["command"] = json!(["/usr/bin/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "headless", fallback]);
            child["recovery"]["env"] = json!({"PI_CODING_AGENT_DIR":"/agent"});
        });
        world
    };
    let plan = || Some(json!({"args":["--session","/s/a.jsonl","--model","m/x","--herdr-depth","1"]}));
    let child_args = json!({"terminal":"t5","pid":8,"session":"child-s","revision":0});
    let world = configure(plan(), json!(fallback.clone()));
    let reply = world.park(child_args.clone()).unwrap();
    assert_eq!(reply["outcome"], "parked");
    assert_eq!(world.state.lock().unwrap().killed, ["t5"]);
    let item = &world.items("owner-s")[0];
    assert_eq!(item["recover"]["command"], json!(["node","/p/pi.js","--session","/s/a.jsonl","--model","m/x","--herdr-depth","1","--herdr-workflow-recovery"]));
    {
        let fake = world.state.lock().unwrap();
        assert_eq!(fake.headless_requests.len(), 1);
        let request = serde_json::to_string(&fake.headless_requests[0]).unwrap();
        assert!(!request.contains("fallback/pi.js"));
        assert_eq!(fake.headless_requests[0]["argv"][2], json!(HEADLESS_PLAN));
    }
    for (plan, fallback) in [
        (None, json!(fallback.clone())),
        (plan(), json!("x".repeat(RECOVERY_FALLBACK_LIMIT + 1))),
        (plan(), json!(7)),
    ] {
        let world = configure(plan, fallback);
        let refused = world.park(child_args.clone()).unwrap_err();
        assert_eq!(refused.code, "HERDR_PARK_NOT_REOPENABLE");
        assert!(world.state.lock().unwrap().killed.is_empty());
        assert!(world.items("owner-s").is_empty());
        assert_eq!(world.state.lock().unwrap().terminals["t5"]["state"], "live");
    }
}

#[test]
fn visible_gui_v2_plan_parks_and_restores_the_same_session_without_its_fallback() {
    let fallback = json!({"entry":"/fallback/pi.js","args":["--session","/other.jsonl"]}).to_string();
    let configure = |plan: Option<Value>, fallback: Value| {
        let world = world();
        world.state.lock().unwrap().visible_plan = plan;
        world.edit("t5", |child| {
            let mut pi: Value = serde_json::from_str(child["labels"]["herdr.pi"].as_str().unwrap()).unwrap();
            pi["pid"] = json!(8);
            pi["rpcOwner"] = json!(7);
            child["labels"]["herdr.pi"] = json!(pi.to_string());
            child["labels"]["herdr.view"] = json!("gui-v2");
            child["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":7,"pid":8,"session":"child-s","socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string());
            child["recovery"]["command"] = json!(["/usr/bin/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "gui", fallback]);
            child["recovery"]["env"] = json!({"PI_CODING_AGENT_DIR":"/agent","API_TOKEN":"never"});
        });
        world
    };
    let plan = || Some(json!({"args":["--session","/s/a.jsonl","--model","m/x","--herdr-depth","1"],"profile":"/agent"}));
    let child_args = json!({"terminal":"t5","pid":8,"session":"child-s","revision":0});
    let world = configure(plan(), json!(fallback.clone()));
    let reply = world.park(child_args.clone()).unwrap();
    assert_eq!(reply["outcome"], "parked");
    assert_eq!(world.state.lock().unwrap().killed, ["t5"]);
    let id = reply["bookmark"].as_str().unwrap().to_owned();
    let item = &world.items("owner-s")[0];
    assert_eq!(item["headless"], false);
    assert_eq!(item["headlessProfile"], "/agent");
    assert_eq!(item["recover"]["env"], json!({"PI_CODING_AGENT_DIR":"/agent"}));
    let expected_command = json!(["node","/p/pi.js","--session","/s/a.jsonl","--model","m/x","--herdr-depth","1","--herdr-workflow-recovery"]);
    assert_eq!(item["recover"]["command"], expected_command);
    {
        let fake = world.state.lock().unwrap();
        assert_eq!(fake.visible_requests.len(), 1);
        let request = serde_json::to_string(&fake.visible_requests[0]).unwrap();
        assert!(!request.contains("fallback/pi.js"));
        assert_eq!(fake.visible_requests[0]["argv"][2], json!(VISIBLE_PLAN));
        assert_eq!(fake.visible_requests[0]["argv"][7], "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts");
    }
    world.state.lock().unwrap().terminals.remove("t5");
    let prepared = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap();
    let expected: Vec<String> = expected_command.as_array().unwrap().iter().map(|part| part.as_str().unwrap().to_owned()).collect();
    assert_eq!(prepared.command, expected);
    assert_eq!(prepared.session, "child-s");
    assert_eq!(prepared.session_file, "/s/a.jsonl");
    assert!(!prepared.headless);
    for (plan, fallback) in [
        (None, json!(fallback.clone())),
        (plan(), json!("x".repeat(RECOVERY_FALLBACK_LIMIT + 1))),
        (plan(), json!(7)),
    ] {
        let world = configure(plan, fallback);
        let refused = world.park(child_args.clone()).unwrap_err();
        assert_eq!(refused.code, "HERDR_PARK_NOT_REOPENABLE");
        assert!(world.state.lock().unwrap().killed.is_empty());
        assert!(world.items("owner-s").is_empty());
        assert_eq!(world.state.lock().unwrap().terminals["t5"]["state"], "live");
    }
}

#[test]
fn restore_transport_follows_the_current_owner_not_the_bookmark() {
    // A former GUI helper restored by a TUI owner uses TUI.
    let (world, id) = parked_world();
    world.state.lock().unwrap().docs.get_mut(&doc_name("owner-s")).unwrap().0["items"][&id]["guiV2Transport"] = json!(true);
    let prepared = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"tui-owner"})).unwrap();
    assert!(!prepared.gui_v2_transport);
    assert!(!prepared.headless);

    // A former TUI helper restored by a live, verified GUI v2 owner uses RPC,
    // without acquiring the independent headless access restriction.
    let (world, id) = parked_world();
    world.edit("t1", |record| {
        record["pid"] = json!(17);
        record["labels"]["herdr.view"] = json!("gui-v2");
        record["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":3,"rpcOwner":17,"session":"owner-s"}).to_string());
        record["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":17,"pid":3,"session":"owner-s","socket":"/tmp/pi-rpc-preview-Abc123/s"}).to_string());
    });
    let prepared = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"gui-owner"})).unwrap();
    assert!(prepared.gui_v2_transport);
    assert!(!prepared.headless);
    let owner = launch_owner(&prepared).unwrap();
    assert_eq!(owner["guiV2Transport"], true);
    assert!(owner.get("headless").is_none());

    // A user restore has no GUI parent and keeps the existing policy.
    let (world, id) = parked_world();
    let prepared = restore(&world, None, json!({"id":id,"requestId":"user"})).unwrap();
    assert!(!prepared.gui_v2_transport);
    assert!(!prepared.headless);
    assert_eq!(launch_owner(&prepared), Some(json!({"userFocus": true})));
}

#[test]
fn a_headless_broker_parks_and_restores_the_verified_pi_session() {
    let world = world();
    world.state.lock().unwrap().headless_plan = Some(json!({"args":["--session","/s/a.jsonl","--herdr-depth","1","--herdr-guest"], "profile":{"value":"/agent"}}));
    world.edit("t5", |child| {
        let mut pi: Value = serde_json::from_str(child["labels"]["herdr.pi"].as_str().unwrap()).unwrap();
        pi["pid"] = json!(8);
        pi["rpcOwner"] = json!(7);
        child["labels"]["herdr.pi"] = json!(pi.to_string());
        child["labels"]["herdr.headless"] = json!("true");
        child["labels"]["herdr.rpc.headless"] = json!("true");
        child["labels"]["herdr.rpc"] = json!(json!({"version":1,"owner":7,"pid":8,"session":"child-s","socket":"/tmp/pi-rpc-preview-Abc123/s","agentDir":"/agent"}).to_string());
        child["recovery"]["command"] = json!(["/node", "/agent/pierdr-packages/pi-stereo-view/revisions/abc/src/rpc-pane-runtime.ts", "recover", "/private/plan.json", "headless", ""]);
        child["recovery"]["env"] = json!({"PI_OFFLINE":"1", "PI_CODING_AGENT_DIR":"/agent", "HERDR_GUEST":"1", "API_TOKEN":"never persist"});
    });
    let id = world.park(json!({"terminal":"t5","pid":8,"session":"child-s","revision":0})).unwrap()["bookmark"].as_str().unwrap().to_owned();
    let item = &world.items("owner-s")[0];
    assert_eq!(item["headless"], true);
    assert_eq!(item["headlessProfile"], "/agent");
    assert_eq!(item["recover"]["env"], json!({"PI_OFFLINE":"1", "PI_CODING_AGENT_DIR":"/agent", "HERDR_GUEST":"1"}));
    assert_eq!(item["recover"]["command"], json!(["node","/p/pi.js","--session","/s/a.jsonl","--herdr-depth","1","--herdr-guest","--herdr-workflow-recovery"]));
    world.state.lock().unwrap().terminals.remove("t5");
    let mut prepared = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap();
    assert_eq!(prepared.command, ["node","/p/pi.js","--session","/s/a.jsonl","--herdr-depth","1","--herdr-guest","--herdr-workflow-recovery"]);
    assert!(prepared.headless);
    let saved = json!({"PI_OFFLINE":"1", "PI_CODING_AGENT_DIR":"/agent", "HERDR_GUEST":"1"});
    assert_eq!(launch_owner(&prepared).unwrap()["restoreEnv"], saved);
    prepared.owner = None;
    assert_eq!(launch_owner(&prepared).unwrap()["restoreEnv"], saved);
}

#[test]
fn restore_rejects_a_tampered_headless_environment_before_reserving_the_bookmark() {
    for invalid in [json!({"PI_OFFLINE":7}), json!({"PI_OFFLINE":"1", "LD_PRELOAD":"/untrusted"}), Value::Null] {
        let (world, id) = parked_world();
        {
            let mut fake = world.state.lock().unwrap();
            let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
            doc["items"][&id]["headlessProfile"] = json!("/agent");
            doc["items"][&id]["recover"]["env"] = invalid;
        }
        let failure = restore(&world, Some(&OWNER), json!({"id":id,"requestId":"r1"})).unwrap_err();
        assert_eq!(failure.code, "HERDR_PARK_UNAVAILABLE");
        assert_eq!(world.items("owner-s")[0]["state"], "parked");
    }
}

#[test]
fn restore_launches_the_recorded_command_for_the_owner_with_the_bookmarks_relation() {
    let (world, id) = parked_world();
    let prepared = restore(
        &world,
        Some(&OWNER),
        json!({"id": id, "requestId": "r1", "message": "continue"}),
    )
    .unwrap();
    assert_eq!(
        prepared.command,
        [
            "node",
            "/p/pi.js",
            "--session",
            "/s/a.jsonl",
            "--model",
            "m/x",
            "--thinking",
            "high",
            "--herdr-depth",
            "1",
            "--herdr-workflow-recovery"
        ]
    );
    assert_eq!(world.items("owner-s")[0]["state"], "restoring");
    let launch = launch_args(&prepared);
    assert_eq!(launch["argv"], json!(prepared.command));
    assert_eq!(launch["focus"], false);
    assert_eq!(launch["name"], "worker");
    let task = launch["task"].as_str().unwrap();
    assert!(task.starts_with("<hc from=\"t1 boss\">") && task.contains("continue"));
    let owner = launch_owner(&prepared).unwrap();
    assert_eq!(
        (
            owner["terminal"].as_str(),
            owner["session"].as_str(),
            owner["relation"].as_str()
        ),
        (Some("t1"), Some("owner-s"), Some("replica"))
    );
    assert_eq!(owner["assignment"], "do the work");
    let _ = restoring("x", "y");
}

#[test]
fn restore_confirms_when_the_new_pi_publishes_the_session_and_removes_the_item() {
    let (world, id) = parked_world();
    let prepared = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    let mut fresh = child();
    fresh["address"] = json!("t9");
    world
        .state
        .lock()
        .unwrap()
        .terminals
        .insert("t9".into(), fresh);
    let done = finish_restore(
        &world.core,
        &prepared,
        &json!({"terminal": "t9", "space": "sp2", "tab": "tb2"}),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(done["confirmed"], true);
    assert_eq!(done["terminal"], "t9");
    assert_eq!(done["session"], "child-s");
    assert!(world.items("owner-s").is_empty());
}

#[test]
fn an_unconfirmed_restore_stays_restoring_until_reconciled() {
    let (world, id) = parked_world();
    let prepared = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    let done = finish_restore(
        &world.core,
        &prepared,
        &json!({"terminal": "t9"}),
        Duration::from_millis(1),
    )
    .unwrap();
    assert_eq!(done["confirmed"], false);
    let item = &world.items("owner-s")[0];
    assert_eq!(
        (item["state"].as_str(), item["restore"]["terminal"].as_str()),
        (Some("restoring"), Some("t9"))
    );
    // Once a live terminal runs the session, the next read drops it.
    let mut fresh = child();
    fresh["address"] = json!("t9");
    world
        .state
        .lock()
        .unwrap()
        .terminals
        .insert("t9".into(), fresh);
    reconcile_document(&world.core, &doc_name("owner-s"), &world.live());
    assert!(world.items("owner-s").is_empty());
}

#[test]
fn a_restore_that_never_started_is_put_back_after_the_stale_window() {
    let (world, id) = parked_world();
    restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    {
        let mut fake = world.state.lock().unwrap();
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&id]["restore"]["startedAt"] = json!(1);
    }
    reconcile_document(&world.core, &doc_name("owner-s"), &world.live());
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

#[test]
fn a_failed_launch_returns_the_item_to_parked() {
    let (world, id) = parked_world();
    let prepared = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    let refused = finish_restore(
        &world.core,
        &prepared,
        &json!({"error": "no space"}),
        Duration::from_millis(1),
    )
    .unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_LAUNCH_FAILED");
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

#[test]
fn a_repeated_request_cannot_launch_twice() {
    let (world, id) = parked_world();
    let input = json!({"id": id, "requestId": "r1"});
    let prepared = restore(&world, Some(&OWNER), input.clone()).unwrap();
    // Until the launch is recorded, neither a retry nor another request may start Pi.
    for request in ["r1", "r2"] {
        let busy = restore(
            &world,
            Some(&OWNER),
            json!({"id": id, "requestId": request}),
        )
        .unwrap_err();
        assert_eq!(busy.code, "HERDR_PARK_BUSY");
        assert_eq!(busy.data["requestId"], "r1");
    }
    finish_restore(
        &world.core,
        &prepared,
        &json!({"terminal":"t9"}),
        Duration::ZERO,
    )
    .unwrap();
    let again = restore(&world, Some(&OWNER), input).unwrap();
    assert_eq!(again.started.as_deref(), Some("t9"));
}

#[test]
fn restore_checks_its_claim_again_after_preflight() {
    let (world, id) = parked_world();
    let input = json!({"id": id, "requestId": "r1"});
    let live = world.live();
    let runtime = |_: Option<&str>| {
        // The second caller read the same parked entry but got to claim it first.
        restore(&world, Some(&OWNER), input.clone()).unwrap();
        Ok(vec!["node".into(), "/p/pi.js".into()])
    };
    let ctx = Context {
        core: &world.core,
        live: &live,
        runtime: &runtime,
    };
    let refused = prepare_restore(&ctx, Some(&OWNER), &input).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_BUSY");
    assert_eq!(refused.data["requestId"], "r1");
}

#[test]
fn listing_and_forgetting_cannot_remove_a_park_in_progress() {
    let world = world();
    let reply = world
        .park_with(&OWNER, args(), &mut |step| {
            if step == Step::WrittenAhead {
                let live = world.live();
                let listed = list(&world.core, Some(&OWNER), &json!({}), &live).unwrap();
                // A write-ahead entry isn't visible until the park commits.
                assert_eq!(listed["items"], json!([]));
                let items = world.items("owner-s");
                assert_eq!(items.len(), 1);
                assert_eq!(items[0]["state"], "closing");
                let refused = forget(
                    &world.core,
                    Some(&OWNER),
                    &json!({"id":items[0]["id"]}),
                    &live,
                )
                .unwrap_err();
                assert_eq!(refused.code, "HERDR_PARK_CONFLICT");
            }
            false
        })
        .unwrap();
    assert_eq!(world.items("owner-s")[0]["id"], reply["bookmark"]);
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

/// A parked world whose child carries the headless label.
fn parked_headless_world() -> (World, String) {
    let world = world();
    world.edit("t5", |record| record["labels"][crate::helper_relations::HEADLESS_LABEL] = json!("true"));
    let id = world.park(args()).unwrap()["bookmark"].as_str().unwrap().to_owned();
    world.state.lock().unwrap().terminals.remove("t5");
    (world, id)
}

#[test]
fn the_headless_mark_survives_park_and_restore_and_a_headless_restorer_passes_it_on() {
    // A visible helper is parked and restored visible.
    let (world, id) = parked_world();
    assert_eq!(world.items("owner-s")[0]["headless"], false);
    let visible = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    assert!(!visible.headless);
    assert!(launch_owner(&visible).unwrap().get("headless").is_none());

    // A headless helper is parked with its mark and restored headless, by its owner and by the user.
    let (world, id) = parked_headless_world();
    assert_eq!(world.items("owner-s")[0]["headless"], true);
    let by_owner = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    assert!(by_owner.headless);
    let owner = launch_owner(&by_owner).unwrap();
    assert_eq!((owner["headless"].clone(), owner["terminal"].as_str(), owner["relation"].as_str()), (json!(true), Some("t1"), Some("replica")));
    let (world, id) = parked_headless_world();
    let by_user = restore(&world, None, json!({"id": id, "requestId": "u1"})).unwrap();
    assert!(by_user.headless);
    assert_eq!(launch_owner(&by_user), Some(json!({"headless": true})), "the user's restore has the mark and no owner");

    // A visible helper restored by a headless owner is headless: the restorer's mark wins.
    let (world, id) = parked_world();
    world.edit("t1", |record| record["labels"][crate::helper_relations::HEADLESS_LABEL] = json!("true"));
    let inherited = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r1"})).unwrap();
    assert!(inherited.headless);
    assert_eq!(launch_owner(&inherited).unwrap()["headless"], true);
}

#[test]
fn user_focus_survives_park_and_restore() {
    for marked in [false, true] {
        let world = world();
        if marked { world.edit("t5", |record| record["labels"]["herdr.helper-user-focus"] = json!("true")); }
        let id = world.park(args()).unwrap()["bookmark"].as_str().unwrap().to_owned();
        assert_eq!(world.items("owner-s")[0]["userFocus"], marked);
        world.state.lock().unwrap().terminals.remove("t5");
        let prepared = restore(&world, Some(&OWNER), json!({"id":id, "requestId":"r1"})).unwrap();
        // Replicas inherit the owner's ability to ask, including old unmarked replicas.
        assert!(prepared.user_focus);
        assert_eq!(launch_owner(&prepared).unwrap()["userFocus"], true);
    }
    let world = world();
    world.edit("t5", |record| record["labels"]["herdr.helper-user-focus"] = json!("true"));
    let id = world.park(args()).unwrap()["bookmark"].as_str().unwrap().to_owned();
    world.state.lock().unwrap().terminals.remove("t5");
    let prepared = restore(&world, None, json!({"id":id, "requestId":"u1"})).unwrap();
    assert_eq!(launch_owner(&prepared).unwrap()["userFocus"], true);
}

#[test]
fn legacy_restore_uses_pi_capability_not_old_paneless_placement() {
    for (relation, mark, env, owner_headless, expected_headless, expected_focus) in [
        ("subagent", Some(false), None, false, false, true),
        ("subagent", Some(true), None, false, true, false),
        ("subagent", None, Some("1"), false, true, false),
        ("subagent", None, None, false, false, true),
        ("replica", Some(false), None, false, false, true),
        ("replica", Some(false), None, true, true, false),
    ] {
        let (world, id) = parked_world();
        {
            let mut fake = world.state.lock().unwrap();
            let item = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0["items"][&id];
            item["relation"] = json!(relation);
            item["userFocus"] = json!(false);
            if let Some(mark) = mark { item["headless"] = json!(mark); }
            else { item.as_object_mut().unwrap().remove("headless"); }
            if let Some(env) = env { item["recover"]["env"]["HERDR_HEADLESS"] = json!(env); }
        }
        if owner_headless {
            world.edit("t1", |record| record["labels"][crate::helper_relations::HEADLESS_LABEL] = json!("true"));
        }
        let prepared = restore(&world, Some(&OWNER), json!({"id":id, "requestId":"r1"})).unwrap();
        assert_eq!((prepared.headless, prepared.user_focus), (expected_headless, expected_focus), "{relation}, {mark:?}, {env:?}, owner={owner_headless}");
        let launch = launch_owner(&prepared).unwrap();
        assert_eq!(launch["headless"] == true, expected_headless);
        assert_eq!(launch["userFocus"] == true, expected_focus);
    }
}

#[test]
fn user_restore_retry_returns_the_recorded_launch_without_starting_again() {
    let (world, id) = parked_world();
    let input = json!({"id": id, "requestId": "user-restore"});
    let prepared = restore(&world, None, input.clone()).unwrap();
    let receipt = json!({"terminal":"t9", "space":"s2", "tab":"tb2"});
    let first = finish_restore(&world.core, &prepared, &receipt, Duration::ZERO).unwrap();
    let same = restore(&world, None, input).unwrap();
    assert_eq!(same.started.as_deref(), Some("t9"));
    assert_eq!(
        finish_restore(&world.core, &same, &json!({}), Duration::ZERO).unwrap(),
        first
    );
}

#[test]
fn paneless_restore_receipt_omits_placement_on_retry() {
    let (world, id) = parked_world();
    let input = json!({"id": id, "requestId": "paneless-restore"});
    let prepared = restore(&world, None, input.clone()).unwrap();
    let first = finish_restore(&world.core, &prepared, &json!({"terminal":"t9"}), Duration::ZERO).unwrap();
    assert!(first.get("space").is_none());
    assert!(first.get("tab").is_none());
    let same = restore(&world, None, input).unwrap();
    assert_eq!(finish_restore(&world.core, &same, &json!({}), Duration::ZERO).unwrap(), first);
}

#[test]
fn only_the_owner_session_can_address_a_bookmark() {
    let (world, id) = parked_world();
    let stranger = Caller {
        terminal: "t9",
        session: "other-s",
        pid: 4,
    };
    assert_eq!(
        restore(&world, Some(&stranger), json!({"id": id, "requestId": "r"}))
            .unwrap_err()
            .code,
        "HERDR_PARK_UNKNOWN"
    );
    let live = world.live();
    assert_eq!(
        code(forget(
            &world.core,
            Some(&stranger),
            &json!({"id": id}),
            &live
        )),
        "HERDR_PARK_UNKNOWN"
    );
    let listed = list(&world.core, Some(&stranger), &json!({}), &live).unwrap();
    assert_eq!(listed["items"], json!([]));
    assert_eq!(world.items("owner-s").len(), 1);
}

#[test]
fn restore_refuses_while_the_session_runs_elsewhere_and_keeps_the_bookmark() {
    let (world, id) = parked_world();
    let mut elsewhere = child();
    elsewhere["address"] = json!("t7");
    world
        .state
        .lock()
        .unwrap()
        .terminals
        .insert("t7".into(), elsewhere);
    let refused = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_SESSION_OPEN");
    assert_eq!(refused.data["terminal"], "t7");
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

#[test]
fn restore_refuses_a_missing_file_folder_or_machine_and_keeps_the_bookmark() {
    let (world, id) = parked_world();
    world.state.lock().unwrap().files = (false, true);
    let refused = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap_err();
    assert_eq!(
        (refused.code, refused.data["reason"].as_str()),
        ("HERDR_PARK_UNAVAILABLE", Some("file"))
    );
    world.state.lock().unwrap().files = (true, false);
    let refused = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap_err();
    assert_eq!(refused.data["reason"], "folder");
    world.state.lock().unwrap().files = (true, true);
    {
        let mut fake = world.state.lock().unwrap();
        let doc = &mut fake.docs.get_mut(&doc_name("owner-s")).unwrap().0;
        doc["items"][&id]["child"]["machine"] = json!("box");
        fake.machines = json!({"machines": [{"name": "box", "id": "b", "state": "disconnected"}]});
        fake.docs.get_mut(&doc_name("owner-s")).unwrap().1 += 0;
    }
    // The fake's core hello is empty, so the catalog itself refuses: the machine is unavailable either way.
    let refused = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap_err();
    assert_eq!(refused.data["reason"], "machine");
    assert_eq!(world.items("owner-s")[0]["state"], "parked");
}

#[test]
fn a_user_restore_is_user_owned_and_marks_the_item_for_its_owner() {
    let (world, id) = parked_world();
    let prepared = restore(&world, None, json!({"id": id})).unwrap();
    assert_eq!(launch_owner(&prepared), Some(json!({"userFocus": true})));
    assert!(prepared.request_id.starts_with("user-"));
    let done = finish_restore(
        &world.core,
        &prepared,
        &json!({"terminal": "t9", "space": "sp", "tab": "tb"}),
        Duration::from_millis(1),
    )
    .unwrap();
    assert_eq!(done["confirmed"], true);
    let item = &world.items("owner-s")[0];
    assert_eq!(
        (item["state"].as_str(), item["restore"]["terminal"].as_str()),
        (Some("restored-by-user"), Some("t9"))
    );
    let refused = restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap_err();
    assert_eq!(refused.code, "HERDR_PARK_RESTORED_BY_USER");
    assert_eq!(refused.data["terminal"], "t9");
    let live = world.live();
    let listed = list(&world.core, Some(&OWNER), &json!({}), &live).unwrap();
    assert_eq!(listed["items"][0]["terminal"], "t9");
}

#[test]
fn the_user_lists_every_owner_and_marks_bookmarks_whose_owner_has_no_live_pi() {
    let world = world();
    world.edit("t1", |record| {
        let mut label = agents::pi_label(record).unwrap();
        label["sessionName"] = json!(" Sprint coordinator ");
        record["labels"]["herdr.pi"] = json!(label.to_string());
    });
    world.park(args()).unwrap();
    let listed = list(&world.core, None, &json!({}), &world.live()).unwrap();
    assert_eq!(listed["items"][0]["ownerClosed"], false);
    assert_eq!(listed["items"][0]["owner"]["session"], "owner-s");
    assert!(listed["items"][0].get("recover").is_none());
    world.state.lock().unwrap().terminals.remove("t1");
    let listed = list(&world.core, None, &json!({}), &world.live()).unwrap();
    assert_eq!(listed["items"][0]["ownerClosed"], true);
    assert_eq!(listed["items"][0]["owner"]["name"], "Sprint coordinator");
    // The user restores an orphaned bookmark by id alone.
    let prepared = restore(&world, None, json!({"id": listed["items"][0]["id"]})).unwrap();
    assert_eq!(launch_owner(&prepared), Some(json!({"userFocus": true})));
    // A Pi may not ask for another owner's list.
    assert_eq!(
        code(list(
            &world.core,
            Some(&OWNER),
            &json!({"owner": "x"}),
            &world.live()
        )),
        "HERDR_PARK_INVALID"
    );
}

#[test]
fn a_new_park_does_not_store_an_unverified_owner_name_or_a_terminal_id() {
    for different_session in [false, true] {
        let world = world();
        world.edit("t1", |record| {
            record["name"] = json!("t1");
            if different_session {
                let mut label: Value = serde_json::from_str(&pi(3, "new-session")).unwrap();
                label["sessionName"] = json!("Unrelated agent");
                record["labels"]["herdr.pi"] = json!(label.to_string());
            }
        });
        world.park(args()).unwrap();
        assert!(world.doc("owner-s")["owner"].get("name").is_none());
    }
}

#[test]
fn a_new_park_keeps_the_last_known_owner_name_if_no_current_name_is_available() {
    let world = world();
    world.park(args()).unwrap();
    world.edit("t1", |record| record["name"] = Value::Null);
    world.edit("t5", |record| {
        *record = child();
        record["labels"]["herdr.pi"] = json!(pi(7, "second-child"));
    });
    let mut args = args();
    args["session"] = json!("second-child");
    world.park(args).unwrap();
    assert_eq!(world.doc("owner-s")["owner"]["name"], "boss");
}

#[test]
fn list_accepts_an_older_bookmark_without_an_owner_name() {
    let (world, _) = parked_world();
    let value = {
        let mut state = world.state.lock().unwrap();
        state.terminals.remove("t1");
        let (doc, _) = state.docs.get_mut(&doc_name("owner-s")).unwrap();
        doc["owner"].as_object_mut().unwrap().remove("name");
        doc["owner"].clone()
    };
    let listed = list(&world.core, None, &json!({}), &world.live()).unwrap();
    assert_eq!(listed["items"][0]["ownerClosed"], true);
    assert_eq!(listed["items"][0]["owner"], value);
    assert!(listed["items"][0]["owner"].get("name").is_none());
}

#[test]
fn forget_deletes_a_bookmark_but_not_one_being_restored() {
    let (world, id) = parked_world();
    let live = world.live();
    restore(&world, Some(&OWNER), json!({"id": id, "requestId": "r"})).unwrap();
    assert_eq!(
        code(forget(&world.core, Some(&OWNER), &json!({"id": id}), &live)),
        "HERDR_PARK_BUSY"
    );
    world
        .state
        .lock()
        .unwrap()
        .docs
        .get_mut(&doc_name("owner-s"))
        .unwrap()
        .0["items"][&id]["state"] = json!("parked");
    let forgotten = forget(&world.core, Some(&OWNER), &json!({"id": id}), &live).unwrap();
    assert_eq!(forgotten["outcome"], "forgotten");
    assert!(world.items("owner-s").is_empty());
}

#[test]
fn names_stay_unique_among_an_owners_bookmarks() {
    let world = world();
    world.park(args()).unwrap();
    world
        .state
        .lock()
        .unwrap()
        .terminals
        .insert("t5".into(), child());
    assert_eq!(world.park(args()).unwrap()["repeated"], true);
    // Another session under the same name takes `-2` beside the first bookmark.
    {
        let mut fake = world.state.lock().unwrap();
        let record = fake.terminals.get_mut("t5").unwrap();
        record["recovery"]["command"][3] = json!("/s/b.jsonl");
        record["labels"]["herdr.pi"] = json!(pi(7, "child-2"));
    }
    let mut second = args();
    second["session"] = json!("child-2");
    world.park(second).unwrap();
    let mut names: Vec<String> = world
        .items("owner-s")
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["worker", "worker-2"]);
}

#[test]
fn removing_an_owner_never_touches_its_bookmarks() {
    let (world, _) = parked_world();
    let before = world.doc("owner-s");
    world.state.lock().unwrap().terminals.remove("t1");
    reconcile_all(&world.core, &world.live());
    assert_eq!(world.doc("owner-s"), before);
}

#[test]
fn only_a_helper_document_name_is_accepted() {
    assert!(is_doc_name(&doc_name("any session")));
    assert_eq!(doc_name("s").len(), 31);
    assert!(!is_doc_name("ho.1234567890123456789012345678"));
}

#[test]
fn the_recorded_command_is_read_for_its_session_model_and_depth() {
    let command: Vec<String> = [
        "node",
        "/p/pi.js",
        "--session",
        "C:\\s\\a.jsonl",
        "--model",
        "m/x",
        "--herdr-depth",
        "2",
    ]
    .map(String::from)
    .to_vec();
    let parsed = parse_command(&command);
    assert_eq!(
        (
            parsed.session_file.as_deref(),
            parsed.model.as_deref(),
            parsed.depth
        ),
        (Some("C:\\s\\a.jsonl"), Some("m/x"), 2)
    );
    assert!(
        absolute_session_file("C:\\s\\a.jsonl")
            && absolute_session_file("/s/a.jsonl")
            && absolute_session_file("\\\\h\\s\\a.jsonl")
    );
    assert!(!absolute_session_file("s/a.jsonl") && !absolute_session_file("/s/a.txt"));
}
