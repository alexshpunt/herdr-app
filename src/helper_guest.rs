//! Preserve helper isolation when an older orchestration extension omits guest.

use serde_json::{Value, json};

const GUEST_FLAG: &str = "--herdr-guest";
const UNDETERMINED: &str = "The App cannot determine this helper's guest status from the request and caller folder. This request was not run. Use reload_pi, then retry.";

#[derive(Debug, PartialEq, Eq)]
struct Folder {
    root: String,
    parts: Vec<String>,
}

impl Folder {
    fn add(&mut self, parts: impl Iterator<Item = String>) {
        for part in parts {
            match part.as_str() {
                "" | "." => {}
                ".." => {
                    self.parts.pop();
                }
                _ => self.parts.push(part),
            }
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.root == other.root
            && (self.parts.starts_with(&other.parts) || other.parts.starts_with(&self.parts))
    }
}

fn posix_folder(path: &str, base: Option<&Folder>) -> Option<Folder> {
    let mut result = if path.starts_with('/') {
        Folder {
            root: "/".into(),
            parts: Vec::new(),
        }
    } else {
        let base = base?;
        Folder {
            root: base.root.clone(),
            parts: base.parts.clone(),
        }
    };
    result.add(path.split('/').map(str::to_owned));
    Some(result)
}

fn windows_folder(path: &str, base: Option<&Folder>) -> Option<Folder> {
    let path = path.replace('/', "\\").to_lowercase();
    // Device paths and drive-relative paths need the target process's own
    // per-drive state, which the App cannot reconstruct safely.
    if path.starts_with("\\\\?\\") || path.starts_with("\\\\.\\") {
        return None;
    }
    let (mut result, rest) = if let Some(unc) = path.strip_prefix("\\\\") {
        let mut fields = unc.splitn(3, '\\');
        let server = fields.next().filter(|s| !s.is_empty())?;
        let share = fields.next().filter(|s| !s.is_empty())?;
        (
            Folder {
                root: format!("\\\\{server}\\{share}"),
                parts: Vec::new(),
            },
            fields.next().unwrap_or(""),
        )
    } else if path.as_bytes().get(1) == Some(&b':') {
        if !path.as_bytes()[0].is_ascii_alphabetic() || path.as_bytes().get(2) != Some(&b'\\') {
            return None;
        }
        (
            Folder {
                root: path[..2].to_owned(),
                parts: Vec::new(),
            },
            &path[3..],
        )
    } else if let Some(rest) = path.strip_prefix('\\') {
        (
            Folder {
                root: base?.root.clone(),
                parts: Vec::new(),
            },
            rest,
        )
    } else {
        let base = base?;
        (
            Folder {
                root: base.root.clone(),
                parts: base.parts.clone(),
            },
            path.as_str(),
        )
    };
    result.add(rest.split('\\').map(str::to_owned));
    Some(result)
}

/// The same lexical parent/child rule as Pi's path.resolve/path.relative,
/// using the caller's path dialect rather than the App host's OS.
fn folders_overlap(caller: &str, target: &str) -> Option<bool> {
    if caller.is_empty() || target.is_empty() {
        return None;
    }
    let windows = caller.as_bytes().get(1) == Some(&b':') || caller.starts_with("\\\\");
    let base = if windows {
        windows_folder(caller, None)?
    } else {
        posix_folder(caller, None)?
    };
    let folder = if windows {
        windows_folder(target, Some(&base))?
    } else {
        posix_folder(target, Some(&base))?
    };
    Some(base.overlaps(&folder))
}

/// A folder is authoritative only when it belongs to the requesting Pi, not
/// to an earlier shell or a cached display record.
pub(crate) fn caller_folder(record: &Value, pid: u64) -> Option<String> {
    if record["state"] != "live" || pid == 0 {
        return None;
    }
    let project = record["labels"]["herdr.project"]
        .as_str()
        .and_then(|label| serde_json::from_str::<Value>(label).ok())
        .filter(|label| label["pid"].as_u64() == Some(pid))
        .and_then(|label| {
            label["cwd"]
                .as_str()
                .filter(|cwd| !cwd.is_empty())
                .map(str::to_owned)
        });
    project.or_else(|| {
        (record["foreground"]["pid"].as_u64() == Some(pid))
            .then(|| {
                record["foreground"]["cwd"]
                    .as_str()
                    .filter(|cwd| !cwd.is_empty())
                    .map(str::to_owned)
            })
            .flatten()
    })
}

/// Remove the internal guest choice and add the flag used by all launch
/// transports. Core adds HERDR_GUEST=1 from this flag, including recovery.
pub(crate) fn prepare(
    args: &mut Value,
    relation: Option<&str>,
    caller_folder: Option<&str>,
    current_extension: bool,
) -> Result<(), &'static str> {
    let args = args.as_object_mut().ok_or(UNDETERMINED)?;
    let explicit = match args.remove("guest") {
        Some(Value::Bool(value)) => Some(value),
        Some(_) => return Err(UNDETERMINED),
        None => None,
    };
    let target = args.get("folder").and_then(Value::as_str);
    let existing = args
        .get("argv")
        .and_then(Value::as_array)
        .is_some_and(|argv| argv.iter().any(|arg| arg == GUEST_FLAG));
    let guest = if relation == Some("replica") {
        true
    } else if let Some(guest) = explicit {
        guest
    } else if existing {
        true
    } else if relation == Some("subagent") && current_extension {
        // Current orchestration forwards true; the Pi contract omits false.
        false
    } else if relation.is_none() {
        // A legacy boolean helper does not distinguish a replica from a subagent.
        return Err(UNDETERMINED);
    } else {
        folders_overlap(
            caller_folder.ok_or(UNDETERMINED)?,
            target.ok_or(UNDETERMINED)?,
        )
        .ok_or(UNDETERMINED)?
    };
    let argv = args
        .get_mut("argv")
        .and_then(Value::as_array_mut)
        .ok_or(UNDETERMINED)?;
    argv.retain(|arg| arg != GUEST_FLAG);
    if guest {
        argv.push(json!(GUEST_FLAG));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_folders_match_pi_relative_path_rule() {
        for (caller, target, expected) in [
            ("/repo", "/repo", true),
            ("/repo", "/repo/pkg/../other", true),
            ("/repo/pkg", "/repo", true),
            ("/repo", "/", true),
            ("/repo", "/repository", false),
            ("/repo", "/repo/..x", true),
            ("/mnt/c/Repo", "/mnt/c/Repo/work", true),
            ("/mnt/c/Repo", "/mnt/c/repo/work", false),
            (r"C:\Repo", r"c:\repo\pkg\..\worker", true),
            (r"C:\Repo", r"C:\Repository", false),
            (r"C:\Repo", r"D:\Repo", false),
            (r"\\server\share\repo", r"\\SERVER\SHARE\repo\work", true),
            (r"\\server\share\repo", r"\\server\other\repo", false),
        ] {
            assert_eq!(
                folders_overlap(caller, target),
                Some(expected),
                "{caller} {target}"
            );
        }
        assert_eq!(folders_overlap("/repo", ""), None);
        assert_eq!(folders_overlap(r"C:\repo", r"D:relative"), None);
    }

    #[test]
    fn caller_folder_must_belong_to_requesting_live_process() {
        let record = json!({"state":"live","pid":10,"cwd":"/old",
            "foreground":{"pid":20,"cwd":"/foreground"},
            "labels":{"herdr.project":json!({"pid":20,"cwd":"/project"}).to_string()}});
        assert_eq!(caller_folder(&record, 20).as_deref(), Some("/project"));
        assert_eq!(caller_folder(&record, 10), None);
        let mut no_label = record.clone();
        no_label["labels"] = json!({});
        assert_eq!(caller_folder(&no_label, 20).as_deref(), Some("/foreground"));
        no_label["state"] = json!("exited");
        assert_eq!(caller_folder(&no_label, 20), None);
    }

    #[test]
    fn helper_uses_explicit_guest_or_derives_it_from_the_launch_folder() {
        for (folder, explicit, relation, expected) in [
            ("/repo/pkg", None, "subagent", true),
            ("/elsewhere", None, "subagent", false),
            ("/repo/pkg", Some(false), "subagent", false),
            ("/elsewhere", Some(true), "subagent", true),
            ("/elsewhere", None, "replica", true),
            ("/elsewhere", Some(false), "replica", true),
        ] {
            let mut args = json!({"folder":folder,"argv":["pi"]});
            if let Some(explicit) = explicit {
                args["guest"] = json!(explicit);
            }
            prepare(&mut args, Some(relation), Some("/repo"), false).unwrap();
            assert!(args.get("guest").is_none());
            assert_eq!(
                args["argv"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|arg| arg == GUEST_FLAG),
                expected
            );
        }
        let mut current = json!({"folder":"/repo", "argv":["pi"]});
        prepare(&mut current, Some("subagent"), None, true).unwrap();
        assert_eq!(current["argv"], json!(["pi"]));
        let mut unknown = json!({"folder":"/repo", "argv":["pi"]});
        assert!(prepare(&mut unknown, Some("subagent"), None, false).is_err());
        let mut legacy_helper =
            json!({"folder":"/elsewhere", "argv":["pi", "--session", "/sessions/copy.jsonl"]});
        assert!(prepare(&mut legacy_helper, None, Some("/repo"), false).is_err());
        for mut args in [
            json!({"argv":["pi"]}),
            json!({"folder":"/repo", "argv":["pi"], "guest":"yes"}),
            json!({"folder":"D:relative", "argv":["pi"]}),
            json!({"folder":"/repo"}),
        ] {
            let caller = if args["folder"] == "D:relative" {
                "C:\\repo"
            } else {
                "/repo"
            };
            assert!(prepare(&mut args, Some("subagent"), Some(caller), false).is_err());
        }
        let mut already_guest = json!({"argv":["pi", "--herdr-guest"]});
        prepare(&mut already_guest, Some("subagent"), None, false).unwrap();
        assert_eq!(already_guest["argv"], json!(["pi", "--herdr-guest"]));
    }
}
