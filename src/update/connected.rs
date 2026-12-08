//! Fork-only updates of older Cores on already connected machines.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::CoreRelease;
use crate::hc::{Core, GENERATION};

static ACTIVE: Mutex<Weak<Core>> = Mutex::new(Weak::new());
static NOTICES: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());

pub(super) fn set_active(core: &Arc<Core>) {
    *ACTIVE.lock().unwrap() = Arc::downgrade(core);
}

pub(super) fn take_notice() -> Option<(String, String)> {
    NOTICES.lock().unwrap().pop_front()
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Machine {
    id: String,
    name: String,
    version: String,
    state: String,
    target: String,
    #[serde(default)]
    via: bool,
    session: Option<String>,
}

impl Machine {
    fn eligible(&self, latest: &str, active_id: &str) -> bool {
        // A connected line has passed hello with the active Core's generation.
        // A peer of another generation is `needs_update`, even if it has an older version cached.
        self.state == "connected"
            && self.id != active_id
            && !self.id.is_empty()
            && is_fork(&self.version)
            && super::newer(latest, &self.version)
    }
}

fn is_fork(version: &str) -> bool {
    !version.starts_with('v')
        && super::fork_order(version).is_some_and(|(base, build)| {
            base.len() == 3 && build.len() == 2 && build.iter().all(|&part| part > 0)
        })
}

fn machines(core: &Core) -> anyhow::Result<Vec<Machine>> {
    let list = core.call("machine.list", json!({}))?;
    Ok(serde_json::from_value(list["machines"].clone())?)
}

fn active_is_current(core: &Core, latest: &CoreRelease) -> bool {
    latest.generation == Some(GENERATION)
        && is_fork(&latest.version)
        && core.hello["generation"].as_u64() == Some(GENERATION)
        && core.hello["version"] == latest.version
        && !super::core().updating
}

#[derive(Default)]
pub(super) struct Attempts {
    tried: HashSet<(String, String)>,
}

impl Attempts {
    pub(super) fn check(&mut self, latest: &CoreRelease) {
        let Some(core) = ACTIVE.lock().unwrap().upgrade() else {
            return;
        };
        let Some(id) = core.hello["core"]["id"].as_str() else {
            return;
        };
        if !active_is_current(&core, latest) {
            return;
        }
        let candidates = match machines(&core) {
            Ok(machines) => machines,
            Err(e) => {
                tracing::debug!(error = %e, "cannot list connected Cores for updates");
                return;
            }
        };
        for machine in candidates
            .into_iter()
            .filter(|m| m.eligible(&latest.version, id))
        {
            let key = (machine.id.clone(), latest.version.clone());
            if self.tried.contains(&key) {
                continue;
            }
            // Never install a peer while this App is replacing its active Core, or the reverse.
            let install = super::CORE_INSTALL.lock().unwrap();
            if !active_is_current(&core, latest) {
                break;
            }
            // `machine update` copies or fetches *its own CLI version*, not a version argument.
            let wanted = format!("hc {}", latest.version);
            if crate::core_bin::version(&crate::core_bin::path()).as_deref() != Some(&wanted) {
                break;
            }
            let before = snapshot(&core, &machine);
            // The CLI takes the machine name. Check the same connected Core still owns it.
            if !active_is_current(&core, latest)
                || !machines(&core).is_ok_and(|list| list.contains(&machine))
            {
                continue;
            }
            self.tried.insert(key);
            let result = install_machine(&machine.name, &wanted);
            drop(install);
            let after = before.as_ref().and_then(|_| {
                snapshot_after(
                    &core,
                    &machine,
                    result.is_ok().then_some(latest.version.as_str()),
                )
            });
            let (holders, programs) = retained(before.as_ref(), after.as_ref());
            let reason = result
                .as_ref()
                .err()
                .map(|e| e.message.as_str())
                .unwrap_or("");
            let outcome = match &result {
                Ok(()) => "installed",
                Err(e) if e.missing_build => "missing build",
                Err(_) => "failed",
            };
            tracing::info!(machine = %machine.name, from = %machine.version, to = %latest.version,
                result = outcome, holder_pids_kept = ?holders, program_pids_kept = ?programs, reason,
                "connected Core update");
            if let Err(e) = result
                && !e.missing_build
            {
                let path = crate::mods::app_dir().join("connected-core-update-failures.json");
                match record_failure(&path, &machine.id, &latest.version) {
                    Ok(true) => NOTICES.lock().unwrap().push_back((
                        format!("Could not update Core on {}", machine.name),
                        format!("{}: {}", latest.version, e.message),
                    )),
                    Ok(false) => (),
                    Err(e) => {
                        tracing::warn!(error = %e, "cannot save connected Core update failures")
                    }
                }
            }
        }
    }
}

#[derive(Debug)]
struct Failure {
    message: String,
    missing_build: bool,
}

fn install_machine(name: &str, wanted: &str) -> Result<(), Failure> {
    let output = crate::core_bin::command()
        .args(["--json", "machine", "update", name])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Failure {
            message: format!("Cannot run hc machine update: {e}"),
            missing_build: false,
        })?;
    if output.status.success() {
        let result = serde_json::from_slice::<Value>(&output.stdout).ok();
        if result
            .as_ref()
            .is_some_and(|r| r["machine"] == name && r["version"] == wanted)
        {
            return Ok(());
        }
        let actual = result
            .as_ref()
            .and_then(|r| r["version"].as_str())
            .unwrap_or("an unknown version");
        return Err(Failure {
            message: format!("Expected {wanted}, got {actual}"),
            missing_build: false,
        });
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(install_failure(&stderr, wanted, &output.status.to_string()))
}

fn install_failure(stderr: &str, wanted: &str, status: &str) -> Failure {
    let error = stderr
        .lines()
        .rev()
        .find_map(|line| {
            serde_json::from_str::<Value>(line)
                .ok()?
                .get("error")
                .filter(|e| e["message"].is_string())
                .cloned()
        })
        .unwrap_or_default();
    let message = error["message"].as_str().or_else(|| {
        stderr
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .map(str::trim)
    });
    let missing_build = error["kind"] == "refused"
        && message.is_some_and(|m| {
            m.strip_prefix(wanted)
                .and_then(|s| s.strip_prefix(" has no build for "))
                .is_some_and(|target| !target.is_empty())
        });
    Failure {
        message: message
            .map(str::to_owned)
            .unwrap_or_else(|| format!("hc machine update exited with {status}")),
        missing_build,
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Failed,
    Notified,
}

type Failures = BTreeMap<String, BTreeMap<String, Stage>>;

/// Save the new stage before returning a notice so later launches never repeat it.
fn record_failure(path: &Path, id: &str, version: &str) -> anyhow::Result<bool> {
    let mut failures: Failures = match std::fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Failures::new(),
        Err(e) => return Err(e.into()),
    };
    let versions = failures.entry(id.to_owned()).or_default();
    let next = match versions.get(version) {
        None => Stage::Failed,
        Some(Stage::Failed) => Stage::Notified,
        Some(Stage::Notified) => return Ok(false),
    };
    versions.insert(version.to_owned(), next);
    crate::persist::write_atomic(path, serde_json::to_vec_pretty(&failures)?)?;
    Ok(matches!(next, Stage::Notified))
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    holders: BTreeMap<String, u64>,
    programs: BTreeMap<String, u64>,
}

fn snapshot(core: &Core, machine: &Machine) -> Option<Snapshot> {
    // Only `hc connect` takes --session. A CLI launched by machine.exec uses HC_SESSION.
    let env = machine
        .session
        .as_ref()
        .map_or_else(|| json!({}), |session| json!({"HC_SESSION": session}));
    let status = ["hc", "herdr-core"].into_iter().find_map(|program| {
        let argv = [program, "--json", "server", "status"];
        let r = core
            .call(
                "machine.exec",
                json!({"on": machine.id, "argv": argv, "env": env, "timeout": 4}),
            )
            .ok()?;
        if r["code"] != 0 || r["truncated"] == true || r["timed_out"] == true {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(r["stdout"].as_str()?)
            .ok()?;
        serde_json::from_slice::<Value>(&bytes).ok()
    })?;
    if status["core"]["id"] != machine.id || status["version"] != machine.version {
        return None;
    }
    let terminals = core.call("terminal.list", json!({})).ok()?;
    snapshot_from(&status, &terminals, &machine.name)
}

fn snapshot_from(status: &Value, terminals: &Value, name: &str) -> Option<Snapshot> {
    let holders = status["holders"]
        .as_array()?
        .iter()
        .map(|h| Some((h["instance"].as_str()?.to_owned(), h["pid"].as_u64()?)))
        .collect::<Option<_>>()?;
    let prefix = format!("{name}/");
    let programs: BTreeMap<_, _> = terminals["terminals"]
        .as_array()?
        .iter()
        .filter_map(|t| {
            let address = t["address"].as_str()?.strip_prefix(&prefix)?;
            (t["state"] == "live").then_some((address.to_owned(), t["pid"].as_u64()?))
        })
        .collect();
    // `terminal.list` is best effort across machines. Don't read a partial list as lost PIDs.
    (programs.len() as u64 == status["live"].as_u64()?).then_some(Snapshot { holders, programs })
}

fn snapshot_after(core: &Core, machine: &Machine, installed: Option<&str>) -> Option<Snapshot> {
    let until = Instant::now() + Duration::from_secs(40);
    loop {
        let found = machines(core)
            .ok()?
            .into_iter()
            .find(|m| m.id == machine.id && m.name == machine.name)?;
        if found.state == "connected"
            && installed.is_none_or(|v| found.version == v)
            && let Some(s) = snapshot(core, &found)
        {
            return Some(s);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn retained(before: Option<&Snapshot>, after: Option<&Snapshot>) -> (Option<bool>, Option<bool>) {
    let (Some(before), Some(after)) = (before, after) else {
        return (None, None);
    };
    let contains = |a: &BTreeMap<String, u64>, b: &BTreeMap<String, u64>| {
        a.iter().all(|(id, pid)| b.get(id) == Some(pid))
    };
    (
        Some(contains(&before.holders, &after.holders)),
        Some(contains(&before.programs, &after.programs)),
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    const LATEST: &str = "0.1.23-fork.39.1";

    #[test]
    fn selects_only_older_connected_forks() {
        let cases = [
            ("0.1.23-fork.9.9", "connected", true),
            ("0.1.23-fork.38.1", "connected", true),
            ("0.1.22-fork.400.1", "connected", true),
            (LATEST, "connected", false),
            ("0.1.23-fork.39.2", "connected", false),
            ("0.1.23-fork.40.1", "connected", false),
            ("0.1.22", "connected", false),
            ("0.1.22-fork.1", "connected", false),
            ("0.1.22-fork.0.1", "connected", false),
            ("0.1.22-fork.38.1-extra", "connected", false),
            ("0.1.22-fork.38.1", "needs_update", false),
            ("0.1.22-fork.38.1", "unreachable", false),
            ("0.1.22-fork.38.1", "connecting", false),
        ];
        for (version, state, expected) in cases {
            let machine: Machine = serde_json::from_value(json!({
                "id":"peer","name":"workstation","version":version,"state":state,
                "target":"workstation","via":false,"session":null
            }))
            .unwrap();
            assert_eq!(
                machine.eligible(LATEST, "active"),
                expected,
                "{version}: {state}"
            );
            assert!(
                !machine.eligible(LATEST, "peer"),
                "never update the active Core as a peer"
            );
        }
    }

    #[test]
    fn a_missing_target_is_distinct_from_a_failed_install() {
        let wanted = format!("hc {LATEST}");
        let missing = json!({"error":{"kind":"refused","message":format!("{wanted} has no build for linux-x86_64")}});
        let err = install_failure(
            &format!("download log\n{missing}\n"),
            &wanted,
            "exit code: 4",
        );
        assert!(err.missing_build);
        assert!(err.message.ends_with("linux-x86_64"));
        let failed =
            json!({"error":{"kind":"install_failed","message":"cannot write the Core binary"}});
        let err = install_failure(&failed.to_string(), &wanted, "exit code: 4");
        assert!(!err.missing_build);
        assert_eq!(err.message, "cannot write the Core binary");
        assert!(!install_failure("", &wanted, "exit code: 4").missing_build);
    }

    #[test]
    fn failed_pair_notifies_on_second_launch_only() {
        let dir = std::env::temp_dir().join(format!(
            "herdr-connected-core-failures-{}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("failures.json");
        // Each call reads the file again, like an App launch with no in-memory history.
        assert!(!record_failure(&path, "peer", LATEST).unwrap());
        assert!(!record_failure(&path, "another-peer", LATEST).unwrap());
        assert!(!record_failure(&path, "peer", "0.1.23-fork.40.1").unwrap());
        assert!(record_failure(&path, "peer", LATEST).unwrap());
        assert!(!record_failure(&path, "peer", LATEST).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pid_evidence_distinguishes_kept_changed_and_unobserved() {
        let before = snapshot_from(
            &json!({"holders":[{"instance":"old","pid":12}],"live":1}),
            &json!({"terminals":[{"address":"remote/t1","state":"live","pid":44}]}),
            "remote",
        )
        .unwrap();
        let status =
            json!({"holders":[{"instance":"new","pid":13},{"instance":"old","pid":12}],"live":1});
        let mut terminals = json!({"terminals":[
            {"address":"other/t1","state":"live","pid":1},
            {"address":"remote/t1","state":"live","pid":44},
            {"address":"remote/t2","state":"asleep"}
        ]});
        let after = snapshot_from(&status, &terminals, "remote").unwrap();
        assert_eq!(
            retained(Some(&before), Some(&after)),
            (Some(true), Some(true))
        );
        terminals["terminals"][1]["pid"] = json!(45);
        let after = snapshot_from(&status, &terminals, "remote").unwrap();
        assert_eq!(
            retained(Some(&before), Some(&after)),
            (Some(true), Some(false))
        );
        terminals["terminals"][1]["address"] = json!("remote/t3");
        terminals["terminals"][1]["pid"] = json!(44);
        let after = snapshot_from(&status, &terminals, "remote").unwrap();
        assert_eq!(
            retained(Some(&before), Some(&after)),
            (Some(true), Some(false))
        );
        let partial = snapshot_from(&status, &json!({"terminals":[]}), "remote");
        assert_eq!(retained(Some(&before), partial.as_ref()), (None, None));
    }
}
