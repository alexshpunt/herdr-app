//! User-owned workflow profiles and machine-scoped Pi model catalogs.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static WRITES: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptMode {
    #[default]
    None,
    Append,
    Replace,
}

impl PromptMode {
    fn is_none(&self) -> bool { *self == Self::None }

    fn active(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Append => Some("append"),
            Self::Replace => Some("replace"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// When to use this profile; agents read it to choose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_model: Option<String>,
    pub thinking: String,
    #[serde(default, skip_serializing_if = "PromptMode::is_none")]
    pub system_prompt_mode: PromptMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    pub profiles: Vec<Profile>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            profiles: vec![
                Profile {
                    id: "feature".into(),
                    name: "Features".into(),
                    description: Some("New features and changes.".into()),
                    model: "anthropic/claude-opus-5-5".into(),
                    fallback_model: Some("openai-codex/gpt-6.1-sol".into()),
                    thinking: "high".into(),
                    system_prompt_mode: PromptMode::None,
                    system_prompt: None,
                },
                Profile {
                    id: "bug".into(),
                    name: "Bugs".into(),
                    description: Some("Bug fixes.".into()),
                    model: "anthropic/claude-sonnet-5-5".into(),
                    fallback_model: Some("openai-codex/gpt-6.1-terra".into()),
                    thinking: "high".into(),
                    system_prompt_mode: PromptMode::None,
                    system_prompt: None,
                },
            ],
        }
    }
}

/// Profile ids are lowercase kebab-case, such as `review` or `quick-fix`.
fn profile_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('-').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn model_id(model: &str) -> bool {
    model
        .split_once('/')
        .is_some_and(|(provider, id)| !provider.is_empty() && !id.is_empty())
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._:/@+-".contains(c))
}

fn thinking(value: &str) -> bool {
    matches!(
        value,
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh"
    )
}

fn validate(config: &Config) -> Result<(), String> {
    if config.version != 1 {
        return Err("Unsupported workflow configuration version".into());
    }
    let mut ids = std::collections::HashSet::new();
    for profile in &config.profiles {
        if profile.id.trim().is_empty()
            || profile.name.trim().is_empty()
            || !ids.insert(&profile.id)
        {
            return Err("Workflow profiles need unique ids and non-empty names".into());
        }
        if !model_id(&profile.model)
            || profile
                .fallback_model
                .as_deref()
                .is_some_and(|m| !model_id(m))
        {
            return Err(
                "A workflow model must be a provider/model id without whitespace or shell syntax"
                    .into(),
            );
        }
        if !thinking(&profile.thinking) {
            return Err("Unknown workflow thinking level".into());
        }
        if profile.system_prompt_mode.active().is_some()
            && profile.system_prompt.as_deref().is_none_or(|text| {
                text.chars().all(|ch| ch.is_whitespace() || ch == '\u{feff}')
            })
        {
            return Err("Enter a system prompt for Append or Replace.".into());
        }
    }
    Ok(())
}

fn load_at(path: &Path) -> Result<Config, String> {
    let config = match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|e| format!("Cannot read workflow.json: {e}"))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(format!("Cannot read workflow.json: {e}")),
    };
    validate(&config)?;
    Ok(config)
}

/// Apply the optional fields shared by workflow.set and workflow.add; `command` names the caller in errors.
fn apply(profile: &mut Profile, args: &Value, command: &str) -> Result<(), String> {
    if let Some(model) = args.get("model") {
        profile.model = model
            .as_str()
            .filter(|id| model_id(id))
            .ok_or_else(|| format!("{command} model must be provider/model"))?
            .into();
    }
    if let Some(name) = args.get("name") {
        profile.name = name
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| format!("{command} name must be a non-empty string"))?
            .into();
    }
    if let Some(description) = args.get("description") {
        profile.description = match description {
            Value::Null => None,
            Value::String(text) if text.trim().is_empty() => None,
            Value::String(text) => Some(text.trim().into()),
            _ => return Err(format!("{command} description must be a string, or null to clear it")),
        };
    }
    if let Some(fallback) = args.get("fallbackModel") {
        profile.fallback_model = match fallback {
            Value::Null => None,
            Value::String(id) if model_id(id) => Some(id.clone()),
            _ => {
                return Err(format!(
                    "{command} fallbackModel must be provider/model, or null to disable it"
                ))
            }
        };
    }
    if let Some(mode) = args.get("systemPromptMode") {
        profile.system_prompt_mode = match mode.as_str() {
            Some("none") => PromptMode::None,
            Some("append") => PromptMode::Append,
            Some("replace") => PromptMode::Replace,
            _ => return Err(format!("{command} systemPromptMode must be none, append, or replace")),
        };
    }
    if let Some(prompt) = args.get("systemPrompt") {
        profile.system_prompt = match prompt {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            _ => return Err(format!("{command} systemPrompt must be a string, or null to clear it")),
        };
    }
    if let Some(level) = args.get("thinking") {
        profile.thinking = level
            .as_str()
            .filter(|s| thinking(s))
            .ok_or_else(|| {
                format!("{command} thinking must be off, minimal, low, medium, high, or xhigh")
            })?
            .into();
    }
    Ok(())
}

fn save_error(error: std::io::Error) -> String {
    let reason = if error.kind() == std::io::ErrorKind::PermissionDenied {
        "access denied: "
    } else {
        ""
    };
    format!("Cannot save workflow.json: {reason}{error}")
}

/// Load, change and save the configuration under the write lock; nothing is written when `change` fails.
fn update_at(path: &Path, change: impl FnOnce(&mut Config) -> Result<(), String>) -> Result<Config, String> {
    let _guard = WRITES.lock().map_err(|e| e.to_string())?;
    let mut config = load_at(path)?;
    change(&mut config)?;
    validate(&config)?;
    std::fs::create_dir_all(
        path.parent()
            .ok_or("Workflow file needs a parent directory")?,
    )
    .map_err(save_error)?;
    let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())? + "\n";
    crate::persist::write_atomic(path, text).map_err(save_error)?;
    Ok(config)
}

fn profile_arg<'a>(args: &'a Value, command: &str) -> Result<&'a str, String> {
    args["profile"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("{command} needs profile"))
}

fn set_at(path: &Path, args: &Value) -> Result<Config, String> {
    let id = profile_arg(args, "workflow.set")?;
    update_at(path, |config| {
        let profile = config
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("No workflow profile {id:?}"))?;
        apply(profile, args, "workflow.set")
    })
}

fn add_at(path: &Path, args: &Value) -> Result<Config, String> {
    let id = args["id"]
        .as_str()
        .filter(|id| profile_id(id))
        .ok_or("workflow.add id must be lowercase kebab-case, such as review or quick-fix")?;
    if !args["name"].is_string() { return Err("workflow.add needs name".into()); }
    if !args["model"].is_string() { return Err("workflow.add needs model".into()); }
    update_at(path, |config| {
        if config.profiles.iter().any(|p| p.id == id) {
            return Err(format!("Workflow profile {id:?} already exists"));
        }
        let mut profile = Profile {
            id: id.into(),
            name: String::new(),
            description: None,
            model: String::new(),
            fallback_model: None,
            thinking: "high".into(),
            system_prompt_mode: PromptMode::None,
            system_prompt: None,
        };
        apply(&mut profile, args, "workflow.add")?;
        config.profiles.push(profile);
        Ok(())
    })
}

fn remove_at(path: &Path, args: &Value) -> Result<Config, String> {
    let id = profile_arg(args, "workflow.remove")?;
    update_at(path, |config| {
        let before = config.profiles.len();
        config.profiles.retain(|p| p.id != id);
        if config.profiles.len() == before { return Err(format!("No workflow profile {id:?}")); }
        Ok(())
    })
}

fn restore_defaults_at(path: &Path) -> Result<Config, String> {
    update_at(path, |config| {
        if !config.profiles.is_empty() {
            return Err("Workflow profiles are not empty".into());
        }
        config.profiles = Config::default().profiles;
        Ok(())
    })
}

fn config_path() -> std::path::PathBuf {
    crate::mods::app_dir().join("workflow.json")
}

/// Allow-list the metadata crossing the App command and agent bridge boundary.
fn metadata(profile: &Profile) -> Value {
    let mut value = json!({"id":profile.id, "name":profile.name, "model":profile.model, "thinking":profile.thinking});
    if let Some(description) = &profile.description { value["description"] = json!(description); }
    if let Some(fallback) = &profile.fallback_model { value["fallbackModel"] = json!(fallback); }
    value
}

pub fn command(action: &str, args: &Value, editor: bool) -> Result<Value, String> {
    command_at(&config_path(), action, args, editor)
}

fn command_at(path: &Path, action: &str, args: &Value, editor: bool) -> Result<Value, String> {
    if !editor && (args.get("systemPrompt").is_some() || args.get("systemPromptMode").is_some()) {
        return Err("Edit system prompts in Settings → Workflow.".into());
    }
    if !editor && matches!(action, "defaults" | "restore_defaults") {
        return Err("Workflow defaults are only available in Workflow settings".into());
    }
    let config = match action {
        "get" => load_at(path),
        "defaults" => Ok(Config::default()),
        "restore_defaults" => restore_defaults_at(path),
        "set" => set_at(path, args),
        "add" => add_at(path, args),
        "remove" => remove_at(path, args),
        _ => return Err("Unknown workflow action".into()),
    }?;
    if editor {
        serde_json::to_value(config).map_err(|e| e.to_string())
    } else {
        Ok(json!({"version":config.version, "profiles":config.profiles.iter().map(metadata).collect::<Vec<_>>()}))
    }
}

/// Read exactly one committed role for the whole launch, before doing any
/// target-side work. Neither its text nor its staging input leaves this call.
pub fn profile(id: &str) -> Result<Profile, String> {
    let config = load_at(&config_path())?;
    let ids = config.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ");
    config.profiles.into_iter().find(|p| p.id == id).ok_or_else(|| {
        let ids = if ids.is_empty() { "none; the user adds them in Herdr App's Workflow settings" } else { &ids };
        format!("Unknown workflow profile {id}. Current profiles: {ids}. Read herdr:profiles for what each is for.")
    })
}

fn stage(profile: &Profile, write: impl FnOnce(&[u8]) -> Result<String, String>) -> Result<Option<String>, String> {
    let Some(mode) = profile.system_prompt_mode.active() else { return Ok(None); };
    let text = profile.system_prompt.as_deref().ok_or("Missing workflow system prompt")?;
    let id = write(text.as_bytes())?;
    Ok(Some(format!("{mode}:{id}")))
}

pub const PROMPT_FLAG: &str = "--herdr-workflow-prompt";

pub fn snapshot(core: &crate::hc::Core, args: &Value) -> Result<Value, String> {
    let profile = profile(profile_arg(args, "workflow.snapshot")?)?;
    let target = match &args["machine"] {
        Value::Null => None,
        Value::String(machine) => Some(machine.as_str()).filter(|m| !m.is_empty()),
        _ => return Err("workflow.snapshot machine must be a string (empty for local)".into()),
    };
    let reference = stage(&profile, |bytes| {
        let runtime = crate::pi_install::launch(core, target)?;
        crate::pi_install::stage_workflow_prompt(core, target, &runtime[0], bytes)
    })?;
    let mut snapshot = metadata(&profile);
    if let Some(reference) = reference { snapshot["promptRef"] = json!(reference); }
    Ok(snapshot)
}

/// A caller with only a profile id (the Inbox) uses the same snapshot writer.
/// It has one launch attempt, preserving the Inbox's no-fallback behavior.
pub fn launch_args(core: &crate::hc::Core, target: Option<&str>, node: &str, id: &str) -> Result<Vec<String>, String> {
    let profile = profile(id)?;
    let reference = stage(&profile, |bytes| crate::pi_install::stage_workflow_prompt(core, target, node, bytes))?;
    let mut args = vec![
        "--model".into(), profile.model.clone(), "--thinking".into(), profile.thinking.clone(),
        "--herdr-workflow-model".into(), profile.model, "--herdr-workflow-thinking".into(), profile.thinking,
    ];
    if let Some(reference) = reference {
        args.extend([PROMPT_FLAG.into(), reference]);
    }
    Ok(args)
}

#[derive(Default)]
struct Catalog {
    value: Option<Value>,
    at: Option<Instant>,
    refreshing: bool,
}
static CATALOGS: OnceLock<Mutex<BTreeMap<Option<String>, Catalog>>> = OnceLock::new();

/// Return a cached snapshot immediately; remote execution never blocks the UI.
pub fn models<'a>(core: Arc<crate::hc::Core>, records: impl IntoIterator<Item = &'a Value>, machine: Option<&str>) -> Value {
    let key = machine.map(str::to_owned);
    let cache = CATALOGS.get_or_init(Mutex::default);
    let mut entries = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = entries.entry(key.clone()).or_default();
    let refresh = !entry.refreshing && entry.at.is_none_or(|at| at.elapsed() >= Duration::from_secs(30));
    let snapshot = entry.value.clone().unwrap_or_else(|| json!({"models":[], "source":"pi-settings"}));
    let loading = entry.value.is_none();
    if refresh { entry.refreshing = true; }
    drop(entries);
    if refresh {
        let failed_key = key.clone();
        if let Err(error) = std::thread::Builder::new().name("pi-model-catalog".into()).spawn(move || {
            let value = crate::pi_install::model_catalog(&core, key.as_deref())
                .unwrap_or_else(|error| json!({"models":[], "source":"pi-settings", "error":error}));
            let mut entries = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = entries.entry(key).or_default();
            entry.value = Some(value);
            entry.at = Some(Instant::now());
            entry.refreshing = false;
        }) {
            let mut entries = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = entries.entry(failed_key).or_default();
            entry.value = Some(json!({"models":[], "error":format!("Cannot start Pi model lookup: {error}")}));
            entry.at = Some(Instant::now());
            entry.refreshing = false;
        }
    }
    let mut result = merge_catalogs(snapshot, catalog(records, machine));
    result["loading"] = json!(loading);
    result
}

fn merge_catalogs(mut settings: Value, live: Value) -> Value {
    let mut models = BTreeMap::<String, Value>::new();
    for model in settings["models"].as_array().into_iter().flatten().chain(live["models"].as_array().into_iter().flatten()) {
        if let Some(id) = model["id"].as_str().filter(|id| model_id(id)) {
            models.entry(id.to_owned()).or_insert_with(|| model.clone());
        }
    }
    settings["models"] = json!(models.into_values().collect::<Vec<_>>());
    settings["machine"] = live["machine"].clone();
    settings["sessions"] = live["sessions"].clone();
    if live["sessions"].as_u64().unwrap_or(0) > 0 { settings["source"] = json!("pi-settings+live-pi"); }
    settings
}
/// Only the terminal's root or foreground Pi may publish its picker. Old labels
/// survive shell recovery, so labels alone never prove current availability.
pub fn catalog<'a>(records: impl IntoIterator<Item = &'a Value>, machine: Option<&str>) -> Value {
    let mut models = BTreeMap::<String, String>::new();
    let mut sessions = 0;
    for record in records {
        let Some(address) = record["address"].as_str() else {
            continue;
        };
        if address.split_once('/').map(|(m, _)| m) != machine || record["state"] != "live" {
            continue;
        }
        let Some(label) = record["labels"]["herdr.pi"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            continue;
        };
        if !crate::agents::current_pi(record) {
            continue;
        }
        sessions += 1;
        for model in label["models"].as_array().into_iter().flatten() {
            if let Some(id) = model["id"].as_str().filter(|s| model_id(s)) {
                models
                    .entry(id.to_owned())
                    .or_insert_with(|| model["name"].as_str().unwrap_or(id).to_owned());
            }
        }
    }
    let mut result = json!({ "machine": machine, "models": models.into_iter().map(|(id, name)| json!({"id":id,"name":name})).collect::<Vec<_>>(), "source": "live-pi", "sessions": sessions });
    if sessions == 0 {
        result["error"] = json!("No current Pi model catalog on this machine. Start or reload Pi in Herdr with the orchestration extension. The catalog updates automatically.");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch() -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!(
                "herdr-workflow-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("workflow.json")
    }

    #[test]
    fn workflow_editor_preserves_literal_prompt_and_public_commands_return_only_metadata() {
        let path = scratch();
        let body = "  --flags\nC:\\literal\\path\r\nquote: \"雪 ☃\"\n\n";
        let initial = command_at(&path, "get", &Value::Null, true).unwrap();
        assert!(initial["profiles"][0].get("systemPromptMode").is_none());
        assert!(!path.exists());
        let fields = json!({"profile":"feature", "systemPromptMode":"append", "systemPrompt":body});
        assert!(command_at(&path, "set", &fields, false).is_err());
        assert!(!path.exists());
        let saved = command_at(&path, "set", &fields, true).unwrap();
        assert_eq!(saved["profiles"][0]["systemPrompt"], body);
        let bytes = std::fs::read(&path).unwrap();
        for args in [
            json!({"profile":"feature","systemPrompt":" \t\r\n"}),
            json!({"profile":"feature","systemPrompt":null}),
            json!({"profile":"feature","systemPromptMode":"invalid"}),
        ] {
            assert!(command_at(&path, "set", &args, true).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        let public = command_at(&path, "get", &Value::Null, false).unwrap();
        let renamed = command_at(&path, "set", &json!({"profile":"feature","name":"Edited"}), false).unwrap();
        for reply in [public, renamed] {
            assert_eq!(reply["profiles"][0]["id"], "feature");
            assert!(reply["profiles"][0].get("systemPrompt").is_none());
            assert!(reply["profiles"][0].get("systemPromptMode").is_none());
        }
        let profile = load_at(&path).unwrap().profiles.remove(0);
        let ref_id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert_eq!(
            stage(&profile, |bytes| { assert_eq!(bytes, body.as_bytes()); Ok(ref_id.into()) }).unwrap(),
            Some(format!("append:{ref_id}"))
        );
        let off = json!({"profile":"feature","systemPromptMode":"none"});
        command_at(&path, "set", &off, true).unwrap();
        let profile = load_at(&path).unwrap().profiles.remove(0);
        assert_eq!(profile.system_prompt.as_deref(), Some(body));
        assert_eq!(stage(&profile, |_| panic!("None must not write a snapshot")).unwrap(), None);
        let replace = json!({"profile":"feature","systemPromptMode":"replace"});
        command_at(&path, "set", &replace, true).unwrap();
        let profile = load_at(&path).unwrap().profiles.remove(0);
        assert_eq!(
            stage(&profile, |bytes| { assert_eq!(bytes, body.as_bytes()); Ok(ref_id.into()) }).unwrap(),
            Some(format!("replace:{ref_id}"))
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn shipped_defaults_are_read_only_and_restore_only_an_empty_list() {
        let path = scratch();
        let defaults = command_at(&path, "defaults", &Value::Null, true).unwrap();
        assert_eq!(defaults, serde_json::to_value(Config::default()).unwrap());
        assert!(!path.exists());
        for action in ["defaults", "restore_defaults"] {
            assert!(command_at(&path, action, &Value::Null, false).is_err());
        }
        command_at(&path, "set", &json!({"profile":"feature", "name":"Edited"}), true).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(command_at(&path, "restore_defaults", &Value::Null, true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        for id in ["feature", "bug"] {
            command_at(&path, "remove", &json!({"profile":id}), true).unwrap();
        }
        assert_eq!(command_at(&path, "restore_defaults", &Value::Null, true).unwrap(), defaults);
        assert_eq!(load_at(&path).unwrap(), Config::default());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn profiles_persist_independently_and_null_removes_fallback() {
        let path = scratch();
        let original = load_at(&path).unwrap();
        assert_eq!(
            original
                .profiles
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["feature", "bug"]
        );
        let changed = set_at(
            &path,
            &json!({"profile":"feature", "model":"provider/new-model", "fallbackModel":null}),
        )
        .unwrap();
        assert_eq!(changed.profiles[0].model, "provider/new-model");
        assert_eq!(changed.profiles[0].fallback_model, None);
        assert_eq!(changed.profiles[1], original.profiles[1]);
        assert_eq!(load_at(&path).unwrap(), changed);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn thinking_levels_persist_without_changing_either_model_or_the_other_profile() {
        let path = scratch();
        let original = load_at(&path).unwrap();
        for level in ["off", "minimal", "low", "medium", "high", "xhigh"] {
            let changed = set_at(&path, &json!({
                "profile": "feature", "model": original.profiles[0].model, "thinking": level
            })).unwrap();
            assert_eq!(changed.profiles[0].thinking, level);
            assert_eq!(changed.profiles[0].model, original.profiles[0].model);
            assert_eq!(changed.profiles[0].fallback_model, original.profiles[0].fallback_model);
            assert_eq!(changed.profiles[1], original.profiles[1]);
            assert_eq!(load_at(&path).unwrap(), changed);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn updates_preserve_fallback_when_omitted_and_reject_invalid_input_without_writing() {
        let path = scratch();
        let changed = set_at(
            &path,
            &json!({"profile":"bug", "model":"provider/model:variant"}),
        )
        .unwrap();
        assert_eq!(
            changed.profiles[1].fallback_model.as_deref(),
            Some("openai-codex/gpt-6.1-terra")
        );
        for args in [
            json!({"profile":"bug", "model":"--flag"}),
            json!({"profile":"bug", "model":"provider/model;exit"}),
            json!({"profile":"bug", "model":3}),
            json!({"profile":"missing", "model":"provider/model"}),
            json!({"profile":"bug", "model":"provider/model", "thinking":"arbitrary"}),
            json!({"profile":"bug", "model":"provider/model", "fallbackModel":false}),
        ] {
            assert!(set_at(&path, &args).is_err());
            assert_eq!(load_at(&path).unwrap(), changed);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn future_profile_rows_survive_updates_to_existing_profiles() {
        let path = scratch();
        let mut config = Config::default();
        config.profiles.push(Profile {
            id: "review".into(),
            name: "Reviews".into(),
            description: None,
            model: "provider/reviewer".into(),
            fallback_model: None,
            thinking: "high".into(),
            system_prompt_mode: PromptMode::None,
            system_prompt: None,
        });
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        crate::persist::write_atomic(&path, serde_json::to_string(&config).unwrap()).unwrap();
        let changed = set_at(&path, &json!({"profile":"bug","model":"provider/fixer"})).unwrap();
        assert_eq!(changed.profiles[2], config.profiles[2]);
        assert_eq!(changed.profiles[1].model, "provider/fixer");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn profiles_are_added_with_defaults_and_removed_down_to_none() {
        let path = scratch();
        let added = add_at(&path, &json!({"id":"quick-fix", "name":" Quick fixes ", "model":"provider/fast"})).unwrap();
        let profile = added.profiles.last().unwrap();
        assert_eq!(
            (profile.id.as_str(), profile.name.as_str(), profile.model.as_str(), profile.thinking.as_str()),
            ("quick-fix", "Quick fixes", "provider/fast", "high")
        );
        assert_eq!((profile.description.as_ref(), profile.fallback_model.as_ref()), (None, None));
        let full = add_at(&path, &json!({
            "id":"review2", "name":"Reviews", "model":"provider/reviewer", "description":"Code review.",
            "fallbackModel":"provider/backup", "thinking":"xhigh"
        })).unwrap();
        let review = full.profiles.last().unwrap();
        assert_eq!(review.description.as_deref(), Some("Code review."));
        assert_eq!(review.fallback_model.as_deref(), Some("provider/backup"));
        assert_eq!(review.thinking, "xhigh");
        assert_eq!(load_at(&path).unwrap(), full);
        let removed = remove_at(&path, &json!({"profile":"feature"})).unwrap();
        assert_eq!(removed.profiles.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["bug", "quick-fix", "review2"]);
        for id in ["bug", "quick-fix", "review2"] { remove_at(&path, &json!({"profile":id})).unwrap(); }
        // The last profile can go too, and an empty table stays empty instead of returning to the defaults.
        assert!(load_at(&path).unwrap().profiles.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn invalid_additions_and_removals_change_nothing() {
        let path = scratch();
        let saved = set_at(&path, &json!({"profile":"bug", "model":"provider/fixer"})).unwrap();
        for args in [
            json!({"id":"feature", "name":"Again", "model":"provider/model"}),
            json!({"id":"Review", "name":"Reviews", "model":"provider/model"}),
            json!({"id":"quick_fix", "name":"Reviews", "model":"provider/model"}),
            json!({"id":"-review", "name":"Reviews", "model":"provider/model"}),
            json!({"id":"review--x", "name":"Reviews", "model":"provider/model"}),
            json!({"id":"review", "name":" ", "model":"provider/model"}),
            json!({"id":"review", "model":"provider/model"}),
            json!({"id":"review", "name":"Reviews"}),
            json!({"id":"review", "name":"Reviews", "model":"no-provider"}),
            json!({"id":"review", "name":"Reviews", "model":"provider/model", "thinking":"max"}),
            json!({"id":"review", "name":"Reviews", "model":"provider/model", "description":3}),
        ] {
            assert!(add_at(&path, &args).is_err(), "{args}");
            assert_eq!(load_at(&path).unwrap(), saved, "{args}");
        }
        for args in [json!({"profile":"missing"}), json!({})] {
            assert!(remove_at(&path, &args).is_err(), "{args}");
            assert_eq!(load_at(&path).unwrap(), saved);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn set_renames_and_describes_without_a_model_and_clears_descriptions() {
        let path = scratch();
        let original = load_at(&path).unwrap();
        let changed = set_at(&path, &json!({"profile":"bug", "name":"Fixes", "description":" Small fixes. "})).unwrap();
        assert_eq!((changed.profiles[1].name.as_str(), changed.profiles[1].description.as_deref()), ("Fixes", Some("Small fixes.")));
        assert_eq!(changed.profiles[1].model, original.profiles[1].model);
        assert_eq!(changed.profiles[0], original.profiles[0]);
        for clear in [json!(""), json!(null)] {
            set_at(&path, &json!({"profile":"bug", "description":"again"})).unwrap();
            let cleared = set_at(&path, &json!({"profile":"bug", "description":clear})).unwrap();
            assert_eq!(cleared.profiles[1].description, None);
            assert!(!std::fs::read_to_string(&path).unwrap().contains("\"description\": null"));
        }
        let saved = load_at(&path).unwrap();
        for args in [json!({"profile":"bug", "name":""}), json!({"profile":"bug", "name":null}), json!({"profile":"bug", "description":false})] {
            assert!(set_at(&path, &args).is_err(), "{args}");
            assert_eq!(load_at(&path).unwrap(), saved);
        }
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn editing_all_fields_round_trips_a_legacy_file_without_reordering_roles() {
        let path = scratch();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = json!({"version":1,"profiles":[
            {"id":"legacy-review","name":"Review","description":"When unsure","model":"provider/old","fallbackModel":"provider/spare","thinking":"low"},
            {"id":"build","name":"Build","model":"provider/build","thinking":"high"}
        ]});
        std::fs::write(&path, original.to_string()).unwrap();
        assert_eq!(serde_json::to_value(load_at(&path).unwrap()).unwrap(), original);
        let edited = set_at(&path, &json!({
            "profile":"legacy-review","name":"Quick review","description":"Check the diff",
            "model":"other/new","fallbackModel":"other/backup","thinking":"xhigh"
        })).unwrap();
        assert_eq!(edited, load_at(&path).unwrap());
        assert_eq!(serde_json::to_value(edited).unwrap(), json!({"version":1,"profiles":[
            {"id":"legacy-review","name":"Quick review","description":"Check the diff","model":"other/new","fallbackModel":"other/backup","thinking":"xhigh"},
            original["profiles"][1]
        ]}));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_errors_mark_permission_denials_without_relying_on_os_text() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            save_error(Error::new(ErrorKind::PermissionDenied, "system detail")),
            "Cannot save workflow.json: access denied: system detail",
        );
        assert_eq!(
            save_error(Error::new(ErrorKind::StorageFull, "system detail")),
            "Cannot save workflow.json: system detail",
        );
    }

    #[cfg(windows)]
    #[test]
    fn failed_replacement_preserves_the_saved_roles() {
        use std::os::windows::fs::OpenOptionsExt;

        let path = scratch();
        let original = set_at(&path, &json!({"profile":"bug","name":"Saved"})).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        // FILE_SHARE_READ allows load_at to read the file, but forbids replacing it.
        let hold = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        let change = json!({"profile":"bug","name":"Draft"});
        let error = set_at(&path, &change).unwrap_err();
        assert!(error.starts_with("Cannot save workflow.json: "), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(load_at(&path).unwrap(), original);
        drop(hold);
        assert_eq!(set_at(&path, &change).unwrap().profiles[1].name, "Draft");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn files_written_before_descriptions_keep_loading() {
        let path = scratch();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"version":1,"profiles":[{"id":"feature","name":"Features","model":"provider/a","thinking":"high"}]}"#).unwrap();
        let config = load_at(&path).unwrap();
        assert_eq!(config.profiles.len(), 1);
        assert_eq!(config.profiles[0].description, None);
        let described = set_at(&path, &json!({"profile":"feature", "description":"Features."})).unwrap();
        assert_eq!(serde_json::to_value(&described).unwrap()["profiles"][0]["description"], "Features.");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupted_configuration_is_not_overwritten() {
        let path = scratch();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{invalid").unwrap();
        assert!(load_at(&path).is_err());
        assert!(set_at(
            &path,
            &json!({"profile":"feature", "model":"provider/model"})
        )
        .is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{invalid");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn terminal(address: &str, pid: u64, owner: u64, model: &str) -> Value {
        json!({"address":address,"state":"live","foreground":{"pid":pid},"labels":{"herdr.pi":json!({"version":1,"pid":owner,"session":"test-session","models":[{"id":model,"name":model}]}).to_string()}})
    }

    #[test]
    fn catalogs_are_machine_scoped_and_require_a_live_matching_pi_process() {
        let mut ended = terminal("remote/t3", 8, 8, "provider/ended");
        ended["state"] = json!("finished");
        let records = vec![
            terminal("t1", 5, 5, "provider/local"),
            terminal("remote/t1", 6, 6, "provider/remote"),
            terminal("remote/t2", 7, 99, "provider/stale"),
            ended,
        ];
        assert_eq!(
            catalog(records.iter(), None)["models"],
            json!([{"id":"provider/local","name":"provider/local"}])
        );
        assert_eq!(
            catalog(records.iter(), Some("remote"))["models"],
            json!([{"id":"provider/remote","name":"provider/remote"}])
        );
        let missing = catalog(records.iter(), Some("elsewhere"));
        assert_eq!(missing["models"], json!([]));
        assert!(missing.get("error").is_some());
    }
}
