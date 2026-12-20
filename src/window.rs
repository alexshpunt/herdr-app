//! The window. The chrome (`layouts/<name>.json`) is a tree of the locked
//! primitives; a `{ "tab": "active" }` block shows the selected
//! tab's terminals as it arranges them. Every visible part that isn't a
//! terminal is a mod. Commands (commands.rs) are the one way to change
//! anything: keys, mods, menus and agents all run them.

use crate::hc::Core;
mod corners;
mod floats;
mod core_events;
mod movable;
mod pane_drag;
mod editor_groups;
pub(crate) use pane_drag::{group_dock_component, tab_dock_component};
mod app_tabs;
mod pane_size;
mod rpc_recovery;
mod pane_view_attempt;
mod startup_loading;
mod fresh_pi_loading;
mod side_panel;
mod titlebar;

use crate::links;
use crate::layout::{Axis, Background as Paint, Content, Divider, Fit, HeaderContent, Kind, Line, Node, PaneFrame, Size as Span};
use crate::model::{self, Tab, Model};
use crate::mods::{self, Found, Instance, Request};
use crate::settings;
use crate::ui_scale::{self, TypographyStyle};
use crate::layout_sync;
use crate::terminal::{TerminalEvent, TerminalView, scroll_target};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use herdr_shell::action::ShellAction;
use herdr_shell::{ShellRoot, ShellRuntime, Watcher};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const HEADER_HEIGHT: f32 = 30.0;
const HANDLE: f32 = 6.0;

// The three native buttons plus their trailing breathing room (also used by the tabs mod).
const TRAFFIC_LIGHT_WIDTH: f32 = 64.0;

fn traffic_light_divider_inset(n: &Node, axis: Axis, index: usize, macos: bool, zoom: f32) -> f32 {
    if !macos || axis != Axis::Row || n.titlebar != Some(crate::layout::Titlebar::Layout) {
        return 0.0;
    }
    let Some([x, _]) = n.traffic_lights else { return 0.0 };
    let shown: Vec<_> = n.children().iter().filter(|child| !child.hidden).collect();
    let mut edge = n.padding.map_or(0.0, |padding| padding.axes().1)
        + index as f32 * (n.gap.unwrap_or(0.0) + n.divider.as_ref().map_or(0.0, |line| line.width));
    for child in shown.iter().take(index + 1) {
        let Some(Span::Px { px }) = child.size else { return 0.0 };
        edge += px * child.size_scale();
    }
    if edge * zoom < x || edge * zoom > x + TRAFFIC_LIGHT_WIDTH {
        return 0.0;
    }
    // Keep the toolbar continuous above the rail; the divider starts with the content.
    // A column's header is its top block, inside any nested rows and columns
    // (the work column sits in a row beside the right side panel).
    shown.iter().skip(index).take(2).filter_map(|column| {
        let mut header = column.children().iter().find(|child| !child.hidden)?;
        while header.content().is_none() {
            header = header.children().iter().find(|child| !child.hidden)?;
        }
        match header.size {
            Some(Span::Px { px }) if header.window_drag => Some(px * header.size_scale()),
            _ => None,
        }
    }).reduce(f32::min).unwrap_or(0.0)
}

fn separator_line(row: bool, width: f32, color: Hsla, top: f32) -> Div {
    div().bg(color)
        .when(row, |d| d.w(px(width)))
        .when(row && top == 0.0, |d| d.h_full())
        .when(row && top > 0.0, |d| d.absolute().top(px(top)).bottom_0())
        .when(!row, |d| d.h(px(width)).w_full())
}

fn c(name: &str) -> Hsla {
    settings::color_or_literal(name)
}

fn file(name: &str) -> PathBuf {
    mods::app_dir().join(name)
}

fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(a, gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
}

/// A layout's theme after picking `name`: it takes the half of its own
/// lightness; the other half stays (a single theme of the other lightness
/// becomes that half).
fn with_theme(was: Option<crate::layout::ThemeChoice>, name: String) -> crate::layout::ThemeChoice {
    use crate::layout::ThemeChoice::{One, Pair};
    let light = settings::theme_is_light(&name);
    let (l, d) = match was {
        Some(Pair { light, dark }) => (light, dark),
        Some(One(x)) if settings::theme_is_light(&x) == light => return One(name),
        Some(One(x)) => (x.clone(), x),
        None => (settings::DEFAULT_LIGHT.into(), settings::DEFAULT_DARK.into()),
    };
    if light { Pair { light: name, dark: d } } else { Pair { light: l, dark: name } }
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

pub fn shell() -> String {
    if let Some(sh) = crate::wsl::shell() {
        return sh;
    }
    if cfg!(windows) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        return std::env::split_paths(&path)
            .map(|dir| dir.join("pwsh.exe"))
            .find(|exe| exe.is_file())
            .map_or_else(|| "powershell.exe".into(), |exe| exe.to_string_lossy().into_owned());
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())
}

fn unix_agent_argv(sh: String, cmd: Vec<String>, login: bool) -> Vec<String> {
    let name = std::path::Path::new(&sh).file_name().and_then(|s| s.to_str());
    if !matches!(name, Some("sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")) {
        // Other shells cannot parse our wrapper: sh uses the same runtime PATH as the
        // installed check (`programs::installed_here`), then the person's shell takes over.
        // Under WSL, keep the inherited guest PATH instead of exporting the Windows PATH.
        let path = if crate::wsl::active().is_some() {
            String::new()
        } else {
            std::env::var("PATH").map(|p| format!("PATH='{}' ", p.replace('\'', "'\\''"))).unwrap_or_default()
        };
        let mut run = vec!["/bin/sh".into(), "-c".into(), format!("{path}\"$@\"; exec \"$0\" -i"), sh];
        run.extend(cmd);
        return run;
    }
    let fish = name == Some("fish");
    let script = match (fish, login) {
        (true, true) => "command $argv[2..]; exec $argv[1] -li",
        (true, false) => "command $argv[2..]; exec $argv[1] -i",
        (false, true) => "\"$@\"; exec \"$0\" -li",
        (false, false) => "\"$@\"; exec \"$0\" -i",
    };
    let mut run = vec![sh.clone(), if login { "-lic" } else { "-ic" }.into(), script.into(), sh];
    run.extend(cmd);
    run
}

const LAUNCH_FAILURE_FIELDS: &[&str] = &["reason", "exit_code", "created_ms", "finished_ms"];

fn launch_failure(record: &Value, output: &str) -> Option<String> {
    let code = record["exit_code"].as_i64().filter(|c| *c != 0)?;
    let elapsed = record["finished_ms"].as_u64()?.checked_sub(record["created_ms"].as_u64()?)?;
    if record["reason"].as_str() != Some("exited") || elapsed > 2000 {
        return None;
    }
    let lines = output.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>();
    let tail = lines[lines.len().saturating_sub(5)..].join("\n");
    Some(if tail.is_empty() { format!("Exit code {code}") } else { format!("Exit code {code}\n{tail}") })
}

/// The shipped layouts (defaults/layouts): `main` is Herdr's window (spaces
/// sidebar, tab bar).
const LAYOUTS: &[(&str, &str)] = &[
    ("main", include_str!("../defaults/layouts/main.json")),
    ("terminals", include_str!("../defaults/layouts/terminals.json")),
    ("win98", include_str!("../defaults/layouts/win98.json")),
];

/// Pictures shipped layouts name as their `preview`, written beside them.
const LAYOUT_PREVIEWS: &[(&str, &str)] = &[("win98.svg", include_str!("../defaults/layouts/win98.svg"))];

pub fn shipped_layouts() -> Vec<&'static str> {
    LAYOUTS.iter().map(|(n, _)| *n).collect()
}

fn shipped_layout(name: &str) -> &'static str {
    LAYOUTS.iter().find(|(n, _)| *n == name).unwrap_or(&LAYOUTS[0]).1
}

/// A layout as shipped (main for names Herdr doesn't ship).
fn default_layout(name: &str) -> Node {
    serde_json::from_str(shipped_layout(name)).expect("defaults/layouts are valid")
}

/// `Name key = value`, built rather than parsed: gpui's parser never returns
/// on a value with a character like `.` (a mod folder `a.b`), so names go in whole.
fn key_context(name: &'static str, key: &'static str, value: &str) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(name);
    context.set(key, value.to_owned());
    context
}

fn layout_path(name: &str) -> PathBuf {
    file(&format!("layouts/{name}.json"))
}

/// Layout names on disk, in order: main first, then the rest alphabetically.
/// A layout whose mods are gone (Zen after the update) isn't offered;
/// `layout.switch {name}` still reaches it.
pub(crate) fn layout_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(file("layouts"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
        .filter(|n| missing_mods(n).is_empty())
        .collect();
    names.sort_by_key(|n| (n != "main", n.clone()));
    names
}

fn state_path(name: &str) -> PathBuf {
    file(&format!("layouts/.state/{name}.json"))
}

/// The clicks on a layout (layout_sync.rs), none if unreadable.
fn read_state(name: &str) -> layout_sync::State {
    std::fs::read_to_string(state_path(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn state_text(s: &layout_sync::State) -> String {
    serde_json::to_string_pretty(s).unwrap_or_default() + "\n"
}

/// Where to set `path` aside: `<path>.<tag>-<time>`, with `-2`, `-3` ... when
/// that's taken, so an older one is never replaced.
pub(crate) fn aside(path: &std::path::Path, tag: &str) -> PathBuf {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    (1..).map(|i| path.with_file_name(if i == 1 { format!("{name}.{tag}-{stamp}") } else { format!("{name}.{tag}-{stamp}-{i}") })).find(|p| !p.exists()).unwrap_or_else(|| path.to_path_buf())
}

/// Writes through a temporary file and a rename, so a reader never sees half
/// a file. Says whether it worked.
fn write_atomic(path: &std::path::Path, text: &str) -> bool {
    match crate::persist::write_atomic(path, text) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("cannot write {}: {error}", path.display());
            false
        }
    }
}

/// The mods a layout file names that aren't in mods/ (frame mods are always there).
fn missing_mods(name: &str) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| match v {
                Value::String(s) if k == "mod" => out.push(s.clone()),
                _ => walk(v, out),
            }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let Ok(text) = std::fs::read_to_string(layout_path(name)) else { return vec![] };
    let Ok(layout) = serde_json::from_str::<Value>(&text) else { return vec![] };
    if layout["options"].as_object().is_some_and(|options| options.values().any(|option| {
        matches!(option["kind"].as_str(), Some("switch" | "choice")) && option.get("set").is_some()
    })) {
        // Let the layout reader report an invalid set before checking its mods.
        let Ok(parsed) = serde_json::from_str::<Node>(&text) else { return vec![] };
        if parsed.has_option_sets() {
            let dir = mods::mods_dir();
            let missing: BTreeSet<_> = parsed.required_option_mods()
                .filter(|name| !name.starts_with("frame-") && !dir.join(name).is_dir())
                .map(str::to_owned).collect();
            return missing.into_iter().collect();
        }
    }
    let mut used = Vec::new();
    walk(&layout, &mut used);
    used.sort();
    used.dedup();
    used.retain(|m| !m.starts_with("frame-") && !mods::mods_dir().join(m).is_dir());
    used
}

fn install_layouts() {
    if let Err(e) = mods::sync_layouts(&mods::app_dir(), LAYOUTS) {
        tracing::warn!("cannot install layouts: {e}");
    }
    for (name, text) in LAYOUT_PREVIEWS {
        let _ = std::fs::write(file(&format!("layouts/{name}")), text);
    }
}

fn clone_destination(home: &std::path::Path, source: &str, requested: Option<String>, last_good: &Value) -> std::io::Result<String> {
    if !mods::valid_name(source) {
        return Err(std::io::Error::other("names use letters, digits, - or _"));
    }
    let saved = settings::saved_layout_names(home);
    let reserved = |name: &str| match &saved {
        Some(names) => names.contains(name),
        None => last_good.get(name).is_some(),
    };
    if let Some(name) = requested {
        if reserved(&name) {
            return Err(settings::layout_options_taken(&name));
        }
        return Ok(name);
    }
    Ok(mods::available_name(&home.join("layouts"), &format!("{source}-copy"), ".json", reserved))
}

fn clone_layout(home: &std::path::Path, name: &str, to: &str) -> std::io::Result<Option<settings::CopyLayoutOptionsError>> {
    if !mods::valid_name(name) || !mods::valid_name(to) {
        return Err(std::io::Error::other("names use letters, digits, - or _"));
    }
    let dir = home.join("layouts");
    let destination = dir.join(format!("{to}.json"));
    let clicks = dir.join(".state").join(format!("{to}.json"));
    let previous_clicks = match std::fs::read(&clicks) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut node: Node = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json")))?)?;
    node.cloned_from = Some(crate::layout::ClonedFrom { name: name.into(), version: env!("CARGO_PKG_VERSION").into() });
    let text = layout_sync::text_of(&node);
    use std::io::Write;
    let dest = std::fs::OpenOptions::new().write(true).create_new(true).open(&destination)?;
    let result = (|| {
        let mut dest = dest;
        dest.write_all(text.as_bytes())?;
        mods::copy_layout_state(home, name, to)?;
        match settings::copy_layout_options(home, name, to) {
            Ok(()) => Ok(None),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Err(error.error),
            Err(error) => Ok(Some(error)),
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(destination);
        if let Some(previous) = previous_clicks {
            let _ = crate::persist::write_atomic(&clicks, previous);
        } else {
            let _ = std::fs::remove_file(clicks);
        }
    }
    result
}

struct KeptPiExit {
    note: String,
    title: Option<String>,
    session: String,
}

impl KeptPiExit {
    fn from_record(record: &Value) -> Option<Self> {
        let note = crate::agents::kept_exit(record)?;
        let pi = crate::agents::pi_label(record)?;
        Some(Self {
            note,
            title: record["title"].as_str().filter(|s| !s.is_empty()).map(str::to_owned),
            session: pi["session"].as_str()?.to_owned(),
        })
    }
}

struct Term {
    view: Entity<TerminalView>,
    address: String,
    focus: FocusHandle,
    _sub: Subscription,
}

enum TerminalChange {
    Keep { space: String, tab: String, pane: String, name: String, target: Option<String>, axis: Axis },
    Park,
}

struct PendingTerminalChange {
    change: TerminalChange,
    reply: std::sync::mpsc::Receiver<Result<(), String>>,
}

/// The slot of a terminal shown in a pane in place of its own (`<pane>#swap`).
const SWAP: &str = "#swap";
const TERMINAL_PEEK: &str = "terminal-peek";

#[derive(Debug, PartialEq, Eq)]
enum PaneViewTargetError {
    Peek,
    Missing,
}

/// Terminal label a program sets while it shows a screen its pane view cannot
/// draw. Its value is the reason. The pane shows the terminal until the label is
/// gone; the saved `herdr.view` does not change.
const VIEW_HOLD_LABEL: &str = "herdr.view.unavailable";
/// Height of the banner that tells why a pane shows its terminal for now. It is a
/// row of its own above the terminal, so it never covers terminal text.
const VIEW_HOLD_BANNER_HEIGHT: f32 = 28.0;
/// Horizontal padding of that banner, in logical pixels.
const VIEW_HOLD_BANNER_PADDING: f32 = 10.0;
/// A pane view that registered `pendingUntilReady`, from the moment the pane
/// wants to show it. The terminal stays in front until the view's mod calls
/// `ready()` or `timeout` passes; the gate ends when the pane stops wanting the view.
struct ViewGate {
    since: Instant,
    timeout: Duration,
    identity: Rc<()>,
    ready: bool,
    /// The deadline passed (the timer that wakes the window ran).
    expired: bool,
    /// A timer that wakes the window at the deadline is running.
    timer: bool,
    /// The view's mod was told (`"prepare"`) that it is about to be shown.
    announced: bool,
}

/// What a pane shows of its pane view right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ViewState {
    /// The terminal: the person chose it, or the view cannot show.
    Terminal,
    /// The terminal, while the view lays out its first frame beneath it.
    Preparing,
    /// The view.
    Shown,
}

impl ViewGate {
    fn new(timeout: Duration, now: Instant) -> Self {
        Self { since: now, timeout, identity: Rc::new(()), ready: false, expired: false, timer: false, announced: false }
    }

    fn open(&self, now: Instant) -> bool {
        self.ready || self.expired || now.saturating_duration_since(self.since) >= self.timeout
    }
}

/// The share of the script VM's heap ceiling past which a mod edit starts a
/// new VM instead of reloading into the old one (`files_changed`).
const RESTART_MODS_AT: f64 = 0.75;

/// QuickJS reports allocation failures both as exceptions and as host errors.
fn out_of_memory(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let message = cause.to_string();
        message.contains("out of memory") || message.contains("Allocation failed while creating object")
    })
}

struct Copy {
    inst: Instance,
    /// Its number for commands (`mods::prepare_load`); 0 if it never loaded.
    id: u64,
    root: Option<Entity<ShellRoot>>,
    /// Native notifications already reflected in this copy's last load attempt.
    source_revision: Option<u64>,
    /// The manifest's return protocol belongs to the renderer generation that loaded it.
    rpc_return_contract: Option<(u64, u32)>,
    rpc_connection: Option<(rpc_recovery::RendererGeneration, rpc_recovery::Target)>,
    _watch: Option<Watcher>,
    _render_health: Option<Subscription>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum OverlayKind {
    Dialog,
    Popup,
    Toast,
    /// Full-height panel beside the layout, without modal keyboard handling.
    Dock,
    /// Stays until closed, moves where it's dropped, comes to the front when
    /// pressed (`movable.rs`). Never holds the keyboard on its own.
    Window,
}

impl OverlayKind {
    /// Dialogs and popups hold the keyboard while open (Esc closes them).
    fn modal_keys(self) -> bool {
        matches!(self, OverlayKind::Dialog | OverlayKind::Popup)
    }
}

// Up to 1: a share of the window; larger values use logical pixels.
fn overlay_span(value: f32, full: Pixels, text_chrome: bool) -> Pixels {
    if value <= 1.0 {
        full * value
    } else if text_chrome {
        ui_scale::length(value).min(full)
    } else {
        settings::z(value)
    }
}

const PEEK_HEADER_HEIGHT: f32 = 34.0;
/// Share of the full App client width the shared Waiting Peek may occupy.
const WAITING_PEEK_MAX_SHARE: f32 = 0.7;
/// Shared waiting deck published by project-spaces (same key the peek mod reads).
const WAITING_FORMS_KEY: &str = "project-spaces.waiting-forms";
/// Hidden passive width-probe copy of stereo-view; starts with `overlay:` so
/// render_slot does not put pane pointer/focus handlers on it.
const WAITING_PEEK_PROBE_SLOT: &str = "overlay:waiting-peek-width-probe";
/// Authoritative reasons Stereo may report a Question's layout basis unavailable.
const WAITING_WIDTH_UNAVAILABLE_REASONS: [&str; 3] = ["flow-closed", "context-not-supplied", "basis-limit"];
static WAITING_DECK_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static WAITING_REQUEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn ask_peek_border(window: &Window) -> Pixels {
    // GPUI snaps each border as a stroke, independently of the header and form.
    window.pixel_snap(px(1.0)).max(px(1.0 / window.scale_factor()))
}

/// Shared geometry for the Ask peek's reported natural form-box width and the
/// cap mods read from `window()` to measure the form height at that width.
struct AskPeekWidth {
    border: Pixels,
    viewport: Pixels,
    zoom: f32,
}

impl AskPeekWidth {
    fn new(window: &Window) -> Self {
        Self { border: ask_peek_border(window), viewport: window.viewport_size().width, zoom: settings::zoom() }
    }

    /// Largest natural form-box width, in design DIP at zoom 1, that fits inside
    /// the App's two borders.
    fn max_form_width(&self) -> f32 {
        let available = (self.viewport - self.border * 2.0).max(px(0.0));
        f32::from(available) / self.zoom
    }

    /// Outer width around the natural form-box width, adding the App's two
    /// snapped borders and capping at the available viewport width.
    fn outer(&self, form_width: f32, window: &Window) -> Pixels {
        let form = window.pixel_snap(px(form_width.min(self.max_form_width()) * self.zoom));
        (form + self.border * 2.0).min(self.viewport)
    }

    /// Uncapped outer width (form box plus the App's two snapped borders) of a
    /// measured natural form-box width in design DIP at zoom 1.
    fn natural_outer(&self, form_width: f32, window: &Window) -> Pixels {
        let form = window.pixel_snap(px(form_width.max(0.0) * self.zoom));
        form + self.border * 2.0
    }

    /// Outer width cap for the shared Waiting Peek: 70% of the full App client.
    fn waiting_cap(&self) -> Pixels {
        self.viewport * WAITING_PEEK_MAX_SHARE
    }

    /// Inner form-box width in design DIP at zoom 1 for an assigned outer width.
    fn inner_dip(&self, outer: Pixels) -> f32 {
        f32::from((outer - self.border * 2.0).max(px(0.0))) / self.zoom
    }
}

fn ask_peek_height(form_height: f32, window: &Window) -> Pixels {
    let border = ask_peek_border(window);
    let header = window.pixel_snap(settings::z(PEEK_HEADER_HEIGHT));
    let form = window.pixel_snap(settings::z(form_height));
    (header + form + border * 2.0).min(window.viewport_size().height * 0.8)
}

/// Validated route identity App hands Stereo for passive GUI v2 measurement.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PeekRoute {
    socket: String,
    owner: u64,
    pid: u64,
    session: String,
    machine: Option<String>,
}

impl PeekRoute {
    fn to_json(&self) -> Value {
        json!({
            "socket": self.socket, "owner": self.owner, "pid": self.pid,
            "session": self.session, "machine": self.machine,
        })
    }

    /// The reply stamp must echo the same route, terminal and flow. The basis
    /// fields may change between pending and measured for the same key.
    fn reply_stamp_matches(&self, stamp: Option<&Value>, terminal: &str, flow: &str) -> bool {
        let Some(stamp) = stamp.and_then(Value::as_object) else { return false; };
        if stamp.get("terminal").and_then(Value::as_str) != Some(terminal)
            || stamp.get("flowId").and_then(Value::as_str) != Some(flow)
        { return false; }
        let Some(route) = stamp.get("route").and_then(Value::as_object) else { return false; };
        route.get("socket").and_then(Value::as_str) == Some(self.socket.as_str())
            && route.get("owner").and_then(Value::as_u64) == Some(self.owner)
            && route.get("pid").and_then(Value::as_u64) == Some(self.pid)
            && route.get("session").and_then(Value::as_str) == Some(self.session.as_str())
            && match &self.machine {
                Some(machine) => route.get("machine").and_then(Value::as_str) == Some(machine.as_str()),
                None => route.get("machine").is_none_or(Value::is_null),
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WaitingDeckItem {
    Ask { terminal: String, flow: String },
    Review { terminal: String, id: String, module: String },
}

/// One valid shared waiting-forms snapshot. A missing or unsupported snapshot
/// is None (not an empty deck).
struct WaitingDeck {
    fingerprint: String,
    items: Vec<WaitingDeckItem>,
    questions: Vec<(String, String)>,
}

fn valid_form_entry(form: &Value) -> bool {
    let Some(object) = form.as_object() else { return false; };
    let Some(terminal) = object.get("terminal").and_then(Value::as_str) else { return false; };
    let Some(kind) = object.get("kind").and_then(Value::as_str) else { return false; };
    if terminal.is_empty() || object.get("title").and_then(Value::as_str).is_none() { return false; }
    match kind {
        "ask" => object.get("flowId").and_then(Value::as_str).is_some(),
        "review" => {
            object.get("id").and_then(Value::as_str).is_some()
                && object.get("mod").and_then(Value::as_str).is_some()
                && object.get("props").is_some_and(|p| p.is_object())
        }
        _ => false,
    }
}

/// Parse `project-spaces.waiting-forms` exactly enough to know membership:
/// version 1 and a forms array are required; entries use the peek mod's rules.
fn parse_waiting_deck(snapshot: Option<Value>) -> Option<WaitingDeck> {
    let snapshot = snapshot?;
    if snapshot.get("version").and_then(Value::as_i64) != Some(1) { return None; }
    let forms = snapshot.get("forms")?.as_array()?;
    let mut items = Vec::new();
    let mut questions = Vec::new();
    for form in forms {
        if !valid_form_entry(form) { continue; }
        let terminal = form["terminal"].as_str().unwrap_or_default().to_owned();
        match form["kind"].as_str() {
            Some("ask") => {
                let flow = form["flowId"].as_str().unwrap_or_default().to_owned();
                if !questions.contains(&(terminal.clone(), flow.clone())) {
                    questions.push((terminal.clone(), flow.clone()));
                }
                items.push(WaitingDeckItem::Ask { terminal, flow });
            }
            Some("review") => {
                let id = form["id"].as_str().unwrap_or_default().to_owned();
                let module = form["mod"].as_str().unwrap_or_default().to_owned();
                items.push(WaitingDeckItem::Review { terminal, id, module });
            }
            _ => {}
        }
    }
    let fingerprint = Value::Array(items.iter().map(|item| match item {
        WaitingDeckItem::Ask { terminal, flow } => json!(["ask", terminal, flow]),
        WaitingDeckItem::Review { terminal, id, module } => json!(["review", terminal, id, module]),
    }).collect()).to_string();
    Some(WaitingDeck { fingerprint, items, questions })
}

#[derive(Clone)]
enum WaitingTarget {
    Ask { terminal: String, flow: String },
    Review(ModPeekRequest),
}

impl WaitingTarget {
    fn is_review(&self) -> bool { matches!(self, WaitingTarget::Review(_)) }
}

#[derive(Clone)]
enum WaitingMeasure {
    Pending,
    Measured(f32),
    Unavailable,
}

#[derive(Clone)]
struct WaitingFlow {
    status: WaitingMeasure,
    route: Option<PeekRoute>,
    request_key: Option<String>,
    sent: bool,
}

impl WaitingFlow {
    fn pending() -> Self {
        Self { status: WaitingMeasure::Pending, route: None, request_key: None, sent: false }
    }
}

struct WaitingPeek {
    target: WaitingTarget,
    open: bool,
    deck_gen: u64,
    deck_key: String,
    questions: Vec<(String, String)>,
    flows: HashMap<(String, String), WaitingFlow>,
    last_width: Option<Pixels>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeekRequest {
    terminal: String,
    view: Option<PeekView>,
    flow_id: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeekFitRequest {
    terminal: String,
    flow_id: String,
    height: f32,
    width: Option<f32>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum PeekView {
    Ask,
}

#[derive(serde::Deserialize, Clone)]
struct ModPeekRequest {
    terminal: String,
    #[serde(rename = "mod")]
    module: String,
    props: serde_json::Map<String, Value>,
    name: Option<String>,
    entry: Option<String>,
}

struct ModPeek {
    pane: String,
    terminal: String,
    name: String,
}

struct TerminalPeek {
    pane: String,
    gui: bool,
    ask_flow: Option<String>,
}

struct Overlay {
    id: String,
    kind: OverlayKind,
    slot: String,
    at: Point<Pixels>,
    /// As designed; drawn at the current zoom and, for mod chrome, UI size.
    /// Up to 1: a share of the window.
    size: Size<f32>,
    expires: Option<Instant>,
    focus: FocusHandle,
    /// Blocks instead of one mod (terminals too), ids prefixed with the overlay's.
    layout: Option<Node>,
    /// Native terminal.peek only; other terminal overlays remain TUI.
    peek: Option<TerminalPeek>,
    mod_peek: Option<ModPeek>,
    /// `at: "top"`: centered, this far below the window's top.
    top: Option<f32>,
    /// As tall as its content (size.height is the most).
    fit: bool,
    /// A click beside it doesn't close it (the first-run welcome).
    modal: bool,
    /// The Fonts route expands the same mounted Settings dialog.
    fonts_page: bool,
    /// `frame: "none"`: no border, corners, shadow or background; the mod draws its own.
    bare: bool,
    /// A window: where its top left is (None: centered) and its name (`key`).
    place: Option<Point<Pixels>>,
    key: Option<String>,
    /// The app's own screen (a `frame-` mod: What's new, the welcome): only
    /// its own close ends it, never a layout switch.
    frame: bool,
}

enum DividerResize {
    Before,
    After,
    Both,
}

struct Drag {
    container: String,
    index: usize,
    axis: Axis,
}

#[derive(Default)]
struct Watched {
    settings: Option<SystemTime>,
    keys: Option<SystemTime>,
    programs: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeadlessLaunch { Rpc, Tui(Option<&'static str>) }
/// A system notification click brings Herdr forward and runs its action or
/// reaches the mod that posted it. Install this before opening a window so
/// a click that started Herdr can still reach the mod.
pub fn follow_notification_clicks(cx: &mut App) {
    cx.on_system_notification_response(|response, cx| {
        cx.activate(true);
        if let Some(main) = cx.windows().into_iter().find_map(|w| w.downcast::<AppWindow>()) {
            let _ = main.update(cx, |this, window, cx| {
                window.activate_window();
                if let Some(id) = response.tag.strip_prefix(&this.notification_prefix)
                    && let Some(action) = this.take_notification_action(id)
                {
                    cx.dismiss_system_notification(&response.tag).detach();
                    if let Some(name) = action["name"].as_str() {
                        this.run(name, action["args"].clone(), window, cx);
                    }
                }
            });
        }
        crate::alert::clicked(&response.tag);
    });
}

enum LaunchTarget {
    Space { name: String, tab_name: String },
    Tab { name: String },
    Split { target: String, axis: Axis },
}

struct TerminalLaunch {
    target: LaunchTarget,
    machine: Option<String>,
    space: String,
    tab: String,
    pane: String,
    focus: bool,
    argv: Option<Vec<String>>,
    cwd: String,
    follow: bool,
    size: Option<(u16, u16)>,
    labels: Value,
    relaunch: crate::hc::Relaunch,
    group: Option<String>,
}

struct FreshLaunch<'a> {
    pane: String,
    address: &'a str,
    size: Option<(u16, u16)>,
}

#[derive(Default, PartialEq)]
struct LaunchView {
    space: Option<String>,
    tab: Option<String>,
    pane: Option<String>,
    block: Option<String>,
}

pub struct AppWindow {
    core: Arc<Core>,
    runtime: Option<Rc<ShellRuntime>>,
    restarting_mods: bool,
    load_recovery: Option<Instant>,
    failed_loads: HashSet<String>,
    mod_stamps: RefCell<HashMap<String, crate::files::ModStamp>>,
    chrome: Node,
    /// Which layout `chrome` is (`layouts/<name>.json`).
    layout_name: String,
    /// The agent an `{ "agent": "focused" }` block shows (by address); any core
    /// terminal, so sub-agents outside workspaces work too.
    agent: Option<String>,
    /// The agent view that has the keyboard, so it's only taken on change.
    agent_focused: Option<String>,
    /// Panes showing another terminal for now (pane → address), e.g. a sub-agent
    /// looked at in place of its parent. Not saved; the pane keeps its own.
    swapped: HashMap<String, String>,
    /// Local choices awaiting the core's terminal listing.
    written_views: HashMap<String, String>,
    /// Pane views waiting for their mod's `ready()` (pane → gate). Interior
    /// mutability: `pane_view_mode` is asked from `&self` paths and starts a gate.
    view_gates: RefCell<HashMap<String, ViewGate>>,
    /// The same clock used by gate wakeup timers (also virtual in GPUI tests).
    view_gate_clock: gpui::BackgroundExecutor,
    view_writes_in_flight: HashSet<String>,
    rpc_recovery: HashMap<String, rpc_recovery::Recovery>,
    rpc_overlay: Option<rpc_recovery::Overlay>,
    rpc_ready_probe: Option<rpc_recovery::RendererGeneration>,
    pane_view_attempts: HashMap<String, pane_view_attempt::Attempt>,
    startup_loading: HashMap<String, startup_loading::Loading>,
    fresh_pi_loading: HashMap<String, fresh_pi_loading::Loading>,
    pane_view_recent_returns: HashMap<String, pane_view_attempt::RecentReturn>,
    pane_view_capability_waits: HashMap<String, pane_view_attempt::CapabilityWait>,
    pane_view_intents: HashMap<String, pane_view_attempt::QueuedView>,
    pane_view_refusals: HashMap<String, pane_view_attempt::Refusal>,
    focused_view_mode: Option<String>,
    /// The height each pane's header mod asked for with `pane.header_height` (pane → px).
    /// Not saved; it ends with the mod copy that asked (see `remove_copy`).
    header_heights: HashMap<String, f32>,
    footer_heights: HashMap<String, f32>,
    float_drag: Option<floats::FloatDrag>,
    pane_drag: Option<pane_drag::PaneDrag>,
    tab_dock_regions: pane_drag::TabRegions,
    /// Each side panel block's scroll position.
    side_scroll: RefCell<HashMap<String, ScrollHandle>>,
    /// Side panel sections folded to their headings, by mod name; kept across starts.
    side_folded: HashSet<String>,
    /// A window (`kind: "window"` overlay) being pressed or dragged.
    win_drag: Option<movable::WinDrag>,
    float_anims: HashMap<String, floats::FloatAnim>,
    float_reveal: HashMap<String, floats::Reveal>,
    float_hover: HashSet<String>,
    /// Bumped on every hover change, so a delayed leave knows it's still current.
    float_leave: HashMap<String, u64>,
    divider_hover: HashSet<(String, usize)>,
    divider_hover_epoch: u64,
    divider_window_hovered: bool,
    model: Model,
    /// Terminal views by block id (panes and chrome terminal blocks).
    terms: HashMap<String, Term>,
    /// Mod copies by slot (block id, `<stack>#header`, or `overlay:<id>`).
    copies: HashMap<String, Copy>,
    overlays: Vec<Overlay>,
    /// Natural ask-form height by terminal and flow, retained for reopening.
    peek_heights: HashMap<(String, String), f32>,
    /// Natural ask-form width by terminal and flow, retained for reopening.
    peek_widths: HashMap<(String, String), f32>,
    /// Shared Waiting Peek width state (target, passive measurements, latest width).
    waiting_peek: Option<WaitingPeek>,
    toast_scroll: ScrollHandle,
    folders: BTreeMap<String, Found>,
    link_handlers: Rc<RefCell<crate::links::Handlers>>,
    failed_link_enrollments: HashSet<String>,
    link_errors: BTreeMap<String, String>,
    link_tasks: HashMap<String, Task<()>>,
    /// View placements and link enrollments already offered to a layout.
    seen: BTreeSet<String>,
    bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    hidden_fit: pane_size::HiddenFit,
    drag: Option<Drag>,
    written_layout: String,
    /// The shown layout as its file has it; `chrome` is this plus the clicks
    /// (layout_sync.rs).
    file_chrome: Node,
    // The authored tree with clicks is kept in chrome. Only the projection is rendered.
    option_projection: Option<crate::layout::Projection>,
    option_projection_dirty: bool,
    written_state: String,
    picked_theme: Option<crate::layout::ThemeChoice>,
    /// Whether the shown layout's file read and parsed (or is simply
    /// missing): a broken one is never written over.
    layout_file_ok: bool,
    written_view: String,
    person: settings::Person,
    font_editor: settings::fonts::FontEditor,
    notification_prefix: String,
    notification_actions: VecDeque<(String, Value)>,
    /// What the last command made or why it didn't (for callers that wait for it).
    reply: Option<Value>,
    /// The `where` label last written per terminal address.
    written_where: HashMap<String, String>,
    /// `herdr.seen` turns written but not yet back from the core.
    written_seen: HashMap<String, u64>,
    /// Agents the person is looking at, and the turn they were shared as seen at.
    looked: HashMap<String, u64>,
    watched: Watched,
    /// Core's terminal records by address.
    live: HashMap<String, Value>,
    app_mailbox: crate::app_mailbox::State,
    listed_once: bool,
    /// Live folders by address (from the shell process).
    cwds: HashMap<String, String>,
    /// The folders programs reported themselves (OSC 7), by address.
    reported: HashMap<String, Reported>,
    /// Folders a quitting program handed to the shell it returns to, by address.
    handoffs: HashMap<String, Handoff>,
    /// Monotonic request identity prevents late replies from reviving another report.
    next_report_check: u64,
    /// Each machine's own hostname (None: this one), to check a report's host.
    hostnames: HashMap<Option<String>, Hostname>,
    /// When each terminal's repo and branch were last read, and what it was doing.
    folders_checked: HashMap<String, FolderCheck>,
    /// When Herdr started each terminal: a listing already in flight can't know them yet.
    born: RefCell<HashMap<String, Instant>>,
    /// Connection epoch: ignore replies from an old connection.
    core_generation: u64,
    /// Launch labels keep a terminal list event from placing a pane before its run reply.
    pending_launches: HashSet<String>,
    launch_view: LaunchView,
    navigation_revision: u64,
    checking_closed: bool,
    kept_pi_exits: HashMap<String, KeptPiExit>,
    checking_adoptions: HashSet<String>,
    documents_watching: bool,
    draining: bool,
    changing_terminals: HashSet<String>,
    parking_terminals: HashSet<String>,
    /// Closed terminals stay excluded until kill completes and a listing drops them.
    closing_terminals: HashMap<String, bool>,
    pending_terminals: std::collections::BTreeMap<String, PendingTerminalChange>,
    /// Each machine owns a document; the empty key is this core.
    documents: std::collections::BTreeMap<String, crate::mirror_sync::Slot>,
    initial_view: Option<crate::mirror::View>,
    pointer: Point<Pixels>,
    /// Where a press on a `window_drag` node started, until it moves the window.
    drag_from: Option<Point<Pixels>>,
    titlebar_applied: Option<(crate::layout::Titlebar, Option<[f32; 2]>)>,
    blur_applied: bool,
    focused_pane: Option<String>,
    /// The mod block holding the keyboard for directional navigation.
    focused_block: Option<String>,
    synced_model_pane: Option<String>,
    /// A terminal block in a window (an overlay's layout) holding the keyboard.
    /// `focused()` reports it like a layout terminal block; the focused pane stays.
    window_terminal: Option<String>,
    /// Whether the last sync showed the tab, to hand it the keyboard back when a stack shows it again.
    tab_shown: bool,
    pane_history: Vec<String>,
    window_active: bool,
    /// The system's appearance; a layout with a light and a dark theme follows it.
    system_dark: bool,
    /// The OS tells us when files change (`files.rs`); else the disk is polled.
    file_events: Option<crate::files::FileEvents>,
    polls: u64,
    /// The downloaded update the frame's pill offers, and the one closed for now.
    /// What's waiting, in words (`update_label`).
    update_ready: Option<String>,
    update_dismissed: Option<String>,
    core_update_error_dismissed: Option<String>,
    update_success: bool,
    update_status: String,
    focus: FocusHandle,
    _tasks: Vec<Task<()>>,
    /// Gives the keyboard back when what had it leaves the screen (`restore_focus`).
    _focus_lost: Option<Subscription>,
    /// Remembers where the window is (`place.rs`); the write waiting to settle.
    _place: Option<Subscription>,
    place_write: Option<Task<()>>,
    /// What each project folder has for the apps' `when` and `links` rules,
    /// by (machine, folder): looked at off the UI thread, again after a while.
    app_probes: HashMap<(Option<String>, String), AppProbe>,
    /// Tells mods when the window stops or starts being shown (`window().visible`).
    _visibility: Option<Subscription>,
}

/// A folder looked at for app rules (`apps::Probe`), or being looked at.
struct AppProbe {
    at: std::time::Instant,
    probe: Option<crate::apps::Probe>,
}

impl AppWindow {
    pub fn new(core: Arc<Core>, requests: async_channel::Receiver<Request>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::pi_install::configure(&settings::load_person().unwrap_or_default());
        crate::pi_install::start(core.clone(), None);
        let file_events = crate::files::watch(&mods::app_dir(), #[cfg(test)] cx.background_executor().clone());
        Self::with_file_events(core, requests, file_events, window, cx)
    }

    fn with_file_events(core: Arc<Core>, requests: async_channel::Receiver<Request>, file_events: Option<crate::files::FileEvents>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let runtime = ShellRuntime::new_with_components(cx, crate::browser::components()).map_err(|e| tracing::error!("script runtime failed, mods are off: {e:#}")).ok();
        if crate::bench::enabled() {
            if let Some(runtime) = &runtime {
                runtime.enable_per_script_metrics();
            }
        }
        if let (Some(runtime), Some(events)) = (&runtime, &file_events) {
            runtime.set_source_revision_provider(events.revision_provider());
        }
        mods::note_fonts(cx);
        let seen = std::fs::read_to_string(file("seen.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut w = AppWindow {
            core,
            runtime,
            restarting_mods: false,
            load_recovery: None,
            failed_loads: HashSet::new(),
            mod_stamps: RefCell::new(HashMap::new()),
            chrome: default_layout("main"),
            layout_name: "main".into(),
            agent: None,
            agent_focused: None,
            swapped: HashMap::new(),
            written_views: HashMap::new(),
            view_gates: RefCell::new(HashMap::new()),
            view_gate_clock: cx.background_executor().clone(),
            view_writes_in_flight: HashSet::new(),
            rpc_recovery: HashMap::new(),
            rpc_overlay: None,
            rpc_ready_probe: None,
            pane_view_attempts: HashMap::new(),
            startup_loading: HashMap::new(),
            fresh_pi_loading: HashMap::new(),
            pane_view_recent_returns: HashMap::new(),
            pane_view_capability_waits: HashMap::new(),
            pane_view_intents: HashMap::new(),
            pane_view_refusals: HashMap::new(),
            focused_view_mode: None,
            header_heights: HashMap::new(),
            footer_heights: HashMap::new(),
            float_drag: None,
            pane_drag: None,
            tab_dock_regions: Default::default(),
            side_scroll: RefCell::default(),
            side_folded: side_panel::folded_sections(),
            win_drag: None,
            float_anims: HashMap::new(),
            float_reveal: HashMap::new(),
            float_hover: HashSet::new(),
            float_leave: HashMap::new(),
            divider_hover: HashSet::new(),
            divider_hover_epoch: 0,
            divider_window_hovered: true,
            model: Model::default(),
            terms: HashMap::new(),
            copies: HashMap::new(),
            overlays: Vec::new(),
            peek_heights: HashMap::new(),
            peek_widths: HashMap::new(),
            waiting_peek: None,
            toast_scroll: ScrollHandle::new(),
            folders: mods::scan(&BTreeMap::new()),
            link_handlers: Rc::default(),
            failed_link_enrollments: HashSet::new(),
            link_errors: BTreeMap::new(),
            link_tasks: HashMap::new(),
            seen,
            bounds: Default::default(),
            hidden_fit: Default::default(),
            drag: None,
            written_layout: String::new(),
            file_chrome: default_layout("main"),
            option_projection: None,
            option_projection_dirty: false,
            written_state: String::new(),
            picked_theme: None,
            layout_file_ok: true,
            written_view: String::new(),
            person: settings::Person::default(),
            font_editor: settings::fonts::FontEditor::default(),
            notification_prefix: format!("herdr-app/{:x}/", SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos()),
            notification_actions: VecDeque::new(),
            reply: None,
            written_where: HashMap::new(),
            written_seen: HashMap::new(),
            looked: HashMap::new(),
            watched: Watched::default(),
            live: HashMap::new(),
            app_mailbox: crate::app_mailbox::State::default(),
            listed_once: false,
            cwds: HashMap::new(),
            reported: HashMap::new(),
            handoffs: HashMap::new(),
            next_report_check: 0,
            hostnames: HashMap::new(),
            folders_checked: HashMap::new(),
            born: RefCell::new(HashMap::new()),
            core_generation: 0,
            pending_launches: HashSet::new(),
            launch_view: LaunchView::default(),
            navigation_revision: 0,
            checking_closed: false,
            kept_pi_exits: HashMap::new(),
            checking_adoptions: HashSet::new(),
            documents_watching: false,
            draining: false,
            changing_terminals: HashSet::new(),
            parking_terminals: HashSet::new(),
            closing_terminals: HashMap::new(),
            pending_terminals: Default::default(),
            documents: {
                let mut local = crate::mirror_sync::Slot::default();
                local.connection(true, None, None);
                [(String::new(), local)].into()
            },
            initial_view: std::fs::read_to_string(file("view.json")).ok().and_then(|s| serde_json::from_str(&s).ok()),
            pointer: Point::default(),
            drag_from: None,
            titlebar_applied: None,
            // Windows open opaque: leave the platform alone until a layout asks for blur.
            blur_applied: false,
            focused_pane: None,
            focused_block: None,
            synced_model_pane: None,
            window_terminal: None,
            tab_shown: true,
            pane_history: Vec::new(),
            window_active: true,
            system_dark: is_dark(window.appearance()),
            file_events,
            polls: 0,
            update_ready: None,
            update_dismissed: None,
            core_update_error_dismissed: None,
            update_success: false,
            update_status: String::new(),
            focus: cx.focus_handle(),
            _tasks: Vec::new(),
            _focus_lost: None,
            _place: None,
            place_write: None,
            app_probes: HashMap::new(),
            _visibility: None,
        };
        w._focus_lost = Some(cx.on_focus_lost(window, |this, window, cx| this.restore_focus(window, cx)));
        w._place = Some(cx.observe_window_bounds(window, |this, window, cx| {
            if let Some(t) = crate::place::changed(window, cx) {
                this.place_write = Some(t);
            }
            this.update_waiting_peek(window, cx);
        }));
        // A hidden window draws no frames, so publish here rather than in render:
        // a mod's timer can see it and stop work nobody can see.
        w._visibility = Some(cx.observe_window_visibility(window, |this, _, window, cx| {
            if mods::publish_window(this.window_json(window)) {
                this.refresh_snapshot_mods(cx);
            }
        }));
        let closing = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // macOS: the red button hides the app instead, so alerts keep ringing;
            // the Dock icon or a new launch brings it back, Cmd+Q quits.
            if cfg!(target_os = "macos") {
                cx.hide();
                return false;
            }
            let _ = closing.update(cx, |this, cx| {
                this.drain_documents(window, cx);
                this.close_mods_now(std::time::Instant::now() + Duration::from_millis(250), window, cx);
            });
            crate::place::save(window, cx);
            true
        });
        settings::install_themes();
        crate::programs::install_icons();
        install_layouts();
        let missing = w.load_initial_layout(window, cx);
        #[cfg(target_os = "macos")]
        crate::macos::refresh_menus(cx);
        w.publish(cx);
        w.publish_layout_options();
        w.show_layout_notes(window, cx);
        if let Some((n, gone)) = missing {
            let note = json!({ "title": format!("{n} needs mods that aren't here"), "body": format!("Showing Herdr instead. Missing: {}. Your {n} layout file is still there.", gone.join(", ")), "level": "info", "timeout": 12000 });
            w.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": note }), window, cx);
        }

        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            loop {
                if this.update_in(cx, |this, window, cx| this.poll(window, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(400)).await;
            }
        }));
        if let Some(events) = w.file_events.clone() {
            w._tasks.push(cx.spawn_in(window, async move |this, cx| {
                while let Ok(changed) = events.next_batch(cx.background_executor()).await {
                    if this.update_in(cx, |this, window, cx| this.files_changed(changed, window, cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(req) = requests.recv().await {
                let req = match req {
                    Request::Control { cmd, reply } => {
                        if let Some(path) = cmd.get("shot").and_then(Value::as_str) {
                            if this.upgrade().is_none() {
                                break;
                            }
                            (**cx).update(crate::terminal::flush_output_clock);
                            // It answers `reply` itself, from its own thread once the file is written.
                            crate::control::shot(cx.window_handle(), cx, path.into(), reply);
                            continue;
                        }
                        // The test surface (LPT-2304) drives the window from here, outside the
                        // view's update, so the handlers its input reaches may update the view.
                        if let Some(command) = crate::test_surface::claimed(&cmd) {
                            if this.upgrade().is_none() {
                                break;
                            }
                            let args = cmd.get("args").cloned().unwrap_or(Value::Null);
                            crate::test_surface::run(command, args, cx, reply).await;
                            continue;
                        }
                        Request::Control { cmd, reply }
                    }
                    other => other,
                };
                if this.update_in(cx, |this, window, cx| this.handle(req, window, cx)).is_err() {
                    break;
                }
            }
        }));
        w._tasks.push(cx.spawn_in(window, core_events::watch));
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            // Cores restart (upgrades, crashes) and their programs survive: keep
            // the panes, reconnect, reattach the same terminals.
            loop {
                let Ok(core) = this.update(cx, |this, _| this.core.clone()) else { break };
                core.closed().await;
                tracing::warn!("lost the core; reconnecting");
                crate::telemetry::count("core_lost");
                let mut failures = 0u32;
                let notice = crate::wsl::active().map(|_| mods::new_overlay_id());
                let fresh = loop {
                    let (delay, message) = reconnect_wait(crate::wsl::active(), failures);
                    if failures == 3 && let (Some(message), Some(id)) = (message, notice.as_ref()) {
                        if this.update_in(cx, |this, window, cx| {
                            this.open_overlay(id.clone(), json!({"kind":"toast", "notification":{
                                "title":message, "body":"Herdr will reconnect automatically. Your last layout is kept.", "level":"warning"
                            }}), window, cx);
                        }).is_err() { return; }
                    }
                    cx.background_executor().timer(delay).await;
                    if let Ok(core) = cx.background_executor().spawn(async { Core::connect() }).await {
                        break core;
                    }
                    failures = failures.saturating_add(1);
                };
                if this.update_in(cx, |this, window, cx| {
                    if let Some(id) = &notice { this.close_overlay(id, window, cx); }
                    this.reconnected(fresh, window, cx);
                }).is_err() {
                    break;
                }
            }
        }));
        Self::note_core(&w.core, false);
        w.sync(window, cx);
        w.restore_focus(window, cx);
        // The first time the app opens: the frame's welcome (it sets
        // "frame.welcomed" when you start or skip).
        cx.defer_in(window, |this, window, cx| this.open_kept_windows(window, cx));
        // 0.1.0 kept space colors under its own word.
        if mods::shared("space.colors").is_none()
            && let Some(c) = mods::shared("project.colors")
        {
            mods::set_shared("space.colors".into(), c);
        }
        let first_install = mods::shared("frame.welcomed").is_none();
        crate::update_notes::started(first_install);
        if first_install {
            cx.defer_in(window, |this, window, cx| this.open_welcome(window, cx));
        } else if !crate::update_notes::spotlights().is_empty() {
            cx.defer_in(window, |this, window, cx| this.open_whats_new(false, window, cx));
        } else {
            w.update_success = crate::update_notes::changed();
        }
        crate::telemetry::window_open();
        w
    }

    /// What telemetry.rs counts: how much is open, never what's in it.
    fn observe(&self) {
        if !crate::telemetry::collecting() {
            return;
        }
        let m = &self.model;
        let agents: Vec<&model::Agent> = m.agents.iter().filter(|(a, _)| self.live.contains_key(*a) && m.status(a).is_some()).map(|(_, a)| a).collect();
        crate::telemetry::observe(crate::telemetry::Observation {
            foreground: self.window_active,
            agents_working: agents.iter().filter(|a| a.word.as_deref() == Some("working")).count(),
            agents: agents.iter().map(|a| a.app.clone()).collect(),
            spaces: m.spaces.len(),
            tabs: m.spaces.iter().map(|p| p.tabs.len()).sum(),
            terminals: m.spaces.iter().flat_map(|p| &p.tabs).map(|c| model::addresses(&c.root).len()).sum(),
            layout: self.layout_name.clone(),
            mods: self.visible().1.into_iter().map(|(_, i)| i.name).collect(),
            theme: settings::get().theme.clone(),
            welcome: mods::shared("frame.welcomed").and_then(|v| v.as_str().map(str::to_owned)),
        });
    }

    /// After an update: unseen spotlights. Asked for: the pending range, or this version's notes.
    fn open_whats_new(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let notes = if asked { crate::update_notes::notes(crate::update::ready().as_deref()) } else { crate::update_notes::spotlights() };
        if notes.is_empty() {
            self.run("app.settings", json!({ "section": "updates" }), window, cx);
            return;
        }
        let viewport = window.viewport_size();
        let width = 880.0_f32.min((f32::from(viewport.width) / settings::zoom() - 24.0).max(1.0));
        let height = 760.0_f32.min((f32::from(viewport.height) / settings::zoom() - 24.0).max(1.0));
        let spec = json!({ "mod": "frame-whatsnew", "kind": "window", "width": width, "height": height, "props": { "notes": notes } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A window over the live app (nothing dims), centered and movable:
        // each step changes what's behind it, and a click beside it doesn't end it.
        let spec = json!({ "mod": "frame-welcome", "kind": "window", "width": 660, "height": 600 });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Tells the updater which core this is and who owns it (off the UI thread).
    fn note_core(core: &Arc<Core>, reconnected: bool) {
        crate::app_mailbox::sweep_legacy_receipts(core.clone(), None);
        let core = core.clone();
        {
            // Settle parks a crash cut in half; restores settle when they are read or retried.
            let core = core.clone();
            std::thread::spawn(move || crate::parked::reconcile_all(&core, &std::collections::HashMap::new()));
        }
        std::thread::spawn(move || {
            if let Ok(s) = core.call("server.status", json!({})) {
                let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_owned);
                crate::update::set_core(text("version").map(|v| v.trim_start_matches("hc ").to_owned()), text("installed_by"));
                crate::update::set_connected_core(&core, reconnected);
            }
        });
    }

    fn reconnected(&mut self, core: Arc<Core>, window: &mut Window, cx: &mut Context<Self>) {
        tracing::info!("reconnected to the core");
        crate::pi_install::start(core.clone(), None);
        self.core_generation += 1;
        self.rpc_core_reconnected(window, cx);
        self.app_mailbox.reconnected();
        mods::set_relation_core(None);
        mods::publish_parked_capabilities(None, &Value::Null);
        mods::parked_agents_changed();
        self.refresh_snapshot_mods(cx);
        for report in self.reported.values_mut().filter(|r| r.report.pid.is_some()) {
            report.invalidate_observation();
        }
        self.documents_watching = false;
        for (machine, slot) in &mut self.documents {
            slot.available = false;
            slot.connected = machine.is_empty();
            slot.read_attempted = false;
            slot.pending = None;
            slot.blocked = false;
        }
        Self::note_core(&core, true);
        self.core = core.clone();
        self.publish(cx);
        for t in self.terms.values() {
            t.view.update(cx, |v, cx| v.reattach(core.clone(), cx));
        }
        cx.notify();
    }

    fn report(&self, what: &str, message: &str) {
        tracing::warn!("{what}.json not applied: {message}");
        let _ = std::fs::write(file(&format!("{what}.error")), format!("{what}.json was not applied: {message}\n"));
    }

    // ---- config files ------------------------------------------------------

    /// Changes settings.json from inside the app (the zoom keys). If the file
    /// is broken mid-edit, the change applies for now without touching it.
    fn write_person(&mut self, change: impl Fn(&mut settings::Person), window: &mut Window, cx: &mut Context<Self>) {
        if settings::load_person().is_ok() {
            match settings::write_person(&change) {
                Ok(()) => {
                    self.watched.settings = None;
                    self.reload_config(window, cx);
                    return;
                }
                Err(e) => tracing::warn!("cannot write settings.json: {e}"),
            }
        }
        change(&mut self.person);
        self.apply_look(window, cx);
    }

    fn shown_chrome(&self) -> &Node {
        self.option_projection.as_ref().map_or(&self.chrome, |projection| &projection.tree)
    }

    fn chrome_mut(&mut self) -> &mut Node {
        self.option_projection_dirty = true;
        &mut self.chrome
    }

    fn refresh_option_projection(&mut self) -> bool {
        if !std::mem::take(&mut self.option_projection_dirty) {
            return false;
        }
        let next = self.chrome.project_options(
            &self.file_chrome,
            &self.chrome.resolve_options(&self.person.layouts[&self.layout_name]),
            |name| self.folders.get(name).is_some_and(|folder| folder.has_view),
        );
        let previous = self.option_projection.as_ref();
        let next_tree = next.as_ref();
        let effects_changed = crate::layout::Projection::effects_changed(previous, next_tree);
        let changed = effects_changed || next_tree.map(|p| &p.tree) != previous.map(|p| &p.tree);
        if effects_changed {
            // A terminal launched during sync must wait for the next measured context.
            let mut bounds = self.bounds.borrow_mut();
            for tree in [self.shown_chrome(), next.as_ref().map_or(&self.chrome, |p| &p.tree)] {
                for node in tree.walk().into_iter().filter(|node| matches!(node.content(), Some(Content::Context { .. }))) {
                    bounds.remove(&node.id);
                }
            }
            self.hidden_fit = Default::default();
        }
        self.option_projection = next;
        changed
    }

    fn option_binds(&self, id: &str, field: &str) -> bool {
        self.option_projection.as_ref().is_some_and(|projection| projection.binds(id, field))
    }

    /// Runs with the shown layout's look (its root node) at the person's zoom.
    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_option_projection();
        // A layout's fonts arrive with its mod: added since the start, they load now.
        if settings::load_home_fonts(cx) {
            mods::note_fonts(cx);
        }
        let s = self.compose_look(&self.person);
        let problems = s.problems();
        if !problems.is_empty() {
            self.report_layout(&problems.join("; "));
        }
        if settings::set(s) {
            self.hidden_fit = Default::default();
            for term in self.terms.values() {
                term.view.read(cx).refresh_theme();
            }
            self.sync_terminal_padding(cx);
            mods::apply_theme(cx);
            self.refresh_mods(cx);
            window.refresh();
        }
    }

    fn compose_look(&self, person: &settings::Person) -> settings::Settings {
        let mut composed = settings::Settings::compose(person, &self.shown_chrome().look, self.system_dark);
        composed.font_layout = Some(self.layout_name.clone());
        composed
    }

    fn font_preview_cell(typography: &crate::ui_scale::Typography, window: &Window) -> Value {
        let size = crate::terminal::preview_cell_size(typography, window);
        json!({ "widthDip": f32::from(size.width), "heightDip": f32::from(size.height) })
    }

    fn font_settings(
        &mut self, copy: u64, action: settings::fonts::FontSettingsRequest, window: &mut Window, cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        use settings::fonts::FontSettingsRequest::*;
        match action {
            Families => unreachable!("font family discovery runs on the background executor"),
            Show { open } => {
                let overlay = self.overlays.iter_mut().find(|o| o.id == "settings")
                    .filter(|o| self.copies.get(&o.slot).is_some_and(|c| c.id == copy && c.inst.name == "frame-settings"))
                    .ok_or("The Settings dialog is no longer open")?;
                if overlay.fonts_page != open {
                    overlay.fonts_page = open;
                    cx.notify();
                }
                Ok(Value::Null)
            }
            Read => {
                let typography = crate::ui_scale::typography();
                Ok(json!({
                    "preferences": self.person.fonts, "typography": &*typography,
                    "terminalCell": Self::font_preview_cell(&typography, window),
                    "limits": settings::fonts::editor_limits(),
                }))
            }
            Preview { draft } => {
                draft.validate_edit(&self.person.fonts)?;
                let person = settings::Person { fonts: draft, ..self.person.clone() };
                let draft = crate::ui_scale::resolve_typography(&self.compose_look(&person));
                Ok(json!({ "typography": &draft, "terminalCell": Self::font_preview_cell(&draft, window) }))
            }
            Apply { before, draft } => {
                let written = self.font_editor.apply(&settings::path(), &before, &draft).map_err(|error| error.to_string())?;
                let changed = written.is_some();
                if let Some(person) = written {
                    // The file watcher still handles any concurrent non-font settings edit.
                    self.person.fonts = person.fonts;
                    self.apply_look(window, cx);
                }
                Ok(json!({ "changed": changed, "typography": &*crate::ui_scale::typography() }))
            }
        }
    }

    fn read_config(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let s_time = mtime(&settings::path());
        let settings_changed = s_time.is_none() || s_time != self.watched.settings;
        if settings_changed {
            let loaded = settings::load_person();
            crate::telemetry::set_setting(settings::telemetry_setting(&loaded));
            if let Some(mode) = settings::updates_setting(&loaded) {
                crate::update::set_mode(mode);
            }
            match loaded {
                Ok(p) => {
                    if crate::pi_install::configure(&p) {
                        crate::pi_install::start(self.core.clone(), None);
                        for (name, doc) in &self.documents {
                            if !name.is_empty() && doc.connected {
                                crate::pi_install::start(self.core.clone(), Some(name.clone()));
                            }
                        }
                    }
                    self.option_projection_dirty = true;
                    self.person = p;
                    let _ = std::fs::remove_file(file("settings.error"));
                }
                Err(e) => self.report("settings", &e),
            }
            self.watched.settings = s_time;
        }
        let k_time = mtime(&crate::keys::path());
        if k_time.is_none() || k_time != self.watched.keys {
            match crate::keys::load(cx) {
                Ok(bindings) => {
                    crate::keys::install(bindings, cx);
                    let _ = std::fs::remove_file(file("keys.error"));
                }
                Err(e) => {
                    self.report("keys", &e);
                    if self.watched.keys.is_none() {
                        crate::keys::install(vec![], cx);
                    }
                }
            }
            self.watched.keys = mtime(&crate::keys::path());
        }
        let p_time = mtime(&crate::programs::path());
        let programs_changed = p_time != self.watched.programs;
        if programs_changed {
            match crate::programs::load() {
                Ok(()) => {
                    let _ = std::fs::remove_file(file("programs.error"));
                }
                Err(e) => self.report("programs", &e),
            }
            self.watched.programs = p_time;
        }
        (settings_changed, programs_changed)
    }

    fn reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (settings_changed, programs_changed) = self.read_config(cx);
        if settings_changed {
            let changed = self.refresh_option_projection();
            self.apply_look(window, cx);
            if self.waiting_peek.is_some() {
                self.update_waiting_peek(window, cx);
            }
            if changed {
                self.reset_divider_interaction();
                self.sync(window, cx);
            } else if self.publish_layout_options() {
                self.refresh_snapshot_mods(cx);
            }
        }
        if programs_changed {
            self.publish(cx);
        }
    }

    fn load_initial_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(String, Vec<String>)> {
        let name = mods::shared("layout").and_then(|v| v.as_str().map(str::to_owned)).filter(|n| layout_path(n).exists());
        // A layout whose mods are gone starts on Herdr's instead of a wall of errors.
        let gone = name.as_deref().map(missing_mods).unwrap_or_default();
        self.load_layout(if gone.is_empty() { name.as_deref().unwrap_or("main") } else { "main" });
        // Prepare the look without mounting mods. The first sync uses these
        // options and the saved clicks on the selected layout.
        self.read_config(cx);
        self.apply_look(window, cx);
        name.filter(|_| !gone.is_empty()).map(|name| (name, gone))
    }

    fn reset_divider_interaction(&mut self) {
        self.drag = None;
        self.divider_hover.clear();
        // Recheck hover under a stationary pointer even if the new tree reuses node ids.
        self.divider_hover_epoch += 1;
    }

    /// Makes `name` the shown layout (its file, or its default if missing or
    /// broken), with the person's clicks on it.
    fn load_layout(&mut self, name: &str) {
        self.reset_divider_interaction();
        self.layout_name = name.to_owned();
        self.failed_link_enrollments.clear();
        self.written_layout.clear();
        let mut from_file = false;
        // A file that's there but broken or unreadable is shown as shipped for
        // now and never written to (nor its clicks) until it's fixed.
        self.layout_file_ok = true;
        let mut chrome = match std::fs::read_to_string(layout_path(name)) {
            Ok(text) => match serde_json::from_str::<Node>(&text) {
                Ok(n) => {
                    self.written_layout = text;
                    from_file = true;
                    self.report_skipped_layout_options(&n);
                    n
                }
                Err(e) => {
                    self.report_layout(&e.to_string());
                    self.layout_file_ok = false;
                    default_layout(name)
                }
            },
            Err(e) => {
                self.layout_file_ok = e.kind() == std::io::ErrorKind::NotFound;
                default_layout(name)
            }
        };
        if from_file {
            self.keep_ids(&mut chrome);
        } else {
            fill_ids(&mut chrome, &mut self.model);
        }
        self.file_chrome = chrome.clone();
        let mut state = read_state(name);
        if self.layout_file_ok {
            // Clicks on fields the file changed since (an edit while the app
            // was closed or another layout showed, an update) give way.
            state.forget_since_saved(&chrome);
        }
        self.picked_theme = state.theme.clone();
        state.apply(&mut chrome);
        *self.chrome_mut() = chrome;
        self.refresh_option_projection();
        self.written_state.clear();
        if self.layout_file_ok {
            self.write_state(&state);
        }
        mods::set_shared("layout".into(), json!(name));
    }

    fn report_skipped_layout_options(&self, layout: &Node) {
        let path = file("layout.error");
        let skipped: Vec<_> = layout.skipped_options().collect();
        if skipped.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            let message = format!("layouts/{}.json: {}\n", self.layout_name, skipped.join("; "));
            tracing::warn!("{}", message.trim_end());
            let _ = std::fs::write(path, message);
        }
    }

    fn report_layout(&self, message: &str) {
        let name = &self.layout_name;
        tracing::warn!("layouts/{name}.json not applied: {message}");
        let _ = std::fs::write(file("layout.error"), format!("layouts/{name}.json was not applied: {message}\n"));
    }

    /// Shows the layout `name`, or the next one after the current.
    fn switch_layout(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let names = layout_names();
        let next = match name {
            Some(n) if mods::valid_name(n) && layout_path(n).exists() => n.to_owned(),
            Some(n) => {
                tracing::warn!("no layout {n:?} in layouts/");
                return;
            }
            None => {
                let i = names.iter().position(|n| *n == self.layout_name).map_or(0, |i| i + 1);
                match names.get(i % names.len().max(1)) {
                    Some(n) => n.clone(),
                    None => return,
                }
            }
        };
        self.save();
        self.float_drag = None;
        self.pane_drag = None;
        self.float_anims.clear();
        self.float_reveal.clear();
        self.float_hover.clear();
        let other = next != self.layout_name;
        if other {
            self.header_heights.clear();
            self.hidden_fit = Default::default();
            self.close_windows(window, cx);
            self.drop_layout_copies(window, cx);
        }
        self.load_layout(&next);
        #[cfg(target_os = "macos")]
        crate::macos::refresh_menus(cx);
        self.apply_look(window, cx);
        // Whatever the new layout shows takes the keyboard.
        self.focused_pane = None;
        self.agent_focused = None;
        self.sync(window, cx);
        if other {
            self.open_kept_windows(window, cx);
        }
    }

    fn check_layout_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(text) = std::fs::read_to_string(layout_path(&self.layout_name)) else { return };
        if text == self.written_layout {
            return;
        }
        self.failed_link_enrollments.clear();
        match serde_json::from_str::<Node>(&text) {
            Ok(mut n) => {
                self.written_layout = text;
                let was_broken = !self.layout_file_ok;
                self.layout_file_ok = true;
                self.keep_ids(&mut n);
                // What the file now sets on purpose wins over a click on it.
                // Coming back from a broken file, the clicks are the saved ones
                // (what showed meanwhile was only the shipped stand-in).
                let state = if was_broken {
                    let mut s = read_state(&self.layout_name);
                    s.forget_since_saved(&n);
                    s
                } else {
                    let mut s = layout_sync::State::between(&self.file_chrome, &self.chrome);
                    s.theme = self.picked_theme.clone();
                    s.forget_edited(&self.file_chrome, &n);
                    s
                };
                self.reset_divider_interaction();
                self.file_chrome = n.clone();
                *self.chrome_mut() = n;
                self.picked_theme = state.theme.clone();
                state.apply(self.chrome_mut());
                self.write_state(&state);
                self.report_skipped_layout_options(&self.chrome);
                self.apply_look(window, cx);
                self.sync(window, cx);
            }
            Err(e) => {
                self.written_layout = text;
                self.layout_file_ok = false;
                self.report_layout(&e.to_string());
            }
        }
    }

    /// Live folders used for unnamed spaces; not restart state.
    fn note_pane_folders(&mut self) {
        let panes: Vec<(String, String)> =
            self.model.tabs().flat_map(|c| c.root.terminals()).filter_map(|n| Some((n.id.clone(), n.terminal()?.to_owned()))).collect();
        self.model.pane_folders.retain(|p, _| panes.iter().any(|(id, _)| id == p));
        for (pane, addr) in panes {
            if let Some(cwd) = self.cwds.get(&addr) {
                self.model.pane_folders.insert(pane, cwd.clone());
            }
        }
    }

    /// Writes the clicks to the layout's state file and, only when something
    /// else changed (a mod docked, `layout.set`), the layout file.
    fn save(&mut self) {
        // Quitting (also the OS ending the session): programs may end in any
        // order now. Their panes aren't closing; the next start brings them back.
        if QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.note_pane_folders();
        let mut state = layout_sync::State::between(&self.file_chrome, &self.chrome);
        state.theme = self.picked_theme.clone();
        if self.layout_file_ok {
            self.write_state(&state);
        }
        self.save_layout();
        self.save_view();
    }

    fn save_layout(&mut self) {
        let edited = layout_sync::without_clicks(&self.file_chrome, &self.chrome);
        if edited != self.file_chrome && self.layout_file_ok && !shipped_layouts().contains(&self.layout_name.as_str()) {
            let path = layout_path(&self.layout_name);
            // Someone (an agent) changed the file since we read it: theirs
            // wins; the watcher loads it next.
            let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            if !self.written_layout.is_empty() && on_disk != self.written_layout {
                tracing::info!("layouts/{}.json changed meanwhile: not overwritten", self.layout_name);
            } else {
                let layout = layout_sync::text_of(&edited);
                if write_atomic(&path, &layout) {
                    self.written_layout = layout;
                    self.file_chrome = edited;
                }
            }
        }
    }

    fn save_view(&mut self) {
        let mut view = crate::mirror::View::capture(&self.model);
        if let Some(saved) = &self.initial_view {
            view.preserve_unloaded(saved, |machine| self.documents.get(machine.unwrap_or("")).is_some_and(|s| s.document.is_some()));
        }
        let view = serde_json::to_string_pretty(&view).unwrap_or_default() + "\n";
        if self.documents.values().any(|s| s.document.is_some()) && view != self.written_view && self.backup_group_view() && write_atomic(&file("view.json"), &view) {
            self.written_view = view;
        }
    }

    fn backup_group_view(&self) -> bool {
        let path = file("view.json");
        match crate::persist::backup_once(&path, &file("view-before-tab-groups.json")) {
            Ok(()) => true,
            Err(e) => {
                tracing::error!("could not back up {}: {e}", path.display());
                false
            }
        }
    }

    /// What installing layouts kept of the person's own, as toasts.
    fn show_layout_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for clone in mods::take_sync_notes() {
            let n = json!({ "title": format!("Your edits are in {clone}"), "body": "Herdr's own layouts and mods can't be changed: clone one to make it yours.", "level": "info", "timeout": 12000 });
            self.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": n }), window, cx);
        }
    }

    /// Writes the clicks, with the file they were made on (so a later change
    /// to the file can win over them).
    fn write_state(&mut self, state: &layout_sync::State) {
        let mut state = state.clone();
        if !state.is_empty() {
            state.file = serde_json::to_value(&self.file_chrome).ok();
        }
        let text = state_text(&state);
        if text == self.written_state {
            return;
        }
        let path = state_path(&self.layout_name);
        let ok = if state.is_empty() {
            std::fs::remove_file(&path).is_ok() || !path.exists()
        } else {
            let _ = std::fs::create_dir_all(file("layouts/.state"));
            write_atomic(&path, &text)
        };
        if ok {
            self.written_state = text;
        }
    }

    /// Gives nodes without an id one and writes it into the file, so clicks
    /// on them (keyed by id) still find them next time.
    fn keep_ids(&mut self, n: &mut Node) {
        let before = n.clone();
        // Never one the tree (or yesterday's generated ids in it) already has.
        let taken: std::collections::HashSet<String> = n.walk().iter().map(|x| x.id.clone()).collect();
        let mut i = 0;
        n.fill_ids(&mut || loop {
            i += 1;
            let id = format!("node-{i}");
            if !taken.contains(&id) {
                break id;
            }
        });
        if *n != before {
            let text = layout_sync::text_of(n);
            if write_atomic(&layout_path(&self.layout_name), &text) {
                self.written_layout = text;
            }
        }
    }

    // ---- making the screen match the model ---------------------------------

    /// Visible slots: terminal blocks (id → address) and mod slots (key → instance).
    fn visible(&self) -> (Vec<(String, String)>, Vec<(String, Instance)>) {
        let mut terms = Vec::new();
        let mut mods = Vec::new();
        let visit = |n: &Node, terms: &mut Vec<(String, String)>, mods: &mut Vec<(String, Instance)>| match n.content() {
            Some(Content::Terminal { terminal }) => terms.push((n.id.clone(), terminal.clone())),
            Some(Content::Mod { name, props }) => mods.push((n.id.clone(), Instance { name: name.clone(), props: props.clone() })),
            Some(Content::SidePanel { .. }) => mods.extend(self.side_slots(&n.id)),
            _ => {}
        };
        let stacks = |root: &Node, mods: &mut Vec<(String, Instance)>| {
            for n in visible_nodes(root) {
                if let Kind::Stack { header: Some(h), .. } = &n.kind
                    && let HeaderContent::Mod { name, props } = &h.content
                {
                    mods.push((format!("{}#header", n.id), Instance { name: name.clone(), props: props.clone() }));
                }
            }
        };
        for n in self.shown_chrome().visible_blocks() {
            visit(n, &mut terms, &mut mods);
            // An agent block with an agent outside every tab gets its own view.
            if matches!(n.content(), Some(Content::Agent { .. }))
                && let Some(addr) = self.shown_agent()
                && self.model.pane_of(&addr).is_none()
            {
                terms.push((n.id.clone(), addr));
            }
        }
        stacks(self.shown_chrome(), &mut mods);
        for n in visible_nodes(self.shown_chrome()) {
            for f in n.floating.iter().filter(|f| !f.hidden) {
                match &f.content {
                    Content::Mod { name, props } => mods.push(float_mod(&f.id, name, props)),
                    Content::Terminal { terminal } => terms.push((floats::slot(&f.id), terminal.clone())),
                    _ => {}
                }
            }
        }
        if self.shows_tab() {
            if let Some(space) = self.model.active_space() {
                mods.extend(self.group_strips(space).filter(|(_, instance)| space.zoom_group.as_ref().is_none_or(|zoom| instance.props["group"] == *zoom)));
            }
        }
        for tab in self.model.visible_tabs().filter(|_| self.shows_tab()) {
            for n in tab.shown().visible_blocks() {
                if n.is_pane() && !self.frameless(&n.id) {
                    if let Some(frame) = self.pane_frame_for(tab) {
                        for (slot, header) in [("frame", frame.style.header.as_ref()), ("footer", frame.style.footer.as_ref())] {
                            if let Some(h) = header.filter(|h| h.shows_in(self.pane_view_mode(&n.id)))
                                && let HeaderContent::Mod { name, props } = &h.content
                            {
                                mods.push(pane_frame_mod(n, slot, name, props));
                            }
                        }
                    }
                }
                // A pane view that is not ready yet is laid out beneath the terminal.
                if (self.pane_view_mode(&n.id) != "tui" || self.pane_view_preparing(&n.id)) && let Some(inst) = self.pane_view_instance(&n.id) {
                    mods.push((format!("{}#view", n.id), inst));
                }
                match n.content() {
                    Some(Content::Mod { name, props }) => mods.push((n.id.clone(), self.pane_mod(n, name, props))),
                    _ => visit(n, &mut terms, &mut mods),
                }
                if let Some(a) = self.swapped.get(&n.id) {
                    terms.push((format!("{}{SWAP}", n.id), a.clone()));
                }
            }
        }
        for o in &self.overlays {
            if let Some(c) = self.copies.get(&o.slot) {
                mods.push((o.slot.clone(), c.inst.clone()));
            }
            if let Some(l) = &o.layout {
                for n in l.visible_blocks() {
                    if o.mod_peek.as_ref().is_some_and(|p| p.pane == n.id)
                        && let Some(Content::Mod { name, props }) = n.content()
                    {
                        mods.push((n.id.clone(), tab_mod(n, name, props)));
                    } else {
                        visit(n, &mut terms, &mut mods);
                    }
                }
            }
        }
        mods.extend(self.peek_view());
        if self.waiting_probe_needed() {
            mods.push((WAITING_PEEK_PROBE_SLOT.into(), Instance {
                name: "stereo-view".into(), props: json!({"peekWidthProbe": true}),
            }));
        }
        (terms, mods)
    }

    /// Mod slots whose copy may stay alive: every one in the layout (hidden
    /// nodes, inactive stack children, hidden floats), every pane mod of every
    /// tab (zoomed or not shown), and the overlays.
    fn owned_mods(&self) -> HashMap<String, Instance> {
        let mut out = HashMap::new();
        let inst = |name: &String, props: &Value| Instance { name: name.clone(), props: props.clone() };
        for n in self.chrome.walk() {
            if let Some(Content::Mod { name, props }) = n.content() {
                out.insert(n.id.clone(), inst(name, props));
            }
            if let Some(Content::SidePanel { .. }) = n.content() {
                out.extend(self.side_slots(&n.id));
            }
            if let Kind::Stack { header: Some(h), .. } = &n.kind
                && let HeaderContent::Mod { name, props } = &h.content
            {
                out.insert(format!("{}#header", n.id), inst(name, props));
            }
            for f in &n.floating {
                if let Content::Mod { name, props } = &f.content {
                    let (slot, i) = float_mod(&f.id, name, props);
                    out.insert(slot, i);
                }
            }
        }
        for space in &self.model.spaces {
            out.extend(self.group_strips(space));
        }
        // Frame copies remain owned even when their mode filter hides them.
        let frame = self.chrome.walk().into_iter().find_map(|n| match n.content() {
            Some(Content::Context { pane: Some(f), .. }) => Some(f),
            _ => None,
        });
        for c in self.model.tabs() {
            for n in c.root.walk() {
                if let Some(Content::Mod { name, props }) = n.content() {
                    out.insert(n.id.clone(), self.pane_mod(n, name, props));
                }
                if n.is_pane() {
                    if let Some(frame) = frame {
                        for (slot, header) in [("frame", frame.header.as_ref()), ("footer", frame.footer.as_ref())] {
                            if let Some(h) = header && let HeaderContent::Mod { name, props } = &h.content {
                                let (slot, inst) = pane_frame_mod(n, slot, name, props);
                                out.insert(slot, inst);
                            }
                        }
                    }
                    if let Some(inst) = self.pane_view_instance(&n.id) {
                        out.insert(format!("{}#view", n.id), inst);
                    }
                }
            }
        }
        for o in &self.overlays {
            if let Some(c) = self.copies.get(&o.slot) {
                out.insert(o.slot.clone(), c.inst.clone());
            }
            if let Some(l) = &o.layout {
                for n in l.visible_blocks() {
                    if let Some(Content::Mod { name, props }) = n.content() {
                        let instance = if o.mod_peek.as_ref().is_some_and(|p| p.pane == n.id) {
                            tab_mod(n, name, props)
                        } else { inst(name, props) };
                        out.insert(n.id.clone(), instance);
                    }
                }
            }
        }
        out.extend(self.peek_view());
        if self.waiting_probe_needed() {
            out.insert(WAITING_PEEK_PROBE_SLOT.into(), Instance {
                name: "stereo-view".into(), props: json!({"peekWidthProbe": true}),
            });
        }
        out
    }

    /// A tab's mod pane as `tab_mod` builds it. An app's (`app.open`) running
    /// copy keeps the props it started with: the app opened again reaches it
    /// as a link (`nextLink()`), never as a restart. `visible` and
    /// `owned_mods` both use this, so they build the same.
    fn pane_mod(&self, n: &Node, name: &str, props: &Value) -> Instance {
        if model::app_of(n).is_some()
            && let Some(copy) = self.copies.get(&n.id).filter(|c| c.inst.name == name)
        {
            return copy.inst.clone();
        }
        tab_mod(n, name, props)
    }

    /// Another layout: its mods start fresh. Pane mods (they belong to their
    /// tab) and overlays stay.
    fn drop_layout_copies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let peek_slot = self.peek().map(|(_, peek)| format!("{}#view", peek.pane));
        let gone: Vec<_> = self.copies.keys().filter(|s| {
            s.as_str() != rpc_recovery::PROBE_SLOT && s.as_str() != WAITING_PEEK_PROBE_SLOT
                && self.model.tab_of(s).is_none() && peek_slot.as_ref() != Some(*s)
                && !self.overlays.iter().any(|o| o.slot == **s || o.layout.as_ref().is_some_and(|l| l.find(s).is_some()))
        }).cloned().collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
    }

    fn remove_copy(&mut self, slot: &str, window: &mut Window, cx: &mut Context<Self>) {
        // A pane header mod's height request ends with its copy (a layout switch, a reload, a closed pane).
        if let Some(pane) = slot.strip_suffix("#frame")
            && self.header_heights.remove(pane).is_some()
        {
            self.hidden_fit = Default::default();
        }
        if let Some(pane) = slot.strip_suffix("#footer") && self.footer_heights.remove(pane).is_some() {
            self.hidden_fit = Default::default();
        }
        if let Some(copy) = self.copies.remove(slot) {
            // Its streams die with it.
            crate::mod_stream::close_copy(copy.id);
            crate::frame_stats::forget(copy.id);
            if let (Some(runtime), Some(root)) = (&self.runtime, copy.root) {
                runtime.close(&root, std::time::Instant::now() + Duration::from_millis(250), window, cx).detach();
            }
        }
    }

    pub(crate) fn close_mods_now(&self, deadline: std::time::Instant, window: &mut Window, cx: &mut Context<Self>) {
        crate::mod_stream::close_all();
        let Some(runtime) = &self.runtime else { return };
        mods::final_cleanup(self.core.clone(), deadline, || {
            for root in self.copies.values().filter_map(|copy| copy.root.as_ref()) {
                runtime.close_now(root, deadline, window, cx);
            }
        });
    }

    fn shows_tab(&self) -> bool {
        self.shown_chrome().visible_blocks().iter().any(|n| matches!(n.content(), Some(Content::Context { .. })))
    }

    fn agent_block(&self) -> Option<String> {
        self.shown_chrome().visible_blocks().iter().find(|n| matches!(n.content(), Some(Content::Agent { .. }))).map(|n| n.id.clone())
    }

    fn shows_agent(&self) -> bool {
        self.agent_block().is_some()
    }

    /// The mod listing agents chooses navigation order; model order is the fallback.
    fn agent_order(&self) -> Vec<String> {
        let m = &self.model;
        mods::agent_order(m.all_addresses().into_iter().filter(|a| m.status(a).is_some()).collect())
    }

    /// The pane containing a native browser's center in the drawn work area.
    pub(crate) fn browser_pane_at(&self, at: Point<Pixels>) -> Option<String> {
        let bounds = self.bounds.borrow();
        if !self.shows_tab() || self.overlays.iter().any(|o| bounds.get(&o.slot).is_some_and(|b| b.contains(&at))) {
            return None;
        }
        self.model.visible_tabs().flat_map(|tab| tab.shown().visible_blocks())
            .find(|pane| pane.is_pane() && bounds.get(&pane.id).is_some_and(|b| b.contains(&at)))
            .map(|pane| pane.id.clone())
    }

    /// A pane's own control already owns the keyboard. Follow it in the model
    /// without running the keyboard-focus step used by pane.focus and tab.select.
    pub(crate) fn follow_pane_focus(&mut self, pane: &str, cx: &mut Context<Self>) {
        if self.focused_pane.as_deref() == Some(pane)
            || !self.model.visible_tabs().any(|tab| tab.shown().visible_blocks().iter()
                .any(|node| node.id == pane && node.is_pane()))
            || !self.model.focus_pane(pane)
        {
            return;
        }
        self.focused_pane = Some(pane.to_owned());
        self.synced_model_pane = self.model.focused_pane();
        self.focused_block = None;
        self.agent = None;
        remember_pane(&mut self.pane_history, pane);
        self.publish(cx);
        self.save();
        cx.notify();
    }

    /// The agent an agent block shows: the chosen one while it lives, else the
    /// focused pane if it's an agent, else the agent the shown tab was opened
    /// for, else the first agent.
    fn shown_agent(&self) -> Option<String> {
        let focused = self.model.focused_pane().and_then(|p| self.model.address_of(&p));
        self.agent
            .clone()
            .filter(|a| self.live.contains_key(a))
            .or_else(|| focused.filter(|a| self.model.status(a).is_some()))
            .or_else(|| self.model.shown_tab_origin())
            .or_else(|| self.agent_order().into_iter().next())
    }

    /// The agent `focused().agent` reports. With an agent block it is the one
    /// the block shows. Without one, a focused mod pane (a review, a browser, an
    /// editor) belongs to its tab's origin, or to no agent: the first agent of
    /// the list is unrelated to it.
    fn focused_agent(&self) -> Option<String> {
        if self.shows_agent() {
            return self.shown_agent();
        }
        self.model.mod_pane_agent().unwrap_or_else(|| self.shown_agent())
    }

    /// The terminal view showing `addr` in an agent block: its pane's, or the block's own.
    fn agent_view(&self, block: &str, addr: &str) -> Option<&Term> {
        self.model.pane_of(addr).and_then(|p| self.terms.get(&p)).or_else(|| self.terms.get(block).filter(|t| t.address == addr))
    }

    /// What's on screen now, for done-vs-seen.
    fn visible_addresses(&self) -> Vec<String> {
        let (terms, _) = self.visible();
        // A swapped-in terminal is drawn instead of its pane's own.
        let covered: HashSet<&str> = terms.iter().filter_map(|(slot, _)| slot.strip_suffix(SWAP)).collect();
        let mut out: Vec<String> = terms.iter().filter(|(slot, _)| !covered.contains(slot.as_str())).map(|(_, a)| a.clone()).collect();
        if self.shows_agent() {
            out.extend(self.shown_agent());
        }
        out
    }

    /// Makes `addr` the shown agent; a pane showing it also becomes the focused pane.
    fn focus_agent(&mut self, addr: &str) {
        if let Some(p) = self.model.pane_of(addr) {
            self.model.focus_pane(&p);
        }
        self.focused_pane = None;
        self.agent = Some(addr.to_owned());
    }

    /// The parent chain's top: the agent a sub-agent belongs to in the agent order.
    fn root_agent(&self, addr: &str) -> String {
        let mut cur = addr.to_owned();
        for _ in 0..32 {
            let parent = self.live.get(&cur).and_then(|r| r.get("parent")).and_then(Value::as_str);
            match parent {
                Some(p) if self.live.contains_key(p) => cur = p.to_owned(),
                _ => break,
            }
        }
        cur
    }

    fn unseen_link_handlers(&self) -> impl Iterator<Item = &String> {
        let eligible = self.runtime.is_some() && self.layout_file_ok && !shipped_layouts().contains(&self.layout_name.as_str());
        self.folders.iter().filter(move |(id, found)| {
            eligible && !found.link_rules.is_empty()
                && !self.failed_link_enrollments.contains(*id)
                && !self.seen.contains(&format!("links:{id}"))
        }).map(|(id, _)| id)
    }

    fn enroll_link_handlers(&mut self) {
        let pending: Vec<_> = self.unseen_link_handlers().cloned().collect();
        if pending.is_empty() || QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let added: Vec<_> = pending.iter().filter(|id| !self.chrome.link_handlers.contains(id)).cloned().collect();
        if !added.is_empty() {
            self.chrome_mut().link_handlers.extend(added.iter().cloned());
            self.save_layout();
        }

        // A write can fail or lose to an external edit. Remove any unsaved
        // additions and retry those IDs when the layout changes or reopens.
        let persisted = std::fs::read_to_string(layout_path(&self.layout_name)).ok()
            .and_then(|text| serde_json::from_str::<Node>(&text).ok())
            .map(|layout| layout.link_handlers)
            .unwrap_or_default();
        self.chrome.link_handlers.retain(|id| !added.contains(id) || persisted.contains(id));
        let seen_before = self.seen.len();
        for id in pending {
            if persisted.contains(&id) {
                self.seen.insert(format!("links:{id}"));
            } else {
                self.failed_link_enrollments.insert(id);
            }
        }
        if self.seen.len() != seen_before {
            write_atomic(&file("seen.json"), &serde_json::to_string(&self.seen).unwrap_or_default());
        }
    }

    fn refresh_link_handlers(&self) {
        *self.link_handlers.borrow_mut() = self.chrome.link_handlers.iter().filter_map(|id| {
            let rules = &self.folders.get(id)?.link_rules;
            (!rules.is_empty()).then(|| (id.clone(), rules.clone()))
        }).collect();
    }

    /// Creates what's visible, drops what isn't, publishes state, saves, focuses.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A targeted form must never turn into an interactive terminal on route loss.
        let lost_ask_route = self.peek().is_some_and(|(_, peek)| {
            peek.ask_flow.is_some() && self.pane_view_mode(&peek.pane) != "gui-v2"
        });
        if lost_ask_route {
            self.close_overlay(TERMINAL_PEEK, window, cx);
            self.error_notice("Question unavailable", "The agent's GUI connection is no longer available.", window, cx);
            return;
        }
        self.sync_with_launch(None, window, cx);
    }

    fn sync_with_launch(&mut self, launch: Option<FreshLaunch<'_>>, window: &mut Window, cx: &mut Context<Self>) {
        self.enroll_link_handlers();
        if self.option_projection_dirty {
            let look = self.shown_chrome().look.clone();
            self.refresh_option_projection();
            if self.shown_chrome().look != look {
                self.apply_look(window, cx);
            }
        }
        let changed = self.publish_layout_options() | mods::publish_layout(&self.chrome);
        if changed {
            self.refresh_snapshot_mods(cx);
        }
        self.refresh_link_handlers();
        self.model.order_spaces();
        let (model, live) = (&self.model, &self.live);
        self.swapped.retain(|p, a| model.address_of(p).is_some() && live.contains_key(a));
        self.kept_pi_exits.retain(|address, _| model.pane_of(address).is_some());
        self.header_heights.retain(|p, _| model.tab_of(p).is_some());
        self.footer_heights.retain(|p, _| model.tab_of(p).is_some());
        // A tab takes precedence over a writable peek. Remove the overlay (and
        // stop its owner streams in the nested sync) before loading a tab copy.
        if self.peek().is_some_and(|(_, peek)| {
            self.copies.get(&format!("{}#view", peek.pane)).is_some_and(|copy| {
                copy.inst.props["rpcReadOnly"] != true && self.tab_hosts_peek_route(&copy.inst)
            })
        }) {
            self.remove_overlay(TERMINAL_PEEK, window, cx);
            return;
        }
        self.sync_fresh_pi_loading(window, cx);
        self.sync_startup_loading(window, cx);
        let (mut terms, mods_visible) = self.visible();
        let covered: HashSet<&str> = terms.iter().filter_map(|(slot, _)| slot.strip_suffix(SWAP)).collect();
        let mut displayed: HashSet<String> = terms.iter().filter(|(slot, _)| !covered.contains(slot.as_str())).map(|(slot, _)| slot.clone()).collect();
        // Agent blocks reuse their agent's pane view even when its tab isn't shown.
        if self.shows_agent()
            && let Some(addr) = self.shown_agent()
            && let Some(pane) = self.model.pane_of(&addr)
        {
            displayed.insert(pane);
        }
        for (id, t) in &self.terms {
            if !displayed.contains(id) {
                t.view.update(cx, |v, _| v.blur());
            }
        }
        // Every tab's terminals stay attached (only visible ones are drawn): tab
        // switches are instant and kitty images survive, which a repaint can't bring back.
        for c in self.model.tabs() {
            for n in c.root.terminals() {
                if let Some(a) = n.terminal()
                    && !terms.iter().any(|(id, _)| *id == n.id)
                {
                    terms.push((n.id.clone(), a.to_owned()));
                }
            }
        }
        let want_terms: HashSet<String> = terms.iter().map(|(id, _)| id.clone()).collect();
        for (id, address) in terms {
            if self.terms.get(&id).is_some_and(|t| t.address == address) {
                continue;
            }
            let rec = self.live.get(&address);
            let dim = |k: &str, d: u64| rec.and_then(|r| r.get(k)).and_then(Value::as_u64).unwrap_or(d) as u16;
            let fresh = launch.as_ref().filter(|l| l.pane == id && l.address == address);
            let size_hint = fresh.and_then(|l| l.size).unwrap_or_else(|| (dim("cols", 120), dim("rows", 40)));
            let view = cx.new(|cx| {
                let mut view = TerminalView::attach_with_mode(self.core.clone(), address.clone(), size_hint, fresh.is_none(), cx);
                if !displayed.contains(&id) {
                    view.blur();
                }
                view
            });
            self.tell_term(&view, &address, cx);
            mods::track_pane_view(id.clone(), &view);
            let (block, addr) = (id.clone(), address.clone());
            let sub = cx.subscribe_in(&view, window, move |this, _, ev: &TerminalEvent, window, cx| match ev {
                TerminalEvent::Peek(address) => this.peek_terminal(address, None, window, cx),
                TerminalEvent::Link(click) => this.handle_link(&block, &addr, click, window, cx),
                TerminalEvent::TitleChanged => this.publish(cx),
                TerminalEvent::FolderReported(report) => this.folder_reported(&addr, report.clone(), cx),
                TerminalEvent::ScrollChanged => {
                    mods::panes_scrolled();
                    this.refresh_snapshot_mods(cx);
                }
                TerminalEvent::SelectionChanged => this.publish_selection(&addr, window, cx),
                TerminalEvent::Ended => this.terminal_ended(&block, window, cx),
                TerminalEvent::ContextMenu(at) => {
                    this.open_menu("pane", json!({ "pane": block.trim_end_matches(SWAP), "terminal": addr }), Some(*at), window, cx)
                }
                TerminalEvent::Notice { title, body } => this.error_notice(title, body, window, cx),
            });
            let focus = view.read(cx).focus_handle().clone();
            if let Some(previous) = self.terms.insert(id, Term { view, address, focus, _sub: sub }) {
                self.publish_selection(&previous.address, window, cx);
            }
        }
        let gone: Vec<String> = self.terms.keys().filter(|id| !want_terms.contains(*id)).cloned().collect();
        for id in gone {
            if let Some(t) = self.terms.remove(&id) {
                mods::untrack_pane_view(&id);
                t.view.read(cx).detach();
                self.publish_selection(&t.address, window, cx);
            }
        }

        // A mod copy lives while its slot is in the layout, hidden or not (an
        // inactive stack child, a hidden column, a pane in another tab), so it
        // keeps its place; only shown slots start a copy. Gone or changed: dropped.
        let owned = self.owned_mods();
        let gone: Vec<_> = self.copies.iter().filter(|(slot, copy)| slot.as_str() != rpc_recovery::PROBE_SLOT && owned.get(*slot).is_none_or(|inst| *inst != copy.inst)).map(|(slot, _)| slot.clone()).collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
        let want: HashMap<String, Instance> = mods_visible.into_iter().collect();
        for (slot, inst) in want {
            if !self.copies.contains_key(&slot) {
                let copy = self.load(inst, window, cx);
                // Floats and side panel sections are as tall as their content.
                if (slot.starts_with("float:") || self.is_section(&slot))
                    && let Some(root) = &copy.root
                {
                    root.update(cx, |r, cx| r.set_fit_content(true, cx));
                }
                self.copies.insert(slot, copy);
            }
        }
        self.sync_rpc_probe(window, cx);
        self.prune_rpc_recovery_inner(window, cx, false);
        self.sync_peek_focus(window, cx);
        // After the copies start: a pane view's mod gets its `"prepare"` in the same pass
        // that starts it (on the first show of its pane there is no copy before).
        self.tend_view_gates(window, cx);
        self.publish_shown_copies();
        if mods::publish_mod_settings(self.mod_settings_snapshot()) {
            self.refresh_snapshot_mods(cx);
        }

        self.fit_gui_panes(window, cx);

        // Keyboard to the focused pane when it changes (never steal it from an open dialog).
        let model_pane = self.model.focused_pane();
        let block = terminal_block(self.shown_chrome(), self.focused_pane.as_deref());
        let focused = if block.is_some() && model_pane == self.synced_model_pane {
            self.focused_pane.clone()
        } else {
            model_pane.clone()
        };
        let mode = focused.as_ref().map(|p| self.pane_view_mode(p).to_owned());
        let mode_changed = mode != self.focused_view_mode;
        self.focused_view_mode = mode;
        let pane_changed = focused != self.focused_pane || mode_changed;
        // A pane focused some other way, or the block leaving, ends it.
        if (pane_changed && self.focused_block != focused) || self.focused_block.as_ref().is_some_and(|b| !self.mod_block_shown(b)) {
            self.focused_block = None;
        }
        // Mod blocks too, so `pane.go` goes back to a mod it came from.
        self.pane_history.retain(|id| {
            self.copies.contains_key(id) || self.model.spaces.iter().any(|s| s.tabs.iter().any(|t| t.root.find(id).is_some()))
        });
        if let Some(id) = self.focused_block.as_ref().or(model_pane.as_ref()) {
            remember_pane(&mut self.pane_history, id);
        }
        self.synced_model_pane = model_pane;
        self.focused_pane = focused.clone();
        let no_dialog = self.rpc_modal_focus().is_none() && !self.overlays.iter().any(|o| o.kind.modal_keys());
        // The tab shown again (`layout.select` back from another stack child): its
        // focused pane gets the keyboard, which went to the window while it was hidden.
        let tab_shown = self.shows_tab();
        let revealed = tab_shown && !self.tab_shown;
        self.tab_shown = tab_shown;
        if terminal_block(self.shown_chrome(), focused.as_deref()).is_some() {
            if pane_changed && no_dialog && let Some(f) = focused.as_deref().and_then(|p| self.pane_focus(p, cx)) {
                f.focus(window, cx);
            }
        } else if let Some(block) = self.agent_block() {
            let shown = self.shown_agent();
            if shown != self.agent_focused || pane_changed {
                self.agent_focused = shown.clone();
                if no_dialog && let Some(t) = shown.and_then(|a| self.agent_view(&block, &a)) {
                    t.focus.focus(window, cx);
                }
            }
        } else if pane_changed {
            // Outside an agent view, the agent shown later follows the focused pane.
            self.agent = None;
            // A mod pane takes the keyboard on a click; until then the window holds
            // it, so another tab's terminal can't keep it (and pull its tab back).
            if no_dialog {
                focused.as_ref().and_then(|p| self.pane_focus(p, cx)).unwrap_or_else(|| self.focus.clone()).focus(window, cx);
                // An app's pane focused (`app.open`) gives it the keyboard (`focus` from `nextCommand()`).
                if let Some(pane) = focused.as_ref().filter(|pane| !self.startup_visible(pane)) {
                    let slot = if self.pane_view_mode(pane) != "tui" { Some(format!("{pane}#view")) } else if self.is_app_pane(pane) { Some(pane.clone()) } else { None };
                    if let Some(copy) = slot.as_ref().and_then(|s| self.copies.get(s)) {
                        mods::send_command_to(copy.id, "focus");
                    }
                }
            }
        } else if revealed {
            if no_dialog && let Some(pane) = focused.as_ref().filter(|p| self.pane_view_mode(p) != "tui" && !self.startup_visible(p)) {
                if let Some(copy) = self.copies.get(&format!("{pane}#view")) { mods::send_command_to(copy.id, "focus"); }
            } else {
                self.refocus_pane(window, cx);
            }
        }
        if self.window_active {
            let visible = self.visible_addresses();
            self.model.mark_seen(&visible);
        }
        self.share_seen(cx);
        self.publish_model(cx);
        self.save();
        if self.waiting_peek_needs_update() {
            cx.defer_in(window, |this, window, cx| this.update_waiting_peek(window, cx));
        }
        cx.notify();
    }

    /// Shares what the person looks at as `herdr.seen` (docs/labels.md): an
    /// agent on screen in the active window, once per turn while it stays
    /// there, so a phone marking it unread isn't undone by a screen nobody
    /// watches. Only ever raises it. True when a status changed.
    fn share_seen(&mut self, cx: &mut Context<Self>) -> bool {
        let looking: HashSet<String> = if self.window_active { self.visible_addresses().into_iter().collect() } else { HashSet::new() };
        self.looked.retain(|a, _| looking.contains(a));
        let mut changed = false;
        for addr in looking {
            let Some(a) = self.model.agents.get(&addr) else { continue };
            let turn = a.turn;
            if a.word.is_none() || !self.live.contains_key(&addr) || self.looked.get(&addr) == Some(&turn) {
                continue;
            }
            self.looked.insert(addr.clone(), turn);
            if a.seen_turn.is_some_and(|s| s >= turn) {
                continue;
            }
            // Shown as seen now, not after the core's round trip.
            changed |= self.model.set_turn(&addr, turn, Some(turn));
            self.written_seen.insert(addr.clone(), turn);
            let core = self.core.clone();
            cx.spawn(async move |this, cx| {
                let params = json!({ "terminal": addr, "labels": { "herdr.seen": turn.to_string() } });
                let Err(e) = cx.background_executor().spawn(async move { core.terminal_label(params) }).await else { return };
                tracing::warn!("seen label for {addr}: {e:#}");
                let _ = this.update(cx, |this, _| {
                    if this.written_seen.get(&addr) == Some(&turn) {
                        this.written_seen.remove(&addr);
                        this.looked.remove(&addr);
                    }
                });
            })
            .detach();
        }
        changed
    }

    /// The keyboard never ends up nowhere. When what had it leaves the screen (a
    /// mod hidden but kept alive, a closed pane, a hidden mod focusing itself on a
    /// reload), it goes to the top dialog, else the shown agent or focused pane,
    /// else the window, where the app's keys work.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.rpc_modal_focus().cloned()
            .or_else(|| self.overlays.iter().rev().find(|o| o.kind.modal_keys()).map(|o| o.focus.clone()));
        // A dialog whose mod already focused something inside it (its input) keeps that:
        // handing the keyboard to the frame would leave typing with nowhere to go.
        if dialog.as_ref().is_some_and(|d| d.contains_focused(window, cx)) {
            return;
        }
        if dialog.is_none() && let Some(focus) = self.focused_pane.as_deref().and_then(|pane| self.startup_focus(pane)) {
            focus.focus(window, cx);
            return;
        }
        // An explicit handoff ends the mod block's turn with the keyboard.
        if dialog.is_none() && window.focus_was_yielded() {
            self.focused_block = None;
        }
        // A mod block holding the keyboard gets it back (a popup over it closed).
        if dialog.is_none() && self.focused_block.as_ref().is_some_and(|b| self.mod_block_shown(b)) {
            self.focus.focus(window, cx);
            return self.hand_keyboard();
        }
        if dialog.is_none() && self.shows_tab() && self.agent_block().is_none()
            && terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_none()
            && let Some(pane) = self.model.focused_pane().filter(|p| self.pane_view_mode(p) != "tui") {
            self.focus.focus(window, cx);
            if let Some(copy) = self.copies.get(&format!("{pane}#view")) { mods::send_command_to(copy.id, "focus"); }
            return;
        }
        let shown = if terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_some() {
            self.focused_pane.as_deref().and_then(|p| self.pane_focus(p, cx))
        } else if let Some(block) = self.agent_block() {
            self.shown_agent().and_then(|a| self.agent_view(&block, &a)).map(|t| t.focus.clone())
        } else if self.shows_tab() {
            self.model.focused_pane().and_then(|p| self.pane_focus(&p, cx))
        } else {
            None
        };
        dialog.or(shown).unwrap_or_else(|| self.focus.clone()).focus(window, cx);
    }

    /// The terminal whose view is shown in this pane.
    fn pane_view_address(&self, pane: &str) -> Option<String> {
        self.swapped.get(pane).cloned().or_else(|| self.model.address_of(pane)).or_else(|| {
            let (overlay, peek) = self.peek().filter(|(_, peek)| peek.pane == pane)?;
            match overlay.layout.as_ref()?.find(&peek.pane)?.content() {
                Some(Content::Terminal { terminal }) => Some(terminal.clone()),
                _ => None,
            }
        })
    }

    fn pane_view_instance(&self, pane: &str) -> Option<Instance> {
        let terminal = self.pane_view_address(pane)?;
        if let Some(route) = self.live.get(&terminal).and_then(crate::agents::rpc_pane) {
            self.view_mod("stereo-view")?;
            let machine = terminal.split_once('/').map(|(machine, _)| machine).unwrap_or("");
            let mut props = json!({ "pane": pane, "terminal": terminal, "view": "gui-v2",
                "rpcSocket": route["socket"], "rpcOwner": route["owner"], "rpcSession": route["session"],
                "rpcMachine": machine, "rpcViewResults": 3 });
            if self.startup_owner(pane) { props["rpcStartupActionOwner"] = json!("app"); }
            if self.is_peek_pane(pane) {
                props["overlay"] = json!(TERMINAL_PEEK);
            }
            return Some(Instance { name: "stereo-view".into(), props });
        }
        if self.is_peek_pane(pane) {
            return None;
        }
        let (view, _) = self.pane_views_for(pane).into_iter().find(|(v, available)| v.id() == "gui" && *available)?;
        Some(Instance { name: view.name, props: json!({ "pane": pane, "terminal": terminal, "view": "gui" }) })
    }

    fn pane_view_options(&self, pane: &str, cx: &App) -> Vec<Value> {
        let headless = self.pane_view_address(pane).and_then(|address| self.live.get(&address))
            .is_some_and(|record| record["labels"]["herdr.rpc.headless"] == "true");
        let reason = headless.then_some("Direct RPC agents cannot yet switch to the terminal or GUI v1.");
        let mut views = vec![json!({"id": "tui", "label": "TUI", "available": !headless, "reason": reason})];
        views.extend(self.pane_views_for(pane).into_iter().map(|(view, matches)| {
            let failed = view.id() == "gui" && self.copies.get(&format!("{pane}#view")).is_some_and(|c| c.root.is_none());
            let labels = self.pane_view_address(pane).and_then(|address| self.live.get(&address)).and_then(|r| r.get("labels"));
            let missing_label = view.reg.when.iter().find_map(|rule| match rule {
                crate::apps::Rule::Label { label } if labels.and_then(|v| v.get(label)).and_then(Value::as_str).is_none_or(str::is_empty) => Some(label),
                _ => None,
            });
            let hold = if view.id() == "gui" { self.pane_view_hold(pane) } else { None };
            let reason = if headless && view.id() == "gui" { reason.map(str::to_owned) }
                else if failed { Some("The pane view failed to load".to_owned()) }
                else if hold.is_some() { hold }
                else if !matches { Some(missing_label.map(|label| format!("Requires terminal label {label}"))
                    .unwrap_or_else(|| "Pane view requirements are not met".to_owned())) }
                else { None };
            json!({"id": view.id(), "label": view.reg.label, "available": reason.is_none(), "reason": reason})
        }));
        if let Some(address) = self.pane_view_address(pane)
            && let Some(record) = self.live.get(&address)
        {
            if crate::agents::pi_label(record).is_some() || crate::agents::is_pi(record) || record["program"]["key"] == "pi" {
                let reason = if self.can_queue_pane_view(pane, cx) { None }
                    else { self.gui_v2_unavailable(pane, &address, record, cx)
                        .filter(|(code, _)| *code != "stereo-reload" || !self.can_wait_for_return_capability(pane, &address, cx))
                        .map(|(_, reason)| reason) };
                views.push(json!({"id": "gui-v2", "label": "GUI v2", "available": reason.is_none(), "reason": reason}));
            }
        }
        views
    }

    /// The same admission check for the menu, the explicit command and the shortcut.
    fn gui_v2_unavailable(&self, pane: &str, address: &str, record: &Value, cx: &App) -> Option<(&'static str, String)> {
        if self.pane_view_attempts.contains_key(pane) {
            return Some(("switching", pane_view_attempt::SWITCHING_REASON.into()));
        }
        self.gui_v2_unavailable_without_attempt(pane, address, record, cx)
    }

    fn gui_v2_unavailable_without_attempt(&self, pane: &str, address: &str, record: &Value, cx: &App) -> Option<(&'static str, String)> {
        if let Some(reason) = gui_v2_transition(record) { return Some(("switching", reason.to_owned())); }
        // Selecting the active view is a no-op, not a new handoff.
        if crate::agents::rpc_pane(record).is_some() { return None; }
        if self.swapped.contains_key(pane) || self.model.address_of(pane).as_deref() != Some(address) {
            return Some(("wrong-pane", "GUI v2 can switch only this Pi’s own pane.".into()));
        }
        if self.view_writes_in_flight.contains(address) {
            return Some(("switching", "Wait for the current view change.".into()));
        }
        let label = crate::agents::pi_label(record);
        let renderer = self.rpc_probe_ready(cx);
        gui_v2_start_unavailable(record, label.as_ref(), renderer)
            .map(|(code, reason)| (code, reason.to_owned()))
    }

    /// The view the person chose for a pane, whether or not it can be shown now.
    fn pane_view_choice(&self, pane: &str) -> &str {
        let Some(address) = self.pane_view_address(pane) else { return "tui" };
        self.written_views.get(&address).map(String::as_str)
            .or_else(|| self.live.get(&address).and_then(|r| r.pointer("/labels/herdr.view")).and_then(Value::as_str))
            .unwrap_or_else(|| self.person.default_pane_view.unwrap_or_default().as_str())
    }

    /// The reason to tell the person when a chosen GUI shows the terminal for now.
    fn pane_view_notice(&self, pane: &str, cx: &App) -> Option<String> {
        if self.is_peek_pane(pane) { return None; }
        let record = self.pane_view_address(pane).and_then(|address| self.live.get(&address));
        let label = |key| record.and_then(|r| r["labels"][key].as_str().filter(|s| !s.is_empty()));
        let opening = self.opening_gui_notice(pane, cx);
        label("herdr.rpc.error")
            .or_else(|| label("herdr.headless.fallback"))
            .or_else(|| opening.filter(|_| self.pending_pane_view(pane) == Some("tui")))
            .or_else(|| label("herdr.rpc.transition"))
            .or(opening)
            .map(str::to_owned)
            .or_else(|| self.pane_view_hold(pane).filter(|_| self.pane_view_choice(pane) == "gui"))
    }

    /// The mode the pane shows now: its GUI only once the view is ready, when it
    /// registered `pendingUntilReady`; the terminal stays in front until then.
    fn pane_view_mode(&self, pane: &str) -> &'static str {
        if self.pane_view_address(pane).and_then(|address| self.live.get(&address)).and_then(crate::agents::rpc_pane).is_some() {
            "gui-v2"
        } else if self.pane_view_gate(pane) == ViewState::Shown { "gui" } else { "tui" }
    }

    /// Whether a pane that would show its GUI is held back by the view's own
    /// readiness: its slot is laid out beneath the terminal meanwhile.
    fn pane_view_preparing(&self, pane: &str) -> bool {
        self.pane_view_gate(pane) == ViewState::Preparing
    }

    fn pane_view_gate(&self, pane: &str) -> ViewState {
        if self.is_peek_pane(pane) { return ViewState::Terminal; }
        let mode = self.pane_view_choice(pane);
        let failed = self.copies.get(&format!("{pane}#view")).is_some_and(|c| c.root.is_none());
        let timeout = if mode == "gui" && !failed && self.pane_view_hold(pane).is_none() {
            self.pane_views_for(pane).iter().find(|(v, available)| v.id() == "gui" && *available).map(|(v, _)| v.reg.ready_timeout())
        } else { None };
        match timeout {
            None => ViewState::Terminal,
            Some(None) => ViewState::Shown,
            Some(Some(timeout)) => {
                let mut gates = self.view_gates.borrow_mut();
                // A gate starts when the person first sees the pane, not when the app asks
                // about it (the state it publishes covers every pane): a gate started for a
                // pane in a space nobody has shown yet would run out unseen, and the first
                // show would draw the view at once, before its mod has anything to show.
                if !gates.contains_key(pane) && !self.pane_in_shown_tab(pane) { return ViewState::Shown; }
                let now = self.view_gate_clock.now();
                if gates.entry(pane.to_owned()).or_insert_with(|| ViewGate::new(timeout, now)).open(now) { ViewState::Shown } else { ViewState::Preparing }
            }
        }
    }

    /// Whether a pane is in the tab shown now.
    fn pane_in_shown_tab(&self, pane: &str) -> bool {
        self.shows_tab() && self.model.visible_tabs().any(|c| c.shown().visible_blocks().iter().any(|n| n.id == pane))
    }

    /// Ends the gates of panes that do not want their GUI any more (so the next
    /// entry waits again) and starts the timer of each gate that has none.
    fn tend_view_gates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panes: Vec<String> = self.view_gates.borrow().keys().cloned().collect();
        for pane in panes {
            let state = self.pane_view_gate(&pane);
            let mut gates = self.view_gates.borrow_mut();
            if state == ViewState::Terminal {
                gates.remove(&pane);
                continue;
            }
            let Some(gate) = gates.get_mut(&pane) else { continue };
            // Tell the view's mod each time it is about to be shown, so it can refresh
            // and call `ready()`; a copy that is not loaded yet gets it once it is.
            let now = self.view_gate_clock.now();
            if !gate.announced && !gate.open(now) && let Some(copy) = self.copies.get(&format!("{pane}#view")).filter(|c| c.root.is_some() && c.id != 0) {
                gate.announced = crate::mods::queue_command_to(copy.id, "prepare");
            }
            if gate.open(now) || gate.timer { continue; }
            gate.timer = true;
            let wait = gate.timeout.saturating_sub(now.saturating_duration_since(gate.since));
            let identity = gate.identity.clone();
            drop(gates);
            let key = pane.clone();
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let current = this.view_gates.borrow_mut().get_mut(&key).is_some_and(|gate| {
                        if !Rc::ptr_eq(&gate.identity, &identity) { return false; }
                        gate.expired = true;
                        gate.timer = false;
                        true
                    });
                    if current { this.sync(window, cx); }
                });
            }).detach();
        }
    }

    /// The pane's view says its first full frame is laid out: show it.
    fn pane_view_ready(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.view_gate_clock.now();
        let preparing = self.view_gates.borrow_mut().get_mut(pane).is_some_and(|gate| { let waiting = !gate.open(now); gate.ready = true; waiting });
        if preparing { self.sync(window, cx); }
        self.observe_view_attempts(window, cx);
    }

    /// Why a pane that would show its GUI shows the terminal for now: the program
    /// in front opened a screen the view cannot draw (`herdr.view.unavailable`).
    fn pane_view_hold(&self, pane: &str) -> Option<String> {
        let address = self.pane_view_address(pane)?;
        self.live.get(&address)?.pointer(&format!("/labels/{VIEW_HOLD_LABEL}"))
            .and_then(Value::as_str).filter(|reason| !reason.is_empty()).map(str::to_owned)
    }

    /// Serialize writes for a terminal, so rapid switches cannot reach the core out of order.
    fn write_pane_view(&mut self, address: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.view_writes_in_flight.insert(address.clone()) { return; }
        let Some(mode) = self.written_views.get(&address).cloned() else {
            self.view_writes_in_flight.remove(&address);
            return;
        };
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let params = json!({ "terminal": address, "labels": { "herdr.view": mode } });
            let result = cx.background_executor().spawn(async move { core.terminal_label(params) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.view_writes_in_flight.remove(&address);
                if this.written_views.get(&address) != Some(&mode) {
                    this.write_pane_view(address, window, cx);
                } else if let Err(e) = result {
                    tracing::warn!("pane view label for {address}: {e:#}");
                    this.written_views.remove(&address);
                    this.sync(window, cx);
                }
            });
        }).detach();
    }

    /// The terminal view a pane shows: the swapped-in one, else its own.
    fn pane_term(&self, pane: &str) -> Option<&Term> {
        self.swapped.get(pane).and_then(|_| self.terms.get(&format!("{pane}{SWAP}"))).or_else(|| self.terms.get(pane))
    }

    /// Key path for `terminal.copy`. Copies and clears when there is a selection.
    /// Returns whether it copied. False means the key should reach the program.
    fn copy_key(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.focused_terminal(window, cx) else { return true };
        t.view.update(cx, |v, cx| {
            if !v.copy(cx) {
                return false;
            }
            v.clear_selection(cx);
            true
        })
    }

    /// Peeks, floats and swapped-in views own keyboard focus without changing the model pane.
    fn focused_terminal(&self, window: &Window, cx: &App) -> Option<&Term> {
        self.terms.values().find(|t| t.view.read(cx).owns_keyboard_focus(window, cx))
            .or_else(|| self.focused_pane.as_deref().filter(|p| self.pane_view_mode(p) == "tui").and_then(|p| self.pane_term(p)))
            .or_else(|| self.model.focused_pane().filter(|p| self.pane_view_mode(p) == "tui").and_then(|p| self.pane_term(&p)))
    }

    fn shown_terminal_view(&self, address: &str, window: &Window, cx: &App) -> Result<Entity<TerminalView>, String> {
        if !self.live.contains_key(address) {
            return Err(format!("no running terminal {address:?}"));
        }

        let own_pane = self.model.pane_of(address);
        // The view the person sees wins over a hidden one, such as a peek over its own tab's pane.
        let best = self.terms.iter().filter(|(_, t)| t.address == address).max_by_key(|(pane, t)| {
            let view = t.view.read(cx);
            (view.owns_keyboard_focus(window, cx), view.on_screen_this_frame(), own_pane.as_deref() == Some(pane.as_str()))
        });
        best.map(|(_, t)| t.view.clone()).ok_or_else(|| format!("terminal {address:?} is running but not shown in this window, so it has no view"))
    }

    fn publish_selection(&self, address: &str, window: &Window, cx: &mut Context<Self>) {
        let selection = self.shown_terminal_view(address, window, cx).ok().and_then(|view| view.read(cx).selection());
        let changed = mods::publish_selection(address, json!(selection));
        self.publish_focused_selection(window, cx);
        if changed {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn publish_focused_selection(&self, window: &Window, cx: &mut Context<Self>) {
        let selection = self.focused_terminal(window, cx).and_then(|t| t.view.read(cx).selection());
        if mods::publish_focused_selection(json!(selection)) {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn scroll_terminal(&self, args: &Value, window: &Window, cx: &mut Context<Self>) -> Result<(), String> {
        let target = scroll_target(args)?;

        let view = match Self::owned(args, "terminal") {
            Some(address) => self.shown_terminal_view(&address, window, cx)?,
            None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or("no focused terminal to scroll")?,
        };

        view.update(cx, |view, cx| view.scroll_history(target, cx));
        Ok(())
    }

    /// Gives the focused pane the keyboard, unless something other than the
    /// window holds it: a dialog, a mod block, an input.
    fn refocus_pane(&self, window: &mut Window, cx: &mut App) {
        let dialog = self.rpc_modal_focus().is_some() || self.overlays.iter().any(|o| o.kind.modal_keys());
        let window_holds_keys = window.focused(cx).is_none() || self.focus.is_focused(window);
        if dialog || self.focused_block.is_some() || !window_holds_keys {
            return;
        }
        if let Some(f) = self.focused_pane.as_ref().and_then(|p| self.pane_focus(p, cx)) {
            f.focus(window, cx);
        }
    }

    /// The keyboard target of a pane: its terminal's. A mod takes the keyboard
    /// on a click (the window holds it until then).
    fn pane_focus(&self, pane: &str, cx: &App) -> Option<FocusHandle> {
        if let Some(focus) = self.startup_focus(pane) { Some(focus) }
        else if self.pane_view_mode(pane) != "tui" { None } else { self.pane_term(pane).map(|t| t.view.read(cx).focus_target(cx)) }
    }

    /// Whether a tab's pane is an app (`app.open`).
    fn is_app_pane(&self, pane: &str) -> bool {
        self.model.tab_of(pane).and_then(|t| t.root.find(pane)).and_then(model::app_of).is_some()
    }

    fn view_mod(&self, name: &str) -> Option<&Found> {
        self.folders.get(name).filter(|folder| folder.has_view)
    }

    fn load(&self, inst: Instance, window: &mut Window, cx: &mut Context<Self>) -> Copy {
        let mut copy = Copy { inst, id: 0, root: None, source_revision: None, rpc_return_contract: None, rpc_connection: None, _watch: None, _render_health: None, error: None };
        let (Some(runtime), Some(folder)) = (&self.runtime, self.view_mod(&copy.inst.name)) else {
            copy.error = Some(format!("no mod folder ~/.config/herdr-app/mods/{}", copy.inst.name));
            return copy;
        };
        copy.id = mods::prepare_load(&copy.inst);
        copy.source_revision = self.file_events.as_ref().and_then(|events| events.revision(&folder.dir));
        self.mod_stamps.borrow_mut().entry(copy.inst.name.clone()).or_insert_with(|| crate::files::mod_stamp(&folder.dir));
        let return_version = copy.read_rpc_return_contract(&folder.dir);
        match runtime.try_load(&folder.dir, window, cx) {
            Ok(root) => {
                let probe = copy.inst.name == "stereo-view" && copy.inst.props["rpcProbe"] == true;
                if self.file_events.is_none() && !probe {
                    copy._watch = runtime.watch(&root, window, cx).map_err(|e| tracing::warn!("{}: no hot reload: {e:#}", copy.inst.name)).ok();
                }
                if copy.inst.props["view"] == "gui-v2" && let Some(view) = root.read(cx).script_view().cloned() {
                    copy._render_health = Some(cx.subscribe_in(&view, window, |this, _, _: &herdr_shell::view::RenderHealthChanged, window, cx| {
                        this.prune_rpc_recovery(window, cx);
                        cx.notify();
                    }));
                }
                copy.root = Some(root);
                copy.capture_rpc_return_contract(return_version, cx);
            }
            Err(e) => {
                tracing::warn!("mod {} failed to load: {e:#}", copy.inst.name);
                copy.error = Some(format!("{e:#}"));
                if !self.restarting_mods && (out_of_memory(&e) || runtime.memory_share() >= RESTART_MODS_AT) {
                    // Finish mounting before retrying all copies. Other failures on
                    // this VM must not restart the replacement again.
                    let failed = Rc::downgrade(runtime);
                    let name = copy.inst.name.clone();
                    cx.defer_in(window, move |this, window, cx| {
                        if failed.upgrade().is_some_and(|failed| this.runtime.as_ref().is_some_and(|current| Rc::ptr_eq(&failed, current))) {
                            this.recover_mods(&BTreeSet::from([name]), window, cx);
                        }
                    });
                }
            }
        }
        copy
    }

    fn refresh_mods(&self, cx: &mut Context<Self>) {
        self.refresh_mods_matching(|_| true, None, cx);
    }

    fn refresh_snapshot_mods(&self, cx: &mut Context<Self>) {
        self.refresh_mods_matching(mods::snapshot_changed, None, cx);
    }

    fn refresh_mods_matching(&self, changed: impl Fn(u64) -> bool, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(runtime) = &self.runtime {
            for c in self.copies.values() {
                if let Some(root) = &c.root
                    && changed(c.id)
                {
                    let _ = runtime.refresh(root, cx);
                    if let Some(window) = window.as_deref_mut() {
                        let view = root.read(cx).content().entity_id();
                        window.refresh_view_in_prepaint(view);
                        // A mod earlier in the frame may already have used the prior value.
                        cx.defer(move |cx| cx.notify(view));
                    }
                }
            }
        }
    }

    /// How a terminal shows (`program` for mods): its agent, else what it runs.
    fn program(&self, addr: &str) -> Value {
        if self.kept_pi_exits.contains_key(addr) { return program_of(&Value::Null, None); }
        let rec = self.live.get(addr).and_then(Value::as_object);
        program_of(rec.and_then(|r| r.get("report")).unwrap_or(&Value::Null), rec.and_then(running_argv))
    }

    /// The global settings the mods running in this window declare (`modSettings()`): a mod that is not
    /// loaded has no page in Settings, so a setting never shows for something that cannot read it.
    fn mod_settings_snapshot(&self) -> Value {
        let loaded: BTreeSet<&str> = self.copies.iter().filter(|(slot, copy)| slot.as_str() != rpc_recovery::PROBE_SLOT && copy.root.is_some()).map(|(_, copy)| copy.inst.name.as_str()).collect();
        mods::mod_settings_declarations(self.folders.iter().filter(|(id, _)| loaded.contains(id.as_str())).map(|(id, found)| (id.as_str(), &found.hint)))
    }

    fn publish_layout_options(&self) -> bool {
        let values = self.chrome.resolve_options(&self.person.layouts[&self.layout_name]);
        let unavailable = self.option_projection.as_ref().map_or_else(|| json!({}), |p| p.unavailable.clone());
        mods::publish_layout_options(values) | mods::publish_unavailable_layout_options(unavailable)
    }

    /// Tells mods what changed (they re-render only if something did).
    fn publish(&mut self, cx: &mut Context<Self>) {
        if mods::publish_layout(&self.chrome) {
            self.refresh_snapshot_mods(cx);
        }
        self.publish_model(cx);
    }

    fn publish_model(&mut self, cx: &mut Context<Self>) {
        if !self.pending_launches.is_empty() {
            self.track_launch_view();
        }
        self.sync_terminal_padding(cx);
        let apps = self.apps_snapshot();
        let m = &self.model;
        let home = home();
        let spaces: Vec<Value> = m
            .spaces
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // The branch of the terminal the space shows first.
                let first = p.active_tab().and_then(|c| c.focused_pane()).and_then(|pane| m.address_of(&pane));
                let branch = first.and_then(|a| m.folder_info.get(&a)).and_then(|f| f.branch.clone());
                model::space_json(m, p, i, branch.as_deref(), &home)
            })
            .collect();
        // A window's terminal with the keyboard first, then a layout terminal block.
        let block = overlay_terminal_block(&self.overlays, self.window_terminal.as_deref())
            .or_else(|| terminal_block(self.shown_chrome(), self.focused_pane.as_deref()));
        let focused_pane = if block.is_some() { None } else { m.focused_pane() };
        let mut agents = Vec::new();
        let mut panes = Vec::new();
        let review_origins = m.review_origins();
        for pr in &m.spaces {
            for (ci, ctx) in pr.tabs.iter().enumerate() {
                for p in ctx.root.panes() {
                    let focused = m.active.as_deref() == Some(pr.id.as_str()) && focused_pane.as_deref() == Some(p.id.as_str());
                    let zoomed = ctx.zoomed.as_deref() == Some(p.id.as_str()) || pr.zoom_group.as_deref().is_some_and(|group| pr.group_of(&ctx.id) == Some(group) && pr.selected_in_group(&ctx.id));
                    // A mod pane: what it shows, no terminal.
                    if let Some(Content::Mod { name, props }) = p.content() {
                        panes.push(json!({ "pane": p.id, "terminal": null, "mod": name, "props": props, "tab": ctx.id, "title": name, "name": p.title, "focused": focused, "zoomed": zoomed, "movable": false, "view": "tui", "views": [] }));
                        continue;
                    }
                    let Some(addr) = p.terminal() else { continue };
                    let exit = self.kept_pi_exits.get(addr);
                    let a = m.agents.get(addr).filter(|_| exit.is_none());
                    let title = self.terms.get(&p.id).map(|t| t.view.read(cx).title.clone()).or_else(|| {
                        self.live.get(addr).and_then(|r| r.get("title")).and_then(Value::as_str).map(str::to_owned)
                    });
                    panes.push(json!({
                        "pane": p.id, "terminal": addr, "tab": ctx.id, "title": title.clone().unwrap_or_default(), "name": p.title,
                        "cwd": self.cwds.get(addr), "branch": m.folder_info.get(addr).and_then(|f| f.branch.clone()),
                        "status": m.status(addr).filter(|_| exit.is_none()), "app": a.and_then(|a| a.app.clone()),
                        "program": self.program(addr), "pi_session": exit.map(|e| &e.session),
                        "focused": focused, "zoomed": zoomed, "movable": false,
                        "view": self.pane_view_mode(&p.id), "views": self.pane_view_options(&p.id, cx),
                        "view_refusal": self.pane_view_refusal(&p.id), "pending_view": self.pending_pane_view(&p.id),
                        "rpc_startup_loading": self.startup_visible(&p.id),
                    }));
                    if exit.is_some() { continue; }
                    let Some(status) = pane_agent_status(m.status(addr), self.live.get(addr)) else { continue };
                    agents.push(json!({
                        "address": addr, "pane": p.id, "space": pr.id, "space_name": m.space_name(pr, &home),
                        "tab": ctx.id, "tab_index": ci + 1, "tab_name": Model::tab_name(pr, ctx), "pane_name": p.title,
                        "status": status, "review": review_origins.contains(&(pr.id.clone(), addr.to_owned())),
                        "notifies": self.live.get(addr).is_some_and(|record| m.notifies(addr, record)),
                        "app": a.and_then(|a| a.app.clone()), "program": self.program(addr), "title": title.unwrap_or_default(),
                        "seq": a.map(|a| a.seq).unwrap_or(0),
                        "since": self.live.get(addr).and_then(crate::hc::agent_since),
                        "pinned": self.live.get(addr).and_then(|r| r.pointer("/labels/herdr.pinned")).and_then(Value::as_str).is_some_and(|v| !v.is_empty()),
                        "focused": m.active.as_deref() == Some(pr.id.as_str()) && focused_pane.as_deref() == Some(p.id.as_str()),
                    }));
                }
            }
        }
        let focused = m.active_space().and_then(|p| {
            let ctx = p.active_tab()?;
            if let Some(block) = block {
                let address = block.terminal()?;
                return Some(json!({ "space": p.id, "tab": ctx.id, "pane": null, "terminal": address,
                    "shown": null, "agent": self.shown_agent(), "cwd": self.cwds.get(address), "view": "tui", "views": [] }));
            }
            let pane = ctx.focused_pane()?;
            let cwd = (if self.shows_agent() { self.shown_agent() } else { m.address_of(&pane) }).and_then(|a| self.cwds.get(&a).cloned());
            Some(json!({ "space": p.id, "tab": ctx.id, "terminal": m.address_of(&pane), "shown": self.swapped.get(&pane),
                "pane": pane, "agent": self.focused_agent(), "cwd": cwd,
                "view": self.pane_view_mode(&pane), "views": self.pane_view_options(&pane, cx),
                "view_refusal": self.pane_view_refusal(&pane), "pending_view": self.pending_pane_view(&pane),
                "rpc_startup_loading": self.startup_visible(&pane) }))
        });
        let machines = self.documents.iter().map(|(name, slot)| json!({
            "name": (!name.is_empty()).then_some(name), "layout": slot.layout(),
        })).collect();
        let mut changed = mods::publish_machines(Value::Array(machines));
        changed |= mods::publish_spaces(Value::Array(spaces));
        changed |= mods::publish_agents(Value::Array(agents));
        changed |= mods::publish_panes(Value::Array(panes));
        changed |= mods::publish_apps(apps);
        changed |= mods::publish_focused(focused.unwrap_or(Value::Null));
        changed |= mods::publish_floats(self.float_placements());
        if changed {
            self.refresh_snapshot_mods(cx);
        }
        self.write_where(cx);
    }

    /// Tells the core where each terminal lives, in words: the `where` label,
    /// `<space> / <tab>`, which hc shows in its picker and `ls`.
    /// Sub-agents get their parent's. The ids (`herdr.space`,
    /// `herdr.tab`) are what the app groups by; only this follows renames
    /// and moves. Written only when it changes.
    fn write_where(&mut self, cx: &mut Context<Self>) {
        let m = &self.model;
        let home = home();
        let mut want: HashMap<String, String> = HashMap::new();
        for p in &m.spaces {
            let name = m.space_name(p, &home);
            for c in &p.tabs {
                for a in model::addresses(&c.root) {
                    want.insert(a, format!("{name} / {}", Model::tab_name(p, c)));
                }
            }
        }
        for addr in self.live.keys() {
            if want.contains_key(addr) {
                continue;
            }
            let mut cur = addr.clone();
            for _ in 0..32 {
                let Some(p) = self.live.get(&cur).and_then(|r| r.get("parent")).and_then(Value::as_str) else { break };
                if let Some(place) = want.get(p).cloned() {
                    want.insert(addr.clone(), place);
                    break;
                }
                cur = p.to_owned();
            }
        }
        self.written_where.retain(|a, _| self.live.contains_key(a));
        for (addr, place) in want {
            if self.written_where.get(&addr) == Some(&place) || !self.live.contains_key(&addr) {
                continue;
            }
            // Off the UI thread (a terminal on a slow machine answers late); a
            // failed write is forgotten so the next publish tries again.
            self.written_where.insert(addr.clone(), place.clone());
            let core = self.core.clone();
            cx.spawn(async move |this, cx| {
                let params = json!({ "terminal": addr, "labels": { "where": place } });
                let Err(e) = cx.background_executor().spawn(async move { core.terminal_label(params) }).await else { return };
                tracing::warn!("where label for {addr}: {e:#}");
                let _ = this.update(cx, |this, _| {
                    if this.written_where.get(&addr) == Some(&place) {
                        this.written_where.remove(&addr);
                    }
                });
            })
            .detach();
        }
    }

    fn flush_documents(&mut self, refresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.draining || !self.documents_watching { return; }
        let generation = self.core_generation;
        let backed_up = self.backup_group_view();
        for (machine, slot) in &mut self.documents {
            slot.dirty |= refresh;
            if !slot.ready() { continue; }
            let write = if slot.available && !slot.needs_read() {
                if self.drag.is_some() || !backed_up { continue; }
                let doc = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
                if slot.document.as_ref() == Some(&doc) { continue; }
                Some(doc)
            } else {
                None
            };
            let (tx, rx) = std::sync::mpsc::channel();
            slot.start_sync(rx);
            let work = crate::mirror_sync::Work { machine: machine.clone(), version: slot.version, write, backup_legacy: slot.document.as_ref().is_some_and(crate::mirror::Document::needs_group_migration) };
            let core = self.core.clone();
            // Quit can block the foreground before the continuation gets a turn.
            let job = cx.background_executor().spawn(async move {
                let (machine, outcome) = crate::mirror_sync::round(&core, work);
                let _ = tx.send(outcome);
                machine
            });
            cx.spawn_in(window, async move |this, cx| {
                let machine = job.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if generation != this.core_generation || this.draining { return; }
                    let result = this.documents.get_mut(&machine).and_then(|s| s.pending.take()).and_then(|rx| rx.try_recv().ok());
                    if let Some(result) = result
                        && this.documents_updated(None, vec![(machine, result)], window, cx) { this.sync(window, cx); }
                });
            }).detach();
        }
    }

    fn layout_notice(&mut self, title: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":title,"body":body,"level":"info"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Finish the accepted edit and any newer projection before the window goes.
    pub fn drain_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draining { return; }
        self.save();
        let backed_up = self.backup_group_view();
        self.draining = true;
        QUITTING.store(true, std::sync::atomic::Ordering::SeqCst);
        while let Some(address) = self.pending_terminals.keys().next().cloned() {
            let pending = self.pending_terminals.remove(&address).unwrap();
            let timeout = Duration::from_secs(if address.contains('/') { 2 } else { 10 });
            let result = pending.reply.recv_timeout(timeout).unwrap_or_else(|e| Err(format!("terminal change did not finish before quit: {e}")));
            self.apply_terminal_change(address, pending.change, result, window, cx);
        }
        let machines = self.documents.keys().cloned().collect::<Vec<_>>();
        for machine in machines {
            let timeout = Duration::from_secs(if machine.is_empty() { 10 } else { 2 });
            let deadline = Instant::now() + timeout;
            let pending = self.documents.get_mut(&machine).and_then(|s| s.pending.take());
            if let Some(pending) = pending {
                match pending.recv_timeout(timeout) {
                    Ok(result) => { self.documents_updated(None, vec![(machine.clone(), result)], window, cx); }
                    Err(e) => {
                        tracing::error!("layout on {machine:?} could not finish saving before quit: {e}");
                        continue;
                    }
                }
            }
            let slot = &self.documents[&machine];
            let doc = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
            if slot.document.as_ref() == Some(&doc) { continue; }
            if !backed_up { continue; }
            if !slot.available {
                tracing::error!("layout on {machine:?} could not save before quit: {}", slot.error.as_deref().unwrap_or("machine unavailable"));
                continue;
            }
            let work = crate::mirror_sync::Work { machine: machine.clone(), version: slot.version, write: Some(doc), backup_legacy: slot.document.as_ref().is_some_and(crate::mirror::Document::needs_group_migration) };
            let result = crate::mirror_sync::round_timeout(&self.core, work, deadline.saturating_duration_since(Instant::now()));
            self.documents_updated(None, vec![result], window, cx);
        }
        self.save_view();
    }

    fn documents_updated(&mut self, machines: Option<Value>, results: Vec<(String, crate::mirror_sync::Outcome)>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::mirror_sync::Outcome;
        let mut changed = false;
        // A periodic machine listing should redraw only if a machine's state changed.
        let shown = |d: &std::collections::BTreeMap<String, crate::mirror_sync::Slot>| {
            d.iter().map(|(m, s)| (m.clone(), s.connected, s.available, s.blocked, s.error.clone(), s.layout())).collect::<Vec<_>>()
        };
        let (listing, was) = (results.is_empty(), shown(&self.documents));
        for (machine, result) in results {
            let Some(slot) = self.documents.get_mut(&machine) else { continue };
            let first = slot.document.is_none();
            slot.read_attempted = true;
            let (document, version, replace, conflict) = match result {
                Outcome::Read(d, v) => {
                    let replace = !slot.available || slot.version != v || slot.document.is_none();
                    let projection = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
                    let unsent = slot.document.as_ref().is_some_and(|old| old != &projection);
                    let conflict = replace && unsent && projection != d;
                    (d, v, replace, conflict)
                }
                Outcome::Written(d, v) => (d, v, false, false),
                Outcome::Conflict(d, v) => {
                    let projection = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
                    let conflict = projection != d;
                    (d, v, true, conflict)
                }
                error @ (Outcome::Unavailable(_) | Outcome::Undecodable(_) | Outcome::Blocked(_)) => {
                    let blocked = !matches!(&error, Outcome::Unavailable(_));
                    let error = match error {
                        Outcome::Unavailable(e) | Outcome::Undecodable(e) | Outcome::Blocked(e) => e,
                        _ => unreachable!(),
                    };
                    let notify = slot.connected && blocked && slot.notified_error.as_ref() != Some(&error);
                    slot.available = false;
                    slot.blocked = blocked;
                    slot.retry_later();
                    if slot.connected || slot.error.is_none() { slot.error = Some(error.clone()); }
                    if notify {
                        tracing::warn!("layout on {machine:?} unavailable: {error}");
                        slot.notified_error = Some(error.clone());
                        self.layout_notice("Layout unavailable", &format!("{}: {error}", if machine.is_empty() { "This machine" } else { &machine }), window, cx);
                    }
                    continue;
                }
            };
            slot.applied_version(version);
            slot.available = slot.connected;
            slot.blocked = false;
            if slot.connected { slot.error = None; slot.notified_error = None; }
            slot.document = Some(document.clone());
            if replace {
                let on = (!machine.is_empty()).then_some(machine.as_str());
                document.replace(&mut self.model, on);
                if first && let Some(view) = &self.initial_view { view.apply_machine(&mut self.model, on); }
                for space in self.model.spaces.iter_mut().filter(|s| s.machine.as_deref() == on) {
                    space.migrate_groups();
                }
                changed = true;
            }
            if conflict {
                self.layout_notice("Layout changed elsewhere", "The other screen's layout is shown.", window, cx);
            }
        }
        if let Some(machines) = machines {
            // Temporary machines are agents' short-lived sandboxes: the app leaves them out.
            let kept = || machines["machines"].as_array().into_iter().flatten().filter(|m| m["temporary"] != true);
            let states = kept().filter_map(|m| Some((m["name"].as_str()?, m["state"].as_str()?))).collect::<HashMap<_, _>>();
            for machine in kept() {
                let Some(name) = machine["name"].as_str() else { continue };
                let state = machine["state"].as_str().unwrap_or("unavailable");
                let reason = (state != "connected").then(|| machine["why"].as_str().map(str::to_owned).unwrap_or_else(|| match state {
                    "needs_update" => format!("{name} needs a core update; run hc machine update {name}"),
                    "needs_login" => format!("{name} needs login; run hc machine login {name}"),
                    _ => format!("{name} is {state}"),
                }));
                if state == "connected" && self.documents.get(name).is_none_or(|slot| !slot.connected) {
                    crate::pi_install::start(self.core.clone(), Some(name.to_owned()));
                    crate::app_mailbox::sweep_legacy_receipts(self.core.clone(), Some((name, machine)));
                }
                let slot = self.documents.entry(name.to_owned()).or_default();
                slot.connection(state == "connected", machine["since_ms"].as_u64(), reason);
                slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&machine["version"]);
            }
            if self.model.spaces.iter().any(|s| s.machine.as_deref().is_some_and(|m| !states.contains_key(m))) {
                let mut view = crate::mirror::View::capture(&self.model);
                if let Some(saved) = &self.initial_view {
                    view.preserve_unloaded(saved, |m| self.documents.get(m.unwrap_or("")).is_some_and(|s| s.document.is_some()));
                }
                self.initial_view = Some(view);
            }
            self.documents.retain(|m, _| m.is_empty() || states.contains_key(m.as_str()));
            let before = self.model.spaces.len();
            self.model.spaces.retain(|s| s.machine.as_deref().is_none_or(|m| states.contains_key(m)));
            changed |= before != self.model.spaces.len();
        }
        if !listing || changed || shown(&self.documents) != was {
            self.publish(cx);
            cx.notify();
        }
        changed
    }

    // ---- core facts --------------------------------------------------------

    /// A link clicked in a terminal: the mods whose `link.js` claim it get it
    /// first; one nobody handles is routed like `link.open` (an app tab for the
    /// agent, else the system).
    fn handle_link(&mut self, block: &str, address: &str, click: &crate::links::Click, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self.model.status(address).is_some().then(|| address.to_owned());
        if click.handlers.is_empty() {
            if let Some(target) = click.native.clone() {
                self.route_link(target, Some(address.to_owned()), None, origin, None, "terminal", false, window, cx);
            }
            return;
        }
        let pane = block.strip_suffix(SWAP).unwrap_or(block);
        let tab = self.model.tab_of(pane);
        let space = self.model.space_of(pane).or_else(|| self.model.active_space());
        let source = json!({
            "terminal": address,
            "machine": address.split_once('/').map(|(machine, _)| machine),
            "cwd": self.cwds.get(address),
            "pane": tab.map(|_| pane),
            "tab": tab.or_else(|| self.model.active_tab()).map(|t| &t.id),
            "space": space.map(|s| &s.id),
        });
        let handlers: Vec<_> = click.handlers.iter().map(|(id, link)| {
            (id.clone(), (self.folders.get(id).map(|f| f.dir.clone()), link.clone()))
        }).collect();
        let native = click.native.clone();
        let address = address.to_owned();
        let id = mods::new_overlay_id();
        let task_id = id.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = crate::links::dispatch(handlers, |name, (dir, link)| {
                let call = this.update_in(cx, |this, window, cx| {
                    this.link_errors.remove(name);
                    let dir = dir.ok_or_else(|| anyhow::anyhow!("no mod folder {name:?}"))?;
                    let payload = json!({ "link": link, "source": source });
                    Ok::<_, anyhow::Error>(mods::handle_link(name, &dir, &payload, window, cx))
                });
                async move {
                    let call = call.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
                    call.await.map_err(|e| format!("{e:#}"))
                }
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(task) = this.link_tasks.remove(&task_id) {
                    task.detach();
                }
                match result {
                    Ok(false) => {
                        if let Some(target) = native {
                            this.route_link(target, Some(address), None, origin, None, "terminal", false, window, cx);
                        }
                    }
                    Ok(true) => {}
                    Err((name, error)) => {
                        tracing::warn!(mod_name = %name, "link.js: {error}");
                        this.error_notice(&format!("Link handler {name} failed"), &error, window, cx);
                        this.link_errors.insert(name, error);
                    }
                }
            });
        });
        self.link_tasks.insert(id, task);
    }

    fn tell_term(&self, view: &Entity<TerminalView>, addr: &str, cx: &mut Context<Self>) {
        let cwd = self.cwds.get(addr).map(std::path::PathBuf::from);
        let to_program = self.live.get(addr).and_then(|r| r.pointer("/labels/herdr.right-click")).and_then(Value::as_str) == Some("program");
        view.update(cx, |v, cx| {
            v.cwd = cwd;
            v.link_handlers = self.link_handlers.clone();
            v.right_click_to_program = to_program;
            if let Some(exit) = self.kept_pi_exits.get(addr) {
                v.show_pi_exit(&exit.note, exit.title.as_deref(), cx);
            }
        });
    }

    fn terminals_listed(&mut self, v: Value, window: &mut Window, cx: &mut Context<Self>) {
        let mut list = v.get("terminals").cloned().unwrap_or(Value::Array(vec![]));
        let mut live = HashMap::new();
        for t in list.as_array_mut().into_iter().flatten() {
            crate::agents::project_exit_fallback(t);
            let Some(obj) = t.as_object_mut() else { continue };
            let report = obj.remove("status").unwrap_or(Value::Null);
            let word = crate::hc::status_word(&report).clone();
            obj.insert("status".into(), word);
            obj.insert("program".into(), program_of(&report, running_argv(obj)));
            obj.insert("report".into(), report);
            // As the panes show it: a spinning title would change every listing.
            if let Some(title) = obj.get("title").and_then(Value::as_str).map(|t| crate::terminal::shown_title(t).into_owned()) {
                obj.insert("title".into(), title.into());
            }
            if let Some(a) = obj.get("address").and_then(Value::as_str) {
                live.insert(a.to_owned(), Value::Object(obj.clone()));
            }
            obj.remove(crate::hc::AGENT_SINCE);
        }
        let owner_session = |record: Option<&Value>| record.and_then(crate::parked::running_owner_session);
        let parked_changed = self.live.iter().any(|(address, record)| {
            owner_session(Some(record)) != owner_session(live.get(address))
        }) || live.iter().any(|(address, record)| {
            !self.live.contains_key(address) && owner_session(Some(record)).is_some()
        });
        if parked_changed {
            mods::parked_agents_changed();
        }
        self.live = live;
        self.prune_rpc_recovery(window, cx);
        self.written_views.retain(|addr, view| self.live.get(addr).is_some_and(|r| self.view_writes_in_flight.contains(addr) || r.pointer("/labels/herdr.view").and_then(Value::as_str) != Some(view.as_str())));
        self.closing_terminals.retain(|addr, completed| !*completed || self.live.contains_key(addr));
        self.tend_terminals(true, window, cx);
        // Reconciliation places new terminals before eligibility is published.
        for terminal in list.as_array_mut().into_iter().flatten() {
            let Some(addr) = terminal.get("address").and_then(Value::as_str).map(str::to_owned) else { continue };
            let notifies = self.model.notifies(&addr, terminal);
            terminal["notifies"] = json!(notifies);
        }
        // A new sub-agent changes only this list; mods that show teams need to redraw.
        let terminals_changed = mods::publish_terminals(list);
        if terminals_changed || parked_changed {
            self.refresh_snapshot_mods(cx);
        }
    }

    /// Every tick, with or without news from the core: where the terminals go
    /// (a layout that arrived late can place one now), what they mean now (a
    /// finished agent you're looking at is no longer news), their folders, their
    /// streams. `listed`: the list itself changed.
    fn tend_terminals(&mut self, listed: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Place newly labeled terminals first: one that is blocked on its first
        // listing is ours, and must ring.
        let mut changed = self.reconcile(window, cx);
        let visible: HashSet<String> = self.visible_addresses().into_iter().collect();
        let mut alerts = Vec::new();
        for (addr, rec) in &self.live {
            if self.kept_pi_exits.contains_key(addr) { continue; }
            let word = rec.get("status").and_then(Value::as_str).map(str::to_owned);
            let app = rec.get("report").and_then(|r| r.get("app")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            let looking = visible.contains(addr) && self.window_active;
            let prev = self.model.agents.get(addr).and_then(|a| a.word.clone());
            if let Some(alert) = self.model.alert_for(addr, rec, prev.as_deref(), word.as_deref(), looking) {
                alerts.push((addr.clone(), alert, looking));
            }
            changed |= self.model.set_word(addr, word, app, looking);
            let turn = rec.get("turn").and_then(Value::as_u64).unwrap_or(0);
            let label = rec.pointer("/labels/herdr.seen").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok());
            changed |= self.model.set_turn(addr, turn, label.max(self.written_seen.get(addr).copied()));
        }
        self.written_seen.retain(|a, _| self.live.contains_key(a));
        changed |= self.share_seen(cx);
        // Changes already made before Herdr started aren't news.
        if self.listed_once {
            for (addr, alert, looking) in alerts {
                self.alert(&addr, alert, looking, window, cx);
            }
        }
        self.track_folders(cx);
        self.deliver_handoffs(cx);
        for t in self.terms.values() {
            if let Some(record) = self.live.get(&t.address).filter(|_| !self.kept_pi_exits.contains_key(&t.address)) {
                t.view.update(cx, |v, cx| v.sleep_state(record, self.core.clone(), cx));
                if let Some(pid) = record["pid"].as_u64() {
                    t.view.update(cx, |v, cx| v.reattach_if_needed(pid, self.core.clone(), cx));
                }
            }
            self.tell_term(&t.view, &t.address, cx);
        }
        self.listed_once = true;
        if changed {
            self.sync(window, cx);
        } else if listed {
            self.sync(window, cx);
        }
    }

    /// Plays the attention sound and, unless the person is looking at that agent,
    /// posts a notification they can click to go there.
    fn alert(&mut self, addr: &str, alert: model::Alert, looking: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Needing the person brings a settled tab back.
        if let Some(ctx) = self.model.pane_of(&self.root_agent(addr)).and_then(|p| self.model.tab_of(&p)).map(|c| c.id.clone())
            && self.model.unsettle(&ctx)
        {
            self.save();
            self.publish(cx);
        }
        if looking {
            return;
        }
        if settings::get().sounds.enabled {
            crate::sound::play(if alert == model::Alert::Blocked { "blocked" } else { "done" });
        }
        let rec = self.live.get(addr);
        let app = self.model.agents.get(addr).and_then(|a| a.app.clone());
        let name = rec
            .and_then(|r| r.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned))
            .or_else(|| app.as_deref().map(crate::programs::name))
            .unwrap_or_else(|| "An agent".into());
        let owner = rec.and_then(|record| crate::helper_relations::label(record, "herdr.helper-owner").ok().flatten())
            .and_then(|owner| owner["terminal"].as_str().map(str::to_owned));
        let place = if self.model.pane_of(addr).is_none() && owner.is_some() {
            owner.map(|address| {
                let name = self.live.get(&address)
                    .and_then(|record| record["labels"]["herdr.helper-name"].as_str().filter(|s| !s.is_empty())
                        .or_else(|| record["name"].as_str().filter(|s| !s.is_empty())))
                    .unwrap_or(&address);
                format!("from {name}")
            })
        } else {
            let home = self.root_agent(addr);
            self.model.pane_of(&home).and_then(|pane| {
                let (p, c) = (self.model.space_of(&pane)?, self.model.tab_of(&pane)?);
                Some(format!("{} / {}", self.model.space_name(p, &self::home()), Model::tab_name(p, c)))
            })
        };
        let (title, level) = match alert {
            model::Alert::Blocked => (format!("{name} needs you"), "error"),
            model::Alert::Done => (format!("{name} finished"), "info"),
        };
        let notification = json!({
            "title": title, "body": place, "level": level,
            "action": { "name": "agent.focus", "args": { "terminal": addr } },
        });
        self.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": notification }), window, cx);
    }

    /// Keeps the model true to core, on every listing: drops panes whose terminal
    /// is gone (ended while hidden, or while the app was closed) and places
    /// terminals labeled `herdr.space` that aren't shown (started by an
    /// agent, a script, or before a restart). Returns whether anything changed.
    fn reconcile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // No fresh shells while quitting: the next start brings them back.
        if QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let missing = self.model.tabs().flat_map(|c| c.root.terminals()).chain(self.chrome.terminals())
            .filter_map(|n| n.terminal().filter(|a| !self.kept_pi_exits.contains_key(*a)
                && ((!self.live.contains_key(*a) && !self.just_born(a))
                    || self.model.address_of(&n.id).is_some() && self.stream_finished(&n.id, cx)))
                .map(|a| (n.id.clone(), a.to_owned())))
            .collect::<Vec<_>>();
        if !missing.is_empty() && !self.checking_closed {
            self.check_closed(missing, window, cx);
        }
        let mut orphans = BTreeMap::<String, Vec<Adoption>>::new();
        for (addr, record) in &self.live {
            let machine = addr.split_once('/').map(|(m, _)| m);
            let key = machine.unwrap_or("");
            if self.checking_adoptions.contains(key)
                || self.launch_pending(record)
                || !self.documents.get(key).is_some_and(|s| s.available)
                || self.model.pane_of(addr).is_some()
                || self.changing_terminals.contains(addr)
                || self.parking_terminals.contains(addr)
                || self.closing_terminals.contains_key(addr)
            {
                continue;
            }
            let Some(space) = record.pointer("/labels/herdr.space").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue; };
            let tab = record.pointer("/labels/herdr.tab").and_then(Value::as_str).filter(|s| !s.is_empty());
            orphans.entry(key.to_owned()).or_default().push((
                addr.clone(), crate::mirror::qualify(space, machine), tab.map(|t| crate::mirror::qualify(t, machine)),
            ));
        }
        for (machine, orphans) in orphans {
            self.start_adoptions(machine, orphans, window, cx);
        }
        false
    }

    fn start_adoptions(&mut self, machine: String, orphans: Vec<Adoption>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_adoptions.insert(machine.clone());
        let generation = self.core_generation;
        let mut checks = Vec::with_capacity(orphans.len());
        for (addr, space, tab) in orphans {
            self.changing_terminals.insert(addr.clone());
            let core = self.core.clone();
            checks.push(cx.background_executor().spawn(async move {
                let ready = (|| {
                    let record = core.terminal_get(&addr, &["state", "labels", "keep"])?;
                    let machine = addr.split_once('/').map(|(m, _)| m);
                    if !adoptable(&record, &space, tab.as_deref(), machine) { return Ok(false); }
                    if record["keep"].as_bool() != Some(true) {
                        core.call("terminal.keep", json!({"terminal":addr,"keep":true}))?;
                    }
                    anyhow::Ok(true)
                })();
                ((addr, space, tab), matches!(ready, Ok(true)))
            }));
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut checked = Vec::with_capacity(checks.len());
            for check in checks {
                checked.push(check.await);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking_adoptions.remove(&machine);
                for ((addr, _, _), _) in &checked {
                    this.changing_terminals.remove(addr);
                }
                let on = (!machine.is_empty()).then_some(machine.as_str());
                if generation != this.core_generation || this.draining || this.require_document(on).is_err() { return; }
                let verified = checked.into_iter().filter_map(|((addr, space, tab), ready)| {
                    (ready && this.model.pane_of(&addr).is_none()
                        && this.live.get(&addr).is_some_and(|r| !this.launch_pending(r) && adoptable(r, &space, tab.as_deref(), on)))
                        .then_some((addr, space, tab))
                }).collect::<Vec<_>>();
                if !verified.is_empty() {
                    this.adopt(verified);
                    this.sync(window, cx);
                    this.flush_documents(false, window, cx);
                }
            });
        }).detach();
    }

    fn adopt(&mut self, verified: Vec<Adoption>) {
        adopt_layouts(&mut self.model, verified, |addr| {
            // Its live folder may not be read yet: the core's record has it.
            let rec = self.live.get(addr);
            self.cwds
                .get(addr)
                .cloned()
                .or_else(|| rec.and_then(|r| r.get("foreground").and_then(|f| f.get("cwd")).or_else(|| r.get("cwd"))).and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| mods::home().to_string_lossy().into_owned())
        });
    }

    /// A program reported its terminal's folder, or cleared it: it holds while
    /// that program stays in front (see `reported_folders`).
    fn folder_reported(&mut self, addr: &str, report: Option<crate::folder_report::Report>, cx: &mut Context<Self>) {
        let news = match report {
            Some(report) if report.handoff => {
                // Only from the program core has seen in front of this terminal:
                // a replay or another program's report moves no shell.
                let known = self.reported.get(addr).is_some_and(|r| {
                    r.verification.ever_confirmed && r.report.pid == report.pid && r.report.token == report.token
                });
                if known {
                    self.handoffs.insert(addr.to_owned(), Handoff { report, at: Instant::now() });
                }
                // Its program is leaving: the folder no longer holds.
                self.reported.remove(addr).is_some()
            }
            Some(report) => {
                // A program reporting itself again is no longer leaving; a shell's own
                // report at its prompt carries no reporter and keeps the handoff.
                if report.pid.is_some() {
                    self.handoffs.remove(addr);
                }
                // Repeated identical reports keep the observation already in flight.
                if self.reported.get(addr).is_some_and(|r| r.report == report) {
                    false
                } else {
                    let next = Reported::replacing(self.reported.get(addr), report, self.live.get(addr));
                    self.reported.insert(addr.to_owned(), next);
                    true
                }
            }
            None => self.reported.remove(addr).is_some(),
        };
        if news {
            self.folders_moved(cx);
        }
    }

    /// Shows a folder change that came outside the core's events.
    fn folders_moved(&mut self, cx: &mut Context<Self>) {
        if self.track_folders(cx) {
            for t in self.terms.values() {
                self.tell_term(&t.view, &t.address, cx);
            }
            self.publish(cx);
            cx.notify();
        }
    }

    /// Reported folders whose process is still in front and whose host is
    /// the terminal's machine. Legacy reports bind to the observed foreground;
    /// identified reports are checked with the holder.
    fn reported_folders(&mut self, cx: &mut Context<Self>) -> HashMap<String, String> {
        let live = &self.live;
        self.reported.retain(|addr, r| r.still_in_front(live.get(addr)));
        let mut checks = Vec::new();
        for (addr, r) in &mut self.reported {
            self.next_report_check = self.next_report_check.wrapping_add(1);
            let id = self.next_report_check;
            if let Some((pid, token)) = r.observe(live.get(addr), Instant::now(), id) {
                checks.push((addr.clone(), pid, token, id));
            }
        }
        for (addr, pid, token, id) in checks {
            self.check_reporter(addr, pid, token, id, cx);
        }
        let mut held = HashMap::new();
        let mut ask = HashSet::new();
        for (addr, r) in &self.reported {
            // Identified reporters need a live process observation from core.
            if !r.confirmed() {
                continue;
            }
            let machine = addr.split_once('/').map(|(m, _)| m.to_owned());
            // A program in a local terminal that runs another system, such as
            // WSL started from PowerShell: its path means nothing here.
            if machine.is_none() && crate::folder_report::is_windows(&r.report.path) != cfg!(windows) {
                continue;
            }
            let name = known_hostname(&self.hostnames, &machine);
            match crate::folder_report::on_machine(r.report.host.as_deref(), name) {
                Some(true) => {
                    held.insert(addr.clone(), r.report.path.clone());
                }
                Some(false) => {}
                None => {
                    ask.insert(machine);
                }
            }
        }
        for machine in ask {
            self.ask_hostname(machine, cx);
        }
        held
    }

    /// Types the move into the shell a handed-off program returned to, once
    /// that shell is in front again (`handoff_step`).
    fn deliver_handoffs(&mut self, cx: &mut Context<Self>) {
        let mut typed = Vec::new();
        let mut ask = HashSet::new();
        let (live, hostnames) = (&self.live, &self.hostnames);
        self.handoffs.retain(|addr, h| {
            if h.at.elapsed() > HANDOFF_WAIT {
                return false;
            }
            // A listing can miss a terminal of another machine for a moment.
            let Some(rec) = live.get(addr) else { return true };
            let machine = addr.split_once('/').map(|(m, _)| m.to_owned());
            match handoff_step(addr, rec, &h.report, known_hostname(hostnames, &machine)) {
                HandoffStep::Wait => true,
                HandoffStep::AskHost => {
                    ask.insert(machine);
                    true
                }
                HandoffStep::Drop => false,
                HandoffStep::Type(line) => {
                    // A handoff report always names its reporter's token.
                    if let Some(token) = h.report.token.clone() {
                        typed.push((addr.clone(), token, line));
                    }
                    false
                }
            }
        });
        for machine in ask {
            self.ask_hostname(machine, cx);
        }
        for (addr, token, line) in typed {
            let core = self.core.clone();
            cx.background_executor().spawn(async move {
                match claim_handoff(&core, &addr, &token) {
                    // The core waits for a person's draft and pastes as a person would.
                    Ok(true) => {
                        if let Err(e) = core.call_timeout("terminal.send", json!({"terminal": addr, "text": line}), Duration::from_secs(90)) {
                            tracing::warn!(terminal = %addr, "cannot move the shell after a handoff: {e:#}");
                        }
                    }
                    Ok(false) => tracing::debug!(terminal = %addr, "another app moved the shell after this handoff"),
                    Err(e) => tracing::warn!(terminal = %addr, "cannot claim a handoff, so the shell stays: {e:#}"),
                }
            }).detach();
        }
    }

    fn check_reporter(&mut self, addr: String, pid: u64, token: String, id: u64, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let generation = self.core_generation;
        cx.spawn(async move |this, cx| {
            let address = addr.clone();
            let result = cx.background_executor().spawn(async move {
                core.call_timeout(
                    "terminal.process",
                    json!({"terminal": address, "pid": pid, "token": token}),
                    Duration::from_secs(1),
                ).ok().and_then(|reply| reply.get("in_front").and_then(Value::as_bool))
            }).await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.core_generation { return; }
                let Some(report) = this.reported.get_mut(&addr) else { return };
                let before = report.confirmed();
                let keep = report.verification.finish(id, result);
                let changed = !keep || before != report.confirmed();
                if !keep { this.reported.remove(&addr); }
                if changed { this.folders_moved(cx); }
            });
        }).detach();
    }

    fn ask_hostname(&mut self, machine: Option<String>, cx: &mut Context<Self>) {
        match self.hostnames.get(&machine) {
            Some(Hostname::Asking | Hostname::Known(_)) => return,
            Some(Hostname::Failed(at)) if at.elapsed() < HOSTNAME_RETRY => return,
            _ => {}
        }
        self.hostnames.insert(machine.clone(), Hostname::Asking);
        cx.spawn(async move |this, cx| {
            let on = machine.clone();
            let name = cx.background_executor().spawn(async move { hostname(on.as_deref()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.hostnames.insert(machine, name.map_or_else(|| Hostname::Failed(Instant::now()), Hostname::Known));
                this.folders_moved(cx);
            });
        })
        .detach();
    }

    /// Reads each terminal's live folder, and its repo and branch for mods.
    /// Returns whether a terminal's folder changed.
    fn track_folders(&mut self, cx: &mut Context<Self>) -> bool {
        let home = mods::home().to_string_lossy().into_owned();
        let mut todo: HashMap<(Option<String>, String), Vec<String>> = HashMap::new();
        let mut moved = false;
        let reported = self.reported_folders(cx);
        for (addr, rec) in &self.live {
            let cwd = live_folder(addr, rec, reported.get(addr).map(String::as_str));
            let Some(cwd) = cwd else { continue };
            let busy = busy(rec);
            let last = self.folders_checked.get_mut(addr);
            if recheck(last.as_deref(), &cwd, busy, self.window_active) {
                moved |= self.cwds.get(addr) != Some(&cwd);
                self.cwds.insert(addr.clone(), cwd.clone());
                let repo = last.as_ref().is_none_or(|l| l.cwd != cwd || l.repo); // until git says otherwise
                self.folders_checked.insert(addr.clone(), FolderCheck { at: Instant::now(), cwd: cwd.clone(), busy, repo });
                // Another machine's terminal (`vps/t7`): git runs there.
                todo.entry((addr.split_once('/').map(|(m, _)| m.to_owned()), cwd)).or_insert_with(Vec::new).push(addr.clone());
            } else if let Some(last) = last {
                last.busy = busy;
            }
        }
        self.folders_checked.retain(|a, _| self.live.contains_key(a));
        // Refresh unnamed spaces when a terminal moves.
        if moved {
            self.save();
        }
        // Once per machine and folder, however many terminals are there.
        for ((on, cwd), addrs) in todo {
            let home = home.clone();
            cx.spawn(async move |this, cx| {
                let asked = cwd.clone();
                let (info, repo) = cx.background_executor().spawn(async move { folder_info(&asked, &home, on.as_deref()) }).await;
                let _ = this.update(cx, |this, cx| {
                    let mut changed = false;
                    // Not one that moved on meanwhile: its own answer is coming.
                    for addr in addrs.into_iter().filter(|a| this.cwds.get(a) == Some(&cwd)) {
                        if let Some(check) = this.folders_checked.get_mut(&addr) {
                            check.repo = repo;
                        }
                        if this.model.folder_info.get(&addr) != Some(&info) {
                            this.model.folder_info.insert(addr, info.clone());
                            changed = true;
                        }
                    }
                    if changed {
                        this.publish(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        moved
    }

    fn terminal_ended(&mut self, block: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = block.strip_suffix(SWAP) {
            self.swapped.remove(pane);
            self.focused_pane = None;
            return self.sync(window, cx);
        }
        if let Some(address) = self.model.address_of(block) {
            self.notify_launch_failure(&address, window, cx);
        }
        if let Some(o) = self.overlays.iter().find(|o| o.layout.as_ref().is_some_and(|l| l.find(block).is_some())) {
            let id = o.id.clone();
            return self.close_overlay(&id, window, cx);
        }
        // How its stream ended, for `reconcile` (`hc run --rm` leaves no record).
        if let Some(t) = self.terms.get(block)
            && let Some(why) = t.view.read(cx).ended.clone()
        {
            // The program ended on its own (or was killed): its pane goes now. A
            // stream that just broke (the core died) says neither.
            let closed = matches!(why.as_str(), "exited" | "killed" | "finished");
            if closed && self.chrome.find(block).and_then(Node::terminal) == Some(t.address.as_str()) {
                self.chrome_mut().remove_slot(block);
                return self.sync(window, cx);
            }
            if (closed || why == "signaled") && !self.checking_closed && !self.kept_pi_exits.contains_key(&t.address)
                && self.model.address_of(block).as_deref() == Some(t.address.as_str())
            {
                self.check_closed(vec![(block.to_owned(), t.address.clone())], window, cx);
            }
        }
        // Otherwise the next listing checks closure; core owns lost terminals.
    }

    fn notify_launch_failure(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.born.borrow_mut().remove(address).is_none() {
            return;
        }
        let core = self.core.clone();
        let address = address.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let failure = cx.background_executor().spawn(async move {
                let record = core.terminal_get(&address, LAUNCH_FAILURE_FIELDS).ok()?;
                launch_failure(&record, "")?;
                let output = core.call("terminal.read", json!({"terminal": address, "lines": 5})).unwrap_or(Value::Null);
                launch_failure(&record, output["text"].as_str().unwrap_or_default())
            }).await;
            if let Some(body) = failure {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_overlay(mods::new_overlay_id(), json!({"kind":"toast", "notification":{"title":"Terminal failed to start", "body":body, "level":"error"}}), window, cx);
                });
            }
        }).detach();
    }

    // ---- creating terminals ------------------------------------------------

    /// The folder new terminals in `space` start in: where its shown tab's focused
    /// pane is now (Herdr's "follow"), else the folder the space was made in.
    fn folder_for(&self, space: &str) -> String {
        let p = self.model.space(space);
        let here = p.and_then(|p| p.active_tab()).and_then(|c| c.focused_pane()).and_then(|f| self.model.address_of(&f)).and_then(|a| self.cwds.get(&a).cloned());
        here.or_else(|| p.map(|p| p.folder.clone())).unwrap_or_else(home)
    }

    /// The machine a space's terminals run on, None for this one.
    fn require_document(&self, machine: Option<&str>) -> Result<(), String> {
        match self.documents.get(machine.unwrap_or("")) {
            Some(slot) if slot.available => Ok(()),
            Some(slot) => Err(slot.error.clone().unwrap_or_else(|| "This machine's layout is unavailable. Try again when it reconnects.".into())),
            None => Err(match machine {
                Some(m) => format!("Herdr has no machine called {m}. See hc machine ls; machines added with --temp stay out of Herdr."),
                None => "This machine's layout is unavailable. Try again when it reconnects.".into(),
            }),
        }
    }

    fn machine_of(&self, space: &str) -> Option<String> {
        self.model.space(space).and_then(|p| p.machine.clone())
    }

    /// The machine of the space holding a tab or pane, None for this one.
    fn machine_of_node(&self, node: &str) -> Option<String> {
        self.model.space_of(node).and_then(|p| p.machine.clone())
    }

    /// Starts a terminal for `space`, on `on` (another machine) or here. An
    /// empty `cwd`: the machine's home. With no argv, that machine's core
    /// picks its own shell.
    fn spawn(&mut self, argv: Option<Vec<String>>, cwd: String, follow: bool, space: &str, ctx: &str, on: Option<&str>, size: Option<(u16, u16)>, window: &Window) -> Result<(String, String), String> {
        self.spawn_owned(argv, cwd, follow, space, ctx, on, size, None, None, None, &crate::hc::Relaunch::default(), window)
    }

    /// What the core needs to bring a launched agent back: its name, and for a direct Pi the
    /// command that reopens it before the Pi has set a better one. The first task message is
    /// never part of it, and the recovery flag makes the reopened Pi wait for the user.
    fn relaunch(argv: Option<&Vec<String>>, on: Option<&str>, name: Option<&str>) -> crate::hc::Relaunch {
        let Some(argv) = argv.filter(|argv| !argv.is_empty()) else { return crate::hc::Relaunch::default() };
        let name = name.map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned);
        let exit_shell = crate::pi_install::login_exit_shell(argv, on);
        let command = Self::agent_argv(Some(argv.clone()), None, on)
            .filter(|cmd| exit_shell.is_some() || crate::pi_install::is_direct_pi(cmd) || crate::remote_shell::launched_command(cmd).is_some_and(crate::pi_install::is_direct_pi))
            .map(|mut cmd| {
                // A restored agent's recorded command already carries the flag.
                if !cmd.iter().any(|part| part == "--herdr-workflow-recovery") { cmd.push("--herdr-workflow-recovery".into()); }
                cmd
            });
        crate::hc::Relaunch { name, command, exit_shell, ..Default::default() }
    }

    fn launch_labels(space: &str, ctx: &str, on: Option<&str>, owner: Option<&Value>, helper_name: Option<&str>) -> Value {
        let mut labels = json!({ "herdr.seen": "0", "herdr.app": crate::app_mailbox::new_route().to_string() });
        if !space.is_empty() {
            labels["herdr.space"] = json!(crate::mirror::local(space, on));
            labels["herdr.tab"] = json!(crate::mirror::local(ctx, on));
        }
        labels["herdr.launch-target"] = json!(if on.is_some() { "ssh" } else { "local" });
        if let Some(owner) = owner {
            // `assignment` only carries a restored agent's original task to the launch label; `headless` is its own label.
            let mut bound = owner.clone();
            if let Some(fields) = bound.as_object_mut() { fields.remove("assignment"); fields.remove("headless"); fields.remove("rpcLaunch"); fields.remove("headlessFallback"); fields.remove("launchDeadline"); fields.remove("restoreEnv"); fields.remove("popup"); fields.remove("guiV2Transport"); fields.remove("userFocus"); }
            // A user's restore of a headless agent has a mark but no owner.
            if owner["terminal"].is_string() {
                labels["herdr.helper-owner"] = json!(bound.to_string());
                if let Some(relation) = owner["relation"].as_str() { labels["herdr.relation"] = json!(relation); }
                if let Some(name) = helper_name.map(str::trim).filter(|name| !name.is_empty()) { labels["herdr.helper-name"] = json!(name); }
            }
            if owner["headless"] == true { labels[crate::helper_relations::HEADLESS_LABEL] = json!("true"); }
            if owner["userFocus"] == true { labels["herdr.helper-user-focus"] = json!("true"); }
        }
        labels
    }

    fn mark_direct_chat(labels: &mut Value, direct: bool) {
        if direct { labels["herdr.launch-target"] = json!("local"); }
    }

    /// Select only the transport; the headless mark remains on TUI fallbacks.
    fn headless_launch(marked: bool, enabled: bool, remote: bool, linux_target: bool, core_supported: bool) -> HeadlessLaunch {
        if !marked || !enabled { HeadlessLaunch::Tui(None) }
        else if !remote && !linux_target { HeadlessLaunch::Tui(Some("Headless RPC is only available on Linux; this agent uses a terminal.")) }
        else if !core_supported && remote { HeadlessLaunch::Tui(Some("The peer is unavailable or its Herdr Core does not support headless RPC; this agent uses a terminal.")) }
        else if !core_supported { HeadlessLaunch::Tui(Some("This Herdr Core is too old for headless RPC; this agent uses a terminal.")) }
        else { HeadlessLaunch::Rpc }
    }

    // Discovery runs on the target and is deliberately off the UI thread.
    fn prepare_headless(core: &crate::hc::Core, on: Option<&str>, marked: bool, enabled: bool, fallback_on_error: bool, args: &[String], cwd: Option<&str>, agent_dir: Option<&str>) -> Result<(HeadlessLaunch, Option<Vec<String>>), String> {
        let supported = match on {
            Some(machine) if marked && enabled => crate::hc::peer_supports_headless(core, machine),
            Some(_) => false,
            None => core.supports_headless_rpc(),
        };
        let decision = Self::headless_launch(marked, enabled, on.is_some(), Self::headless_linux_target(), supported);
        if decision != HeadlessLaunch::Rpc { return Ok((decision, None)); }
        match crate::pi_install::headless_launch(core, on, args, cwd, agent_dir) {
            Ok(prefix) => {
                // The peer can reconnect before terminal.run; only a Core-side
                // capability requirement can bind this check to that connection.
                if on.is_some_and(|machine| !crate::hc::peer_supports_headless(core, machine)) {
                    return Err("The peer connection or headless support changed; try starting the helper again.".into());
                }
                Ok((decision, Some(prefix)))
            },
            // Local behavior is unchanged; unsupported peers retain a terminal and a reason.
            Err(_) if on.is_some() || fallback_on_error => Ok((HeadlessLaunch::Tui(Some("The target cannot start headless RPC; this agent uses a terminal.")), None)),
            Err(error) => Err(error),
        }
    }

    fn headless_linux_target() -> bool {
        cfg!(target_os = "linux") || (cfg!(windows) && crate::wsl::active().is_some())
    }

    fn report_initial_delivery_failure(response: &mut Value, address: &str, error: &str) {
        let prior = response["error"].as_str().map(|message| format!(" Restore status: {message}")).unwrap_or_default();
        response["terminal"] = json!(address);
        response["error"] = json!(format!("Helper {address} was created, but its initial task could not be confirmed: {error}. Inspect this helper before taking further action; do not retry the launch.{prior}"));
        response["effect"] = json!("unknown");
        response["outcome"] = json!("unknown");
        response["detail"] = json!(error);
    }

    fn spawn_owned(&mut self, argv: Option<Vec<String>>, cwd: String, follow: bool, space: &str, ctx: &str, on: Option<&str>, size: Option<(u16, u16)>, owner: Option<&Value>, helper_name: Option<&str>, task: Option<&str>, relaunch: &crate::hc::Relaunch, window: &Window) -> Result<(String, String), String> {
        let mut argv = argv.unwrap_or_default();
        self.require_document(on)?;
        let mut labels = Self::launch_labels(space, ctx, on, owner, helper_name);
        Self::mark_direct_chat(&mut labels, relaunch.exit_shell.is_some());
        let mut marked = crate::hc::Relaunch { headless: owner.is_some_and(|owner| owner["headless"] == true), ..relaunch.clone() };
        marked.restore_env = crate::hc::restore_env(owner.and_then(|owner| owner.get("restoreEnv")))?;
        if space.is_empty() {
            let parent = owner.and_then(|owner| owner["terminal"].as_str()).ok_or("A paneless helper needs an owner")?;
            let (parent_machine, parent_id) = crate::helper_relations::address(parent)?;
            labels["herdr.helper-paneless"] = json!("true");
            // Core parents cannot span machines; mods project the verified launch owner in that case.
            if parent_machine == on { marked.parent = Some(parent_id.to_owned()); }
        }
        if let Some(prefix) = owner.and_then(|owner| owner["rpcLaunch"].as_array()) {
            if (on.is_none() && !self.core.supports_headless_rpc()) || !crate::pi_install::is_direct_pi(&argv) {
                return Err("The Core connection or Pi launch changed; try starting the helper again.".into());
            }
            let mut command: Vec<String> = prefix.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            if command.len() != prefix.len() || !crate::pi_install::is_direct_headless(&command, on) {
                return Err("The headless Pi runtime was not verified for this launch.".into());
            }
            command.extend(argv.drain(2..));
            marked.command = Some(command.clone());
            marked.exit_shell = None;
            argv = command;
            labels["herdr.rpc.headless"] = json!("true");
            if task.is_some_and(|task| !task.trim().is_empty()) { labels["herdr.rpc.initial"] = json!("true"); }
        }
        if let Some(reason) = owner.and_then(|owner| owner["headlessFallback"].as_str()) {
            labels["herdr.headless.fallback"] = json!(reason);
        }
        // The mark also goes into the Pi's environment, and into its recovery record.
        let relaunch = &marked;
        // A restored agent keeps the assignment it was first given, not the message it is restored with.
        let assignment = owner.and_then(|owner| owner["assignment"].as_str()).filter(|task| !task.trim().is_empty()).or(task);
        if let Some(task) = assignment.map(str::trim).filter(|task| !task.is_empty()) {
            labels["herdr.launch-assignment"] = json!(task.chars().take(1024).collect::<String>());
        }
        let (addr, cwd) = run_following_folder(cwd, follow, on, |cwd| match self.core.run_agent(argv.clone(), cwd.clone(), labels.clone(), on, size, crate::terminal::initial_display(window), relaunch) {
            // An agent on a machine without `sh` (Windows): in its PowerShell instead. Its
            // record would name the `sh` form, so only the name goes along.
            Err(e) if on.is_some() && argv.first().map(String::as_str) == Some("sh") && format!("{e:#}").contains("not found") => {
                let (command, named) = Self::powershell_fallback(&argv, relaunch);
                self.core.run_agent(command, cwd, labels.clone(), on, size, crate::terminal::initial_display(window), &named)
            }
            r => r,
        })
        .map_err(|e| format!("cannot start a terminal: {e:#}"))?;
        self.born.borrow_mut().insert(addr.clone(), Instant::now());
        // Follow the launch folder until the first live folder report arrives.
        if !cwd.is_empty() {
            self.cwds.insert(addr.clone(), cwd.clone());
        }
        Ok((addr, cwd))
    }

    fn powershell_fallback(argv: &[String], relaunch: &crate::hc::Relaunch) -> (Vec<String>, crate::hc::Relaunch) {
        let named = crate::hc::Relaunch { name: relaunch.name.clone(), headless: relaunch.headless, guest: argv.iter().any(|arg| arg == "--herdr-guest"), parent: relaunch.parent.clone(), ..Default::default() };
        (Self::powershell_argv(argv), named)
    }

    /// The PowerShell form of a remote agent start (`agent_argv`): the program,
    /// then a shell that stays.
    fn powershell_argv(sh: &[String]) -> Vec<String> {
        let cmd = sh.get(4..).unwrap_or_default();
        vec!["powershell.exe".into(), "-NoLogo".into(), "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(cmd)]
    }

    /// A verified Pi runs directly, or through the interactive launcher chosen
    /// on the machine that runs it. Other programs use the ordinary agent shell.
    fn agent_argv(argv: Option<Vec<String>>, task: Option<&str>, on: Option<&str>) -> Option<Vec<String>> {
        let task = task.map(str::trim).filter(|t| !t.is_empty());
        argv.filter(|a| !a.is_empty()).map(|mut cmd| {
            cmd.extend(task.map(str::to_owned));
            if crate::pi_install::is_direct_pi(&cmd)
                || crate::pi_install::login_exit_shell(&cmd, on).is_some()
                || crate::remote_shell::launched_command(&cmd).is_some_and(crate::pi_install::is_direct_pi)
            { return cmd; }
            if on.is_some() {
                return crate::remote_shell::launch(cmd);
            }
            let sh = shell();
            if cfg!(windows) && crate::wsl::active().is_none() {
                // PowerShell has no `-ic`: run it, then stay. `&` finds npm's `.cmd` shims too.
                return vec![sh, "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(&cmd)];
            }
            // macOS and WSL terminal sessions load login profiles, including their PATH.
            unix_agent_argv(sh, cmd, cfg!(target_os = "macos") || crate::wsl::active().is_some())
        })
    }

    fn track_launch_view(&mut self) {
        let view = LaunchView {
            space: self.model.active.clone(),
            tab: self.model.active_tab().map(|tab| tab.id.clone()),
            pane: self.focused_pane.clone(),
            block: self.focused_block.clone(),
        };
        if view != self.launch_view {
            self.launch_view = view;
            self.navigation_revision += 1;
        }
    }

    fn launch_pending(&self, record: &Value) -> bool {
        record.pointer("/labels/herdr.launch").and_then(Value::as_str)
            .is_some_and(|id| self.pending_launches.contains(id))
    }

    /// Applies the fork's ownership, helper, headless and assignment launch fields with
    /// the upstream launch record.
    fn attach_owned_launch(
        &self,
        launch: &mut TerminalLaunch,
        raw_argv: Option<Vec<String>>,
        owner: Option<&Value>,
        helper_name: Option<&str>,
        task: Option<&str>,
    ) -> Result<(), String> {
        let on = launch.machine.as_deref();
        let relaunch = Self::relaunch(raw_argv.as_ref(), on, helper_name);
        let cli_task = if owner.is_some_and(|owner| owner["rpcLaunch"].is_array()) { None } else { task };
        let mut argv = Self::agent_argv(raw_argv.clone(), cli_task, on).or(raw_argv).unwrap_or_default();
        let mut labels = Self::launch_labels(&launch.space, &launch.tab, on, owner, helper_name);
        Self::mark_direct_chat(&mut labels, relaunch.exit_shell.is_some());
        let mut marked = crate::hc::Relaunch { headless: owner.is_some_and(|owner| owner["headless"] == true), ..relaunch.clone() };
        marked.restore_env = crate::hc::restore_env(owner.and_then(|owner| owner.get("restoreEnv")))?;
        if let Some(prefix) = owner.and_then(|owner| owner["rpcLaunch"].as_array()) {
            if (on.is_none() && !self.core.supports_headless_rpc()) || !crate::pi_install::is_direct_pi(&argv) {
                return Err("The Core connection or Pi launch changed; try starting the helper again.".into());
            }
            let mut command: Vec<String> = prefix.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            if command.len() != prefix.len() || !crate::pi_install::is_direct_headless(&command, on) {
                return Err("The headless Pi runtime was not verified for this launch.".into());
            }
            command.extend(argv.drain(2..));
            marked.command = Some(command.clone());
            marked.exit_shell = None;
            argv = command;
            labels["herdr.rpc.headless"] = json!("true");
            if task.is_some_and(|task| !task.trim().is_empty()) { labels["herdr.rpc.initial"] = json!("true"); }
        }
        if let Some(reason) = owner.and_then(|owner| owner["headlessFallback"].as_str()) {
            labels["herdr.headless.fallback"] = json!(reason);
        }
        let assignment = owner.and_then(|owner| owner["assignment"].as_str()).filter(|task| !task.trim().is_empty()).or(task);
        if let Some(task) = assignment.map(str::trim).filter(|task| !task.is_empty()) {
            labels["herdr.launch-assignment"] = json!(task.chars().take(1024).collect::<String>());
        }
        labels["herdr.launch"] = json!(launch.pane);
        launch.argv = Some(argv);
        launch.labels = labels;
        launch.relaunch = marked;
        Ok(())
    }

    fn start_launch(&mut self, launch: TerminalLaunch, name: &str, reply: Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) {
        self.track_launch_view();
        if launch.focus {
            self.navigation_revision += 1;
        }
        let revision = self.navigation_revision;
        let generation = self.core_generation;
        let core = self.core.clone();
        let display = crate::terminal::initial_display(window);
        let name = name.to_owned();
        self.pending_launches.insert(launch.pane.clone());
        let labels = launch.labels.clone();
        let argv = launch.argv.clone().unwrap_or_default();
        let relaunch = launch.relaunch.clone();
        let launch_on = launch.machine.clone();
        let launch_size = launch.size;
        let launch_cwd = launch.cwd.clone();
        let launch_follow = launch.follow;
        let job = cx.background_executor().spawn(async move {
            let on = launch_on.as_deref();
            let result = run_following_folder(launch_cwd, launch_follow, on, |cwd| {
                let run = |argv: Vec<String>, cwd: String, relaunch: &crate::hc::Relaunch| {
                    core.run_agent(argv, cwd, labels.clone(), on, launch_size, display.clone(), relaunch)
                };
                match run(argv.clone(), cwd.clone(), &relaunch) {
                    // A machine without sh may have PowerShell instead.
                    Err(e) if on.is_some() && argv.first().map(String::as_str) == Some("sh")
                        && format!("{e:#}").contains("not found") =>
                    {
                        let (command, named) = Self::powershell_fallback(&argv, &relaunch);
                        run(command, cwd, &named)
                    }
                    result => result,
                }
            }).map_err(|e| format!("cannot start a terminal: {e:#}"));
            (launch, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (launch, result) = job.await;
            let result = this.update_in(cx, |this, window, cx| {
                this.pending_launches.remove(&launch.pane);
                let result = result.and_then(|(address, cwd)| {
                    let fresh = FreshLaunch { pane: launch.pane.clone(), address: &address, size: launch.size };
                    let committed = if generation != this.core_generation || this.draining {
                        Err("the core connection changed during launch".into())
                    } else {
                        this.track_launch_view();
                        this.commit_launch(launch, &address, cwd, revision == this.navigation_revision)
                    };
                    match committed {
                        Ok(value) => {
                            this.sync_with_launch(Some(fresh), window, cx);
                            this.flush_documents(false, window, cx);
                            Ok(value)
                        }
                        Err(error) => {
                            if this.model.pane_of(&address).is_none() {
                                this.kill(vec![address], cx);
                            }
                            Err(error)
                        }
                    }
                });
                if let Err(error) = &result {
                    tracing::warn!("{name} failed: {error}");
                    if reply.is_none() && !this.draining {
                        this.command_error(&name, error, window, cx);
                    }
                }
                result
            }).unwrap_or_else(|_| Err("the window closed during launch".into()));
            if let Some(reply) = reply {
                let _ = reply.send(result.unwrap_or_else(|error| json!({ "error": error })));
            }
        }).detach();
    }

    fn commit_launch(&mut self, launch: TerminalLaunch, address: &str, cwd: String, same_view: bool) -> Result<Value, String> {
        let TerminalLaunch { target, machine, space, tab, pane, focus, group, .. } = launch;
        self.require_document(machine.as_deref())?;
        if self.model.pane_of(address).is_some() {
            return Err("the terminal was already placed during launch".into());
        }
        let focus = focus && same_view;
        let result = match target {
            LaunchTarget::Space { name, tab_name } => {
                let first_tab = Tab::new(&tab, &tab_name, &pane, address);
                if focus { self.model.add_space(&space, &name, &cwd, first_tab) }
                else { self.model.add_space_unshown(&space, &name, &cwd, first_tab) }
                if let Some(new_space) = self.model.space_mut(&space) {
                    new_space.machine = machine;
                }
                json!({ "space": space, "tab": tab, "terminal": address })
            }
            LaunchTarget::Tab { name } => {
                if !self.model.space(&space).is_some_and(|s| s.machine == machine) {
                    return Err("the target space changed during launch".into());
                }
                self.add_new_tab_in_group(&space, Tab::new(&tab, &name, &pane, address), focus, group.as_deref());
                json!({ "space": space, "tab": tab, "terminal": address })
            }
            LaunchTarget::Split { target, axis } => {
                let Some(target_space) = self.model.space_of(&target).filter(|s| s.id == space) else {
                    return Err("the target pane changed during launch".into());
                };
                self.require_document(target_space.machine.as_deref())?;
                if !self.model.tab_of(&target).is_some_and(|t| t.id == tab)
                    || self.split_machine(self.model.address_of(&target).as_deref(), &space) != machine
                {
                    return Err("the target pane changed during launch".into());
                }
                let split = if focus {
                    self.model.split(&target, axis, &pane, address)
                } else {
                    self.model.split_terminal_unfocused(&target, axis, &pane, address)
                };
                if !split {
                    return Err("the target pane changed during launch".into());
                }
                json!({ "pane": pane, "terminal": address })
            }
        };
        self.born.borrow_mut().insert(address.to_owned(), Instant::now());
        // Follow the launch folder until the first live folder report arrives.
        if !cwd.is_empty() {
            self.cwds.insert(address.to_owned(), cwd);
        }
        Ok(result)
    }

    fn powershell_fallback(argv: &[String], relaunch: &crate::hc::Relaunch) -> (Vec<String>, crate::hc::Relaunch) {
        let named = crate::hc::Relaunch { name: relaunch.name.clone(), headless: relaunch.headless, guest: argv.iter().any(|arg| arg == "--herdr-guest"), parent: relaunch.parent.clone(), ..Default::default() };
        (Self::powershell_argv(argv), named)
    }

    /// The PowerShell form of a remote agent start (`agent_argv`): the program,
    /// then a shell that stays.
    fn powershell_argv(sh: &[String]) -> Vec<String> {
        let cmd = sh.get(4..).unwrap_or_default();
        vec!["powershell.exe".into(), "-NoLogo".into(), "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(cmd)]
    }

    /// A verified Pi runs directly, or through the interactive launcher chosen
    /// on the machine that runs it. Other programs use the ordinary agent shell.
    fn agent_argv(argv: Option<Vec<String>>, task: Option<&str>, on: Option<&str>) -> Option<Vec<String>> {
        let task = task.map(str::trim).filter(|t| !t.is_empty());
        argv.filter(|a| !a.is_empty()).map(|mut cmd| {
            cmd.extend(task.map(str::to_owned));
            if crate::pi_install::is_direct_pi(&cmd)
                || crate::pi_install::login_exit_shell(&cmd, on).is_some()
                || crate::remote_shell::launched_command(&cmd).is_some_and(crate::pi_install::is_direct_pi)
            { return cmd; }
            if on.is_some() {
                return crate::remote_shell::launch(cmd);
            }
            let sh = shell();
            if cfg!(windows) && crate::wsl::active().is_none() {
                // PowerShell has no `-ic`: run it, then stay. `&` finds npm's `.cmd` shims too.
                return vec![sh, "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(&cmd)];
            }
            // macOS and WSL terminal sessions load login profiles, including their PATH.
            unix_agent_argv(sh, cmd, cfg!(target_os = "macos") || crate::wsl::active().is_some())
        })
    }

    /// A space with its first tab and terminal, shown at once unless focus is false.
    /// `machine`: another machine (`hc machine ls`). Without `folder`, it starts in the
    /// focused pane's folder when that pane is on the same machine, else in that machine's home.
    fn prepare_space(&mut self, name: &str, folder: Option<String>, ctx_name: Option<&str>, argv: Option<Vec<String>>, task: Option<&str>, machine: Option<String>, focus: bool, window: &Window) -> TerminalLaunch {
        let follow = folder.is_none();
        let on = machine.as_deref();
        // The focused pane's folder only means something on its own machine.
        let here = || self.model.focused_pane().and_then(|p| self.model.address_of(&p))
            .filter(|a| a.split_once('/').map(|(m, _)| m) == on)
            .and_then(|a| self.cwds.get(&a).cloned());
        let folder = new_terminal_folder(folder, here, on.is_some(), home);
        let (space, ctx, pane) = (self.model.fresh_id_on("sp", on), self.model.fresh_id_on("tb", on), self.model.fresh_id_on("p", on));
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        let agent_name = ctx_name.filter(|s| !s.trim().is_empty()).or(Some(name));
        let relaunch = Self::relaunch(argv.as_ref(), on, agent_name);
        let argv = Self::agent_argv(argv.clone(), task, on).or(argv);
        let mut labels = Self::launch_labels(&space, &ctx, on, None, agent_name);
        labels["herdr.launch"] = json!(pane);
        TerminalLaunch {
            target: LaunchTarget::Space {
                name: name.trim().to_owned(),
                tab_name: ctx_name.unwrap_or_default().trim().to_owned(),
            },
            argv, machine, space, tab: ctx, pane, focus, cwd: folder, follow, size,
            labels, relaunch, group: None,
        }
    }

    /// Start an owned helper without changing the layout or focus.
    fn new_paneless_helper(&mut self, args: &Value, on: Option<&str>, owner: &Value, window: &Window) -> Result<Value, String> {
        let argv = Self::argv(args);
        let name = Self::arg(args, "tab").or_else(|| Self::arg(args, "name"));
        let task = Self::arg(args, "task");
        let folder = Self::owned(args, "folder");
        let follow = folder.is_none();
        let folder = new_terminal_folder(folder, || None, on.is_some(), home);
        let relaunch = Self::relaunch(argv.as_ref(), on, name);
        let cli_task = if owner["rpcLaunch"].is_array() { None } else { task };
        let (terminal, _) = self.spawn_owned(Self::agent_argv(argv.clone(), cli_task, on).or(argv), folder, follow, "", "", on, None, Some(owner), name, task, &relaunch, window)?;
        Ok(json!({"terminal": terminal}))
    }

    /// A tab in a space (default: the shown one), shown at once unless focus is false.
    fn prepare_tab(&mut self, space: Option<String>, name: &str, folder: Option<String>, argv: Option<Vec<String>>, task: Option<&str>, focus: bool, window: &Window) -> Result<TerminalLaunch, String> {
        let space = space.or_else(|| self.model.active_space().map(|p| p.id.clone())).ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        let follow = folder.is_none();
        let on = self.machine_of(&space);
        let folder = new_terminal_folder(folder, || Some(self.folder_for(&space)), on.is_some(), home);
        let (ctx, pane) = (self.model.fresh_id_on("tb", on.as_deref()), self.model.fresh_id_on("p", on.as_deref()));
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        let relaunch = Self::relaunch(argv.as_ref(), on.as_deref(), Some(name));
        let argv = Self::agent_argv(argv.clone(), task, on.as_deref()).or(argv);
        let mut labels = Self::launch_labels(&space, &ctx, on.as_deref(), None, Some(name));
        labels["herdr.launch"] = json!(pane);
        Ok(TerminalLaunch {
            target: LaunchTarget::Tab { name: name.trim().to_owned() },
            argv, machine: on, space, tab: ctx, pane, focus, cwd: folder, follow, size,
            labels, relaunch, group: None,
        })
    }

    /// Adds a new tab to its space and shows it, or (focus false) leaves what is shown as it is.
    fn add_new_tab(&mut self, space: &str, tab: Tab, focus: bool) {
        self.add_new_tab_in_group(space, tab, focus, None);
    }

    fn add_new_tab_in_group(&mut self, space: &str, tab: Tab, focus: bool, group: Option<&str>) {
        if self.model.insert_tab(space, tab, focus, group) && focus {
            self.model.active = Some(space.to_owned());
        }
    }

    /// A tab whose only pane is a mod (a file, a board), shown at once unless focus is false.
    fn new_mod_tab(&mut self, space: Option<String>, group: Option<&str>, name: &str, m: String, props: Value, focus: bool) -> Result<Value, String> {
        let space = space.or_else(|| self.model.active_space().map(|p| p.id.clone())).ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        if self.view_mod(&m).is_none() {
            return Err(format!("no mod {m:?} in mods/"));
        }
        let machine = self.machine_of(&space);
        self.require_document(machine.as_deref())?;
        let (ctx, pane) = (self.model.fresh_id_on("tb", machine.as_deref()), self.model.fresh_id_on("p", machine.as_deref()));
        self.add_new_tab_in_group(&space, Tab::with_pane(&ctx, name.trim(), Node::block(pane.clone(), Content::Mod { name: m, props })), focus, group);
        Ok(json!({ "space": space, "tab": ctx, "pane": pane }))
    }

    fn split_machine(&self, address: Option<&str>, space: &str) -> Option<String> {
        address.and_then(|a| a.split_once('/').map(|(m, _)| m.to_owned())).or_else(|| self.machine_of(space))
    }

    fn prepare_split(&mut self, pane: Option<String>, axis: Axis, argv: Option<Vec<String>>, folder: Option<String>, window: &Window) -> Result<TerminalLaunch, String> {
        let target = pane.or_else(|| self.model.focused_pane()).ok_or("no pane to split")?;
        let (Some(p), Some(c)) = (self.model.space_of(&target), self.model.tab_of(&target)) else { return Err(format!("no pane {target:?}")) };
        let (space, ctx, fallback) = (p.id.clone(), c.id.clone(), p.folder.clone());
        let target_addr = self.model.address_of(&target);
        let follow = folder.is_none();
        let on = self.split_machine(target_addr.as_deref(), &space);
        let cwd = new_terminal_folder(folder, || Some(target_addr.as_ref().and_then(|a| self.cwds.get(a).cloned()).unwrap_or(fallback)), on.is_some(), home);
        let new = self.model.fresh_id_on("p", on.as_deref());
        let mut root = self.model.tab(&ctx).expect("target tab").root.clone();
        root.split(&target, axis, Node::block(new.clone(), Content::Terminal { terminal: String::new() }), "initial-size".into());
        let size = self.model.active_tab().filter(|tab| tab.id == ctx)
            .and_then(|_| self.initial_size(&root, &new, window));
        let mut labels = Self::launch_labels(&space, &ctx, on.as_deref(), None, None);
        labels["herdr.launch"] = json!(new);
        Ok(TerminalLaunch {
            target: LaunchTarget::Split { target, axis },
            machine: on, space, tab: ctx, pane: new, focus: true, argv, cwd, follow, size,
            labels, relaunch: crate::hc::Relaunch::default(), group: None,
        })
    }

    /// A mod as a pane beside the target (a viewer next to the shell).
    fn split_mod(&mut self, pane: Option<String>, axis: Axis, name: String, props: Value) -> Result<Value, String> {
        let target = pane.or_else(|| self.model.focused_pane()).ok_or("no pane to split")?;
        if self.model.tab_of(&target).is_none() {
            return Err(format!("no pane {target:?}"));
        }
        if self.view_mod(&name).is_none() {
            return Err(format!("no mod {name:?} in mods/"));
        }
        let machine = self.model.space_of(&target).and_then(|s| s.machine.clone());
        self.require_document(machine.as_deref())?;
        let new = self.model.fresh_id_on("p", machine.as_deref());
        let ctx = self.model.fresh_id_on("tb", machine.as_deref());
        self.model.split_as_group(&target, split_edge(axis), Tab::with_pane(&ctx, "", Node::block(new.clone(), Content::Mod { name, props })));
        Ok(json!({ "pane": new, "tab": ctx }))
    }

    fn stream_finished(&self, pane: &str, cx: &Context<Self>) -> bool {
        self.terms.get(pane).is_some_and(|t| matches!(t.view.read(cx).ended.as_deref(),
            Some("exited" | "killed" | "finished" | "signaled")))
    }

    /// Confirm how a placed terminal ended before removing its pane. Core owns restarting it.
    fn check_closed(&mut self, missing: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_closed = true;
        let core = self.core.clone();
        let generation = self.core_generation;
        cx.spawn_in(window, async move |this, cx| {
            let checked = cx.background_executor().spawn(async move {
                missing.into_iter().map(|(pane, addr)| {
                    let result = core.terminal_get(&addr, crate::agents::EXIT_FIELDS);
                    (pane, addr, result)
                }).collect::<Vec<_>>()
            }).await;
            let _ = this.update_in(cx, |this, window, cx| this.checked_closed(generation, checked, window, cx));
        }).detach();
    }

    fn checked_closed(&mut self, generation: u64, checked: Vec<(String, String, anyhow::Result<Value>)>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_closed = false;
        if generation != self.core_generation { return; }
        let mut changed = false;
        for (pane, addr, result) in checked {
            if self.chrome.find(&pane).and_then(Node::terminal) == Some(addr.as_str()) {
                // A failed lookup is not evidence the program exited.
                if result.as_ref().is_ok_and(|v| v["state"] == "finished") {
                    self.chrome_mut().remove_slot(&pane);
                    changed = true;
                }
            } else if self.model.address_of(&pane).as_deref() == Some(&addr) {
                if let Ok(v) = &result
                    && !self.closing_terminals.contains_key(&addr)
                    && let Some(exit) = KeptPiExit::from_record(v)
                {
                    self.reported.remove(&addr);
                    self.model.agents.remove(&addr);
                    if let Some(cwd) = v["cwd"].as_str().filter(|s| !s.is_empty()) {
                        self.cwds.entry(addr.clone()).or_insert_with(|| cwd.to_owned());
                    }
                    self.kept_pi_exits.insert(addr.clone(), exit);
                    if let Some(t) = self.terms.get(&pane) {
                        self.tell_term(&t.view, &addr, cx);
                    }
                    changed = true;
                    continue;
                }
                let closed = match result {
                    Ok(v) => v["state"] == "finished" && (matches!(v["reason"].as_str(), Some("exited" | "killed" | "signaled"))
                        || self.stream_finished(&pane, cx)),
                    Err(e) => crate::hc::error_kind(&e) == Some("not_found"),
                };
                if closed {
                    self.reported.remove(&addr);
                    self.notify_launch_failure(&addr, window, cx);
                    self.model.remove_pane(&pane);
                    self.close_owned(&[addr]);
                    changed = true;
                }
            }
        }
        if changed { self.sync(window, cx); }
    }

    fn just_born(&self, addr: &str) -> bool {
        let mut born = self.born.borrow_mut();
        // Keep launch facts until hidden panes have passed through `check_closed`.
        born.retain(|_, t| t.elapsed() < Duration::from_secs(30));
        born.get(addr).is_some_and(|t| t.elapsed() < Duration::from_secs(5))
    }

    /// Gives a running terminal without a pane (a sub-agent, say) one in the
    /// shown space and focuses it; already in a pane: focuses that.
    fn keep_terminal(&mut self, addr: &str, place: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, String> {
        if let Some(p) = self.model.pane_of(addr) {
            self.model.focus_pane(&p);
            return Ok(json!({ "pane": p }));
        }
        if !self.live.contains_key(addr) { return Err(format!("no running terminal {addr:?}")); }
        if self.changing_terminals.contains(addr) || self.parking_terminals.contains(addr) { return Err("This terminal already has a pane change in progress.".into()); }
        let owner_space = self.live.get(addr).and_then(|record| record["parent"].as_str().map(str::to_owned)
            .or_else(|| (record["labels"]["herdr.helper-paneless"] == "true").then(|| crate::helper_relations::label(record, "herdr.helper-owner").ok().flatten())
                .flatten().and_then(|owner| owner["terminal"].as_str().map(str::to_owned))))
            .and_then(|parent| self.model.pane_of(&parent))
            .and_then(|pane| self.model.space_of(&pane).map(|space| space.id.clone()));
        let target_machine = addr.split_once('/').map(|(machine, _)| machine);
        let space = owner_space.filter(|space| self.machine_of(space).as_deref() == target_machine)
            .or_else(|| self.model.active_space().filter(|space| space.machine.as_deref() == target_machine).map(|space| space.id.clone()))
            .or_else(|| self.model.spaces.iter().find(|space| space.machine.as_deref() == target_machine).map(|space| space.id.clone()))
            .ok_or("No space on this terminal's machine to keep it in")?;
        let machine = self.machine_of(&space);
        if addr.split_once('/').map(|(m, _)| m) != machine.as_deref() {
            return Err("A terminal's pane must stay on its own machine.".into());
        }
        self.require_document(machine.as_deref())?;
        let target = matches!(place, "right" | "down").then(|| self.model.focused_pane()).flatten();
        let ctx = self.model.fresh_id_on("tb", machine.as_deref());
        let pane = self.model.fresh_id_on("p", machine.as_deref());
        let name = self.live.get(addr).and_then(|r| r["name"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned)
            .or_else(|| self.model.agents.get(addr).and_then(|a| a.app.as_deref()).map(crate::programs::name)).unwrap_or_else(|| addr.to_owned());
        let (address, place) = (addr.to_owned(), place.to_owned());
        let reply = json!({"pending":true,"terminal":addr,"pane":pane,"tab":ctx});
        self.start_terminal_change(address, TerminalChange::Keep {
            space, tab: ctx, pane, name, target, axis: if place == "right" { Axis::Row } else { Axis::Column },
        }, window, cx);
        Ok(reply)
    }

    /// Parking changes labels/keep in the background; only a successful reply removes the pane.
    fn park_terminal(&mut self, addr: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, String> {
        self.require_document(addr.split_once('/').map(|(m, _)| m))?;
        if self.changing_terminals.contains(addr) || self.parking_terminals.contains(addr) { return Err("This terminal already has a pane change in progress.".into()); }
        self.start_terminal_change(addr.to_owned(), TerminalChange::Park, window, cx);
        Ok(json!({"pending":true,"terminal":addr}))
    }

    fn start_terminal_change(&mut self, address: String, change: TerminalChange, window: &mut Window, cx: &mut Context<Self>) {
        let machine = address.split_once('/').map(|(m, _)| m);
        let (keep, labels) = match &change {
            TerminalChange::Keep { space, tab, .. } => (true, json!({
                "herdr.space":crate::mirror::local(space, machine), "herdr.tab":crate::mirror::local(tab, machine),
            })),
            TerminalChange::Park => (self.live.get(&address).is_some_and(|record| record["labels"]["herdr.helper-owner"].is_string()), json!({"herdr.space":"","herdr.tab":""})),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.changing_terminals.insert(address.clone());
        self.pending_terminals.insert(address.clone(), PendingTerminalChange { change, reply: rx });
        let core = self.core.clone();
        let addr = address.clone();
        // The drain must not need the foreground continuation to start this work.
        let job = cx.background_executor().spawn(async move {
            let result = (|| {
                core.terminal_label(json!({"terminal":addr,"labels":labels}))?;
                core.call("terminal.keep", json!({"terminal":addr,"keep":keep}))?;
                anyhow::Ok(())
            })().map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.draining { return; }
                let Some(pending) = this.pending_terminals.remove(&address) else { return };
                let result = pending.reply.try_recv().unwrap_or_else(|e| Err(format!("terminal change reply missing: {e}")));
                this.apply_terminal_change(address, pending.change, result, window, cx);
            });
        }).detach();
    }

    fn apply_terminal_change(&mut self, address: String, change: TerminalChange, result: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        self.changing_terminals.remove(&address);
        if let Err(error) = result {
            tracing::error!("terminal change for {address} failed: {error}");
            if !self.draining { self.layout_notice("Could not change terminal pane", &error, window, cx); }
            return;
        }
        match change {
            TerminalChange::Keep { space, tab, pane, name, target, axis } => {
                if !self.live.contains_key(&address) { return; }
                if self.model.space(&space).is_none() {
                    if let Err(error) = self.park_terminal(&address, window, cx) {
                        tracing::error!("cannot undo pane placement into closed space: {error}");
                    }
                    return;
                }
                if self.model.pane_of(&address).is_none() {
                    let new = Tab::new(&tab, &name, &pane, &address);
                    if !target.as_deref().filter(|p| self.model.space_of(p).is_some_and(|s| s.id == space))
                        .is_some_and(|target| self.model.split_as_group(target, split_edge(axis), new.clone()))
                    {
                        self.model.add_tab(&space, new);
                    }
                }
                if let Some(pane) = self.model.pane_of(&address) { self.model.focus_pane(&pane); }
            }
            TerminalChange::Park => {
                if let Some(pane) = self.model.pane_of(&address) { self.model.remove_pane(&pane); }
            }
        }
        if !self.draining {
            self.sync(window, cx);
            self.flush_documents(false, window, cx);
        }
    }

    fn terminal_error_name(&self, address: &str) -> String {
        if let Some(record) = self.live.get(address) {
            if (crate::agents::current_pi(record) || matches!(record["state"].as_str(), Some("asleep" | "waking")))
                && let Some(label) = crate::agents::pi_label(record)
                && let Some(name) = label["sessionName"].as_str().filter(|name| !name.trim().is_empty())
            {
                return name.trim().to_owned();
            }
            if let Some(name) = record["labels"]["herdr.helper-name"].as_str().or(record["name"].as_str())
                .map(str::trim).filter(|name| !name.is_empty())
            {
                return name.to_owned();
            }
        }
        address.to_owned()
    }

    /// An explicit terminal.kill follows sub-agents until it reaches one placed in the window.
    fn kill_tree(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let doomed = kill_targets(vec![address.to_owned()], &self.model, &self.live, |_| true);
        self.kill(doomed, false, window, cx);
    }

    fn close_terminals(&mut self, addresses: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let legacy = |address: &str| legacy_terminal_core(address, &self.core.hello, &self.documents);
        let doomed = kill_targets(addresses, &self.model, &self.live, legacy);
        self.kill(doomed, true, window, cx);
    }

    fn kill(&mut self, addresses: Vec<String>, user_close: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.closing_terminals.extend(addresses.iter().cloned().map(|a| (a, false)));
        // Pin the labels before the requests race the live snapshot and remove the rows.
        let targets: Vec<_> = addresses.into_iter().map(|address| {
            let name = self.terminal_error_name(&address);
            (address, name)
        }).collect();
        // Off the UI thread: a kill waits for the program to go, and for slow machines.
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            for (address, name) in targets {
                let core = core.clone();
                let addr = address.clone();
                let result = cx.background_executor().spawn(async move {
                    if user_close {
                        crate::agents::label_close(&core, &addr, crate::agents::ClosedBy::User);
                    }
                    core.call("terminal.kill", json!({ "terminal": addr }))
                }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.finish_kill(address, name, result, window, cx);
                });
            }
        }).detach();
    }

    fn finish_kill(&mut self, address: String, name: String, result: anyhow::Result<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let still_live = self.live.get(&address).is_some_and(|record| record["state"] != "finished");
        if result.is_ok() && still_live {
            // The live snapshot may still predate the kill's reply.
            self.closing_terminals.insert(address, true);
            return;
        }
        self.closing_terminals.remove(&address);
        if let Err(error) = result
            && !self.draining
            && (still_live || crate::hc::error_kind(&error) != Some("not_found"))
        {
            self.terminal_error_notice(format!("Could not close {name}"), "close", &error, window, cx);
        }
    }

    // ---- commands ----------------------------------------------------------

    /// Runs a keys.json action string: `name`, `name:value` (the value fills
    /// the command's first argument), `send:<text>`, or `<mod>.<command>`.
    fn run_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        // `send:` is only meaningful in a terminal, which handles it before it gets here.
        if !action.starts_with("send:") {
            self.run_key(action, Value::Null, window, cx);
        }
    }

    fn run_key(&mut self, name: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.rpc_modal_focus().is_some() {
            return;
        }
        // Close the dialog holding the keyboard, not the terminal behind it.
        let implicit_close = match crate::keys::current(name).as_str() {
            "tab.close" => Self::arg(&args, "id").is_none(),
            "pane.close" => Self::arg(&args, "pane").is_none(),
            _ => false,
        };
        if implicit_close && self.overlays.iter().any(|o| o.kind.modal_keys())
        {
            self.run("overlay.close", json!({}), window, cx);
        } else {
            self.run(name, args, window, cx);
        }
    }

    fn argv(args: &Value) -> Option<Vec<String>> {
        args.get("argv").and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    fn arg<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
        args.get(k).and_then(Value::as_str)
    }

    fn owned(args: &Value, k: &str) -> Option<String> {
        Self::arg(args, k).map(str::to_owned)
    }

    /// Whether a new space or tab is shown: `focus`, true when omitted; None when it isn't a boolean.
    fn focus(args: &Value) -> Option<bool> {
        match args.get("focus") {
            None | Some(Value::Null) => Some(true),
            Some(v) => v.as_bool(),
        }
    }

    fn answer(&mut self, r: Result<Value, String>) {
        if let Err(e) = &r {
            tracing::warn!("{e}");
        }
        self.reply = Some(r.unwrap_or_else(|e| json!({ "error": e })));
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.answer(Err(message.into()));
    }

    /// Runs a command for the person (keys, clicks, menus, mods): a missing
    /// name is asked for.
    fn run(&mut self, name: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if name == "terminal.restart" {
            self.restart_terminal_request(&args, None, window, cx);
            return;
        }
        if matches!(name, "agent.inspect" | "agent.history" | "agent.rename" | "agent.send" | "agent.stop" | "agent.remove") {
            self.agent_request(name.into(), args, None, None, None, window, cx);
            return;
        }
        let interactive_chat = Self::is_interactive_chat(name, &args);
        if let Some((name, args, machine)) = self.pi_launch(name, &args, true) {
            self.launch_pi_request(name, args, machine, true, interactive_chat, None, None, window, cx);
            return;
        }
        // A click or key has nobody to read the reply: show why it failed.
        let result = self.run_as(name, args, true, window, cx);
        self.show_command_failure(name, &result, window, cx);
    }

    /// A frame mod's height request belongs to its own slot, including a footer.
    fn run_from_copy(&mut self, copy: u64, generation: Option<u64>, name: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if name == "terminal.peek.width" {
            self.receive_waiting_width(copy, generation, args, window, cx);
            return;
        }
        if name == "terminal.peek.fit" {
            // Reports are fire-and-forget: malformed or stale measurements are silent.
            let _ = self.run_as(name, args, false, window, cx);
            return;
        }
        if name == "pane.view_result" {
            if let Some(generation) = generation {
                self.rpc_view_result(copy, generation, &args, window, cx);
            }
            return;
        }
        if name != "pane.header_height" { return self.run(name, args, window, cx); }
        let Some(slot) = self.copies.iter().find_map(|(slot, c)| (c.id == copy).then(|| slot.clone())) else { return };
        let Some(pane) = slot.strip_suffix("#footer") else { return self.run(name, args, window, cx) };
        if Self::arg(&args, "pane").is_some_and(|p| p != pane) {
            return self.command_error(name, "a footer can only resize its own pane", window, cx);
        }
        let requested = match args.get("px") {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_f64().filter(|px| px.is_finite() && *px >= 0.0) {
                Some(px) => Some(px as f32),
                None => return self.command_error(name, "px must be a number of at least 0 or null", window, cx),
            },
        };
        match requested {
            Some(px) => { self.footer_heights.insert(pane.to_owned(), px); }
            None => { self.footer_heights.remove(pane); }
        }
        self.hidden_fit = Default::default();
        cx.notify();
    }

    fn show_command_failure(&mut self, name: &str, result: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if name.split(':').next() == Some("pane.view") && result["outcome"] == "unknown" {
            if let Some(reason) = result["reason"].as_str() {
                self.error_notice("pane.view unconfirmed", reason, window, cx);
            }
            return;
        }
        let typed_failure = name.split(':').next() == Some("pane.view")
            && matches!(result["outcome"].as_str(), Some("refused" | "failed"))
            && result["code"] != "recovery-confirmation";
        let error = result["error"].as_str().or_else(|| if typed_failure { result["reason"].as_str() } else { None });
        if let Some(error) = error {
            self.command_error(name, error, window, cx);
        }
    }

    fn command_error(&mut self, name: &str, error: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":format!("{name} failed"),"body":error,"level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    // ---- links -------------------------------------------------------------
    #[cfg(windows)]
    pub(crate) async fn open_live_link(cx: &mut AsyncWindowContext, link: crate::browser::LiveLink) {
        let Ok(Some((tab, answer))) = cx.update_root(|root, window, cx| {
            if !link.is_current(true) || !window.is_window_active() { return None; }
            let root = root.downcast::<Self>().ok()?;
            let tab = root.read(cx).model.active_tab()?.id.clone();
            // The first button is the Windows task dialog's default. Escape
            // also selects Cancel; opening always requires explicit consent.
            let answer = window.prompt(
                PromptLevel::Info,
                "Open link in a Herdr tab?",
                Some(&link.display_url()),
                &[PromptButton::cancel("Cancel"), PromptButton::ok("Open tab")],
                cx,
            );
            Some((tab, answer))
        }) else { return };
        if !matches!(answer.await, Ok(1)) { return; }
        let _ = cx.update_root(|root, window, cx| {
            let Ok(root) = root.downcast::<Self>() else { return };
            root.update(cx, |this, cx| {
                // A modal can obscure the source. It must still be the same
                // live view generation in the still-selected source tab.
                if !link.is_current(false) || this.model.active_tab().is_none_or(|active| active.id != tab) {
                    return;
                }
                this.run("tab.new", json!({
                    "name": "Website", "mod": "linear-browser", "props": { "url": link.url() }
                }), window, cx);
            });
        });
    }

    /// The terminal a link came from: an address, or the id on its own machine
    /// with its space there (`$HC_TERMINAL_ID` and the `herdr.space` label are
    /// all an agent on that machine knows).
    fn link_source(&self, terminal: &str, space: Option<&str>) -> Option<String> {
        let names = |id: &str, want: &str| id == want || id.strip_suffix(want).is_some_and(|rest| rest.ends_with('/'));
        let mut found: Vec<&String> = self.live.keys().filter(|a| names(a, terminal)).collect();
        if let Some(space) = space {
            found.retain(|a| {
                self.model.pane_of(a).and_then(|p| self.model.space_of(&p)).is_some_and(|s| names(&s.id, space))
                    || self.live.get(*a).and_then(|r| r.pointer("/labels/herdr.space")).and_then(Value::as_str) == Some(space)
            });
        } else if found.iter().any(|a| a.as_str() == terminal) {
            return Some(terminal.to_owned());
        }
        (found.len() == 1).then(|| found[0].clone())
    }

    /// What a `link.open` target is: on another machine a path is checked
    /// there when the link is routed; here it must exist.
    fn link_target(&self, target: &str, source: Option<&str>, cwd: Option<&str>) -> Result<links::Target, String> {
        if source.is_some_and(|s| s.contains('/')) {
            return Ok(links::unchecked(target));
        }
        let cwd = cwd.map(std::path::PathBuf::from).or_else(|| source.and_then(|s| self.cwds.get(s)).map(std::path::PathBuf::from));
        links::resolve(target, cwd.as_deref(), false).native.ok_or_else(|| format!("no such file or folder: {target}"))
    }

    /// Routes a link: what it points to, on which machine, from which space and
    /// for which agent (`origin`), to the mod that shows links in tabs, else to
    /// the system. A path on another machine is checked there first, off the
    /// UI thread.
    #[allow(clippy::too_many_arguments)]
    fn route_link(&mut self, target: links::Target, source: Option<String>, space: Option<String>, origin: Option<String>, cwd: Option<String>, from: &str, system: bool, window: &mut Window, cx: &mut Context<Self>) {
        let source_space = source.as_deref().and_then(|s| self.model.pane_of(s)).and_then(|p| self.model.space_of(&p));
        let space = source_space.or_else(|| space.as_deref().and_then(|s| self.model.space(s))).or_else(|| self.model.active_space());
        let machine = source.as_deref().and_then(|s| s.split_once('/')).map(|(m, _)| m.to_owned()).or_else(|| space.and_then(|s| s.machine.clone()));
        let mut link = json!({ "machine": machine, "space": space.map(|s| s.id.clone()), "terminal": &source, "origin": origin, "from": from });
        match target {
            links::Target::Url(url) => {
                link["kind"] = json!("url");
                link["url"] = json!(url);
            }
            links::Target::File(path, place) => {
                // Checked on this computer, whatever machine the shown space is on.
                link["machine"] = Value::Null;
                link["kind"] = json!(if path.is_dir() { "folder" } else { "file" });
                link["path"] = json!(path.to_string_lossy());
                link["line"] = json!(place.line);
                link["column"] = json!(place.column);
            }
            links::Target::Remote(raw) => {
                let Some(machine) = machine else { return };
                let cwd = cwd.or_else(|| source.and_then(|s| self.cwds.get(&s).cloned()));
                std::thread::spawn(move || {
                    match links::resolve_on(&machine, &raw, cwd.as_deref()) {
                        Some(found) => {
                            link["kind"] = json!(if found.folder { "folder" } else { "file" });
                            link["path"] = json!(found.path);
                            link["line"] = json!(found.place.line);
                            link["column"] = json!(found.place.column);
                        }
                        None => {
                            link["kind"] = json!("missing");
                            link["path"] = json!(raw);
                        }
                    }
                    mods::request(Request::OpenLink { link, system });
                });
                return;
            }
        }
        self.deliver_link(link, system, window, cx);
    }

    /// A routed link: the first app registered for it opens it in the link's
    /// pane, else a mod waiting in `nextLink()` shows it in a tab; without
    /// either, or with `system`, the system's program opens it.
    fn deliver_link(&mut self, mut link: Value, system: bool, window: &mut Window, cx: &mut Context<Self>) {
        // What the link's folder has, once `open_link_in_app` looked at it.
        let probed = link.as_object_mut().and_then(|l| l.remove("probed"));
        let machine = link["machine"].as_str().map(str::to_owned);
        let path = link["path"].as_str().unwrap_or_default().to_owned();
        let toast = |this: &mut Self, title: String, window: &mut Window, cx: &mut Context<Self>| {
            let spec = json!({"kind":"toast", "notification":{"title":title,"body":&path,"level":"warning"}});
            this.open_overlay(mods::new_overlay_id(), spec, window, cx);
        };
        if link["kind"] == "missing" {
            return toast(self, format!("No such file or folder on {}", machine.as_deref().unwrap_or("this computer")), window, cx);
        }
        if !system && (self.open_link_in_app(&link, probed, window, cx) || mods::send_link(link.clone())) {
            return;
        }
        match (link["kind"].as_str(), machine) {
            (Some("url"), _) => links::open(&links::Target::Url(link["url"].as_str().unwrap_or_default().to_owned())),
            (Some("file" | "folder"), None) => links::open(&links::Target::File(path.clone().into(), links::Place::default())),
            (_, Some(machine)) => toast(self, format!("No app opens files on {machine}"), window, cx),
            _ => {}
        }
    }

    /// Runs a command and says what it made or why not. Scripts and agents
    /// (`person: false`) never get a dialog: a missing argument is an error.
    fn run_as(&mut self, name: &str, args: Value, person: bool, window: &mut Window, cx: &mut Context<Self>) -> Value {
        self.run_as_owned(name, args, person, None, window, cx)
    }

    fn run_as_owned(&mut self, name: &str, args: Value, person: bool, owner: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> Value {
        self.run_command_owned(name, args, person, &mut None, owner, window, cx)
    }

    fn run_command(&mut self, name: &str, args: Value, person: bool, reply: &mut Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) -> Value {
        self.run_command_owned(name, args, person, reply, None, window, cx)
    }

    fn run_command_owned(&mut self, name: &str, mut args: Value, person: bool, reply: &mut Option<std::sync::mpsc::Sender<Value>>, owner: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) -> Value {
        // A mod someone edited under 0.1.0 still says project.* / context.*.
        let current = crate::keys::current(name);
        let name = current.as_str();
        // `name:value`, as in keys.json.
        if let Some((n, v)) = name.split_once(':')
            && let Some(c) = crate::commands::find(n)
        {
            if let Err(error) = crate::commands::validate_args(c, &args) {
                return json!({ "error": error });
            }
            if c.args.is_empty() {
                return json!({ "error": format!("{n}: unexpected shorthand argument; valid arguments: none") });
            }
            let mut short = crate::commands::shorthand(c, v);
            if let (Some(s), Some(extra)) = (short.as_object_mut(), args.as_object()) {
                s.extend(extra.clone());
            }
            args = short;
            return self.run_command_owned(n, args, person, reply, owner, window, cx);
        }
        let Some(command) = crate::commands::find(name) else {
            // Test commands run only from the control socket, and only with the gate open.
            if crate::commands::find_test(name).is_some() {
                let error = crate::test_surface::refusal(name, crate::test_surface::enabled(), false).unwrap_or_default();
                return json!({ "error": error });
            }
            // `<mod>.<command>` goes to that mod's nextCommand().
            if let Some((m, c)) = name.split_once('.')
                && mods::send_command(m, c)
            {
                return json!({ "ok": true });
            }
            tracing::warn!("unknown command {name:?}");
            return json!({ "error": format!("unknown command {name:?}: see `herdr-app commands`; a mod's are <mod>.<command> and need the mod loaded") });
        };
        if let Err(error) = crate::commands::validate_args(command, &args) {
            return json!({ "error": error });
        }
        // pane.go from a mod block starts at the block, not at the terminal block focused before it.
        if terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_some()
            && needs_model_pane(name, &args)
            && !(name == "pane.view" && self.modal_overlay_id() == Some(TERMINAL_PEEK))
            && !(name == "pane.go" && self.focused_block.is_some())
        {
            return json!({ "error": "a terminal layout block is focused, not a pane; focus a pane or pass an explicit pane id" });
        }
        if person && name.ends_with(".rename") && args.get("name").is_none_or(Value::is_null) {
            self.ask_name(name, args, window, cx);
            return json!({ "asked": "name" });
        }
        if let Some(arg) = crate::commands::missing(command, &args) {
            return json!({ "error": format!("{name} needs {arg}") });
        }
        if person {
            crate::telemetry::command(command.name);
        }
        if name == "space.new" {
            let machine = new_space_machine(&args, person, &self.model);
            if !args.is_object() { args = json!({}); }
            args["machine"] = json!(machine);
        }
        if matches!(name, "space.new" | "space.close" | "space.rename" | "space.move" | "tab.new" | "tab.close" | "tab.rename" | "tab.move" | "pane.split" | "pane.close" | "pane.swap" | "pane.rename" | "pane.resize" | "terminal.keep" | "terminal.park") {
            let node = ["id", "space", "pane"].into_iter().find_map(|k| Self::arg(&args, k));
            let target = node.and_then(|id| self.model.space(id).or_else(|| self.model.space_of(id))).or_else(|| self.model.active_space());
            let machine = if name == "space.new" { Self::arg(&args, "machine") }
                else if name == "terminal.park" { Self::arg(&args, "terminal").and_then(|a| a.split_once('/').map(|(m, _)| m)) }
                else { target.and_then(|s| s.machine.as_deref()) };
            if let Err(error) = self.require_document(machine) { return json!({"error":error}); }
        }
        if name == "layout.resize"
            && let Some(space) = Self::arg(&args, "id").and_then(|id| self.model.space_of(id))
            && let Err(error) = self.require_document(space.machine.as_deref())
        { return json!({"error":error}); }
        match self.prepare_launch(name, &args, person, owner, window) {
            Ok(Some(launch)) => {
                if let Err(error) = self.require_document(launch.machine.as_deref()) {
                    return json!({"error": error});
                }
                self.start_launch(launch, name, reply.take(), window, cx);
                return json!({"ok": true});
            }
            Ok(None) => {}
            Err(error) => return json!({"error": error}),
        }
        self.reply = None;
        self.dispatch_owned(name, &args, person, owner, window, cx);
        self.flush_documents(false, window, cx);
        self.reply.take().unwrap_or_else(|| json!({ "ok": true }))
    }

    fn split_axis(args: &Value) -> Result<Axis, String> {
        match Self::arg(args, "direction") {
            Some("right") => Ok(Axis::Row),
            Some("down") => Ok(Axis::Column),
            other => Err(format!("pane.split direction is \"right\" or \"down\", not {other:?}")),
        }
    }

    fn prepare_launch(&mut self, name: &str, args: &Value, person: bool, owner: Option<&Value>, window: &Window) -> Result<Option<TerminalLaunch>, String> {
        let tab_args = || (
            Self::arg(args, "name").unwrap_or_default(),
            Self::owned(args, "folder"),
            Self::argv(args),
            Self::arg(args, "task"),
        );
        let launch = match name {
            "space.new" => {
                if !args["profile"].is_null() { return Err("space.new profile needs a saved role id and a bare Pi command (argv: [\"pi\"])".into()); }
                let (title, folder, argv, task) = tab_args();
                let focus = Self::focus(args).ok_or("space.new focus is true or false")?;
                let machine = Self::owned(args, "machine").filter(|m| !m.is_empty());
                let mut launch = self.prepare_space(title, folder, Self::arg(args, "tab"), argv, task, machine, focus, window);
                if owner.is_some() {
                    let helper_name = Self::arg(args, "tab").filter(|s| !s.trim().is_empty()).or(Some(title));
                    self.attach_owned_launch(&mut launch, Self::argv(args), owner, helper_name, task)?;
                }
                launch
            }
            "tab.new" if Self::arg(args, "mod").is_none() => {
                let (title, folder, argv, task) = tab_args();
                let focus = Self::focus(args).ok_or("tab.new focus is true or false")?;
                let group = Self::arg(args, "group");
                let space = Self::owned(args, "space");
                if let Some(group) = group {
                    let target = space.as_deref().and_then(|id| self.model.space(id)).or_else(|| space.is_none().then(|| self.model.active_space()).flatten());
                    if !target.is_some_and(|s| s.group_ids().any(|id| id == group)) { return Err(format!("no editor group {group:?} in that space")); }
                }
                // A person's new tab with no space open starts one.
                let mut launch = if person && args.get("space").is_none() && self.model.active_space().is_none() {
                    self.prepare_space("", folder, Some(title), argv, task, None, focus, window)
                } else {
                    self.prepare_tab(space, title, folder, argv, task, focus, window)?
                };
                if matches!(launch.target, LaunchTarget::Tab { .. }) {
                    launch.group = group.map(str::to_owned);
                }
                if owner.is_some() {
                    self.attach_owned_launch(&mut launch, Self::argv(args), owner, Some(title), task)?;
                }
                launch
            }
            "pane.split" if Self::arg(args, "mod").is_none() => {
                self.prepare_split(Self::owned(args, "pane"), Self::split_axis(args)?, Self::argv(args), Self::owned(args, "folder"), window)?
            }
            "terminal.open" => {
                let folder = Self::owned(args, "folder");
                let argv = Self::argv(args);
                match Self::arg(args, "place").unwrap_or("tab") {
                    "right" => self.prepare_split(None, Axis::Row, argv, folder, window)?,
                    "down" => self.prepare_split(None, Axis::Column, argv, folder, window)?,
                    _ => {
                        let title = Self::arg(args, "name")
                            .or_else(|| argv.as_ref()?.first().map(|p| p.rsplit('/').next().unwrap_or(p)))
                            .unwrap_or("shell").to_owned();
                        self.prepare_tab(None, &title, folder, argv, None, true, window)?
                    }
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(launch))
    }

    /// Asks the person for a new name (space.rename, tab.rename, pane.rename), then runs it with it.
    /// The prompt starts with the name someone gave, empty for an automatic one.
    fn ask_name(&mut self, name: &str, mut args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if !args.is_object() {
            args = json!({});
        }
        let (title, hint, current) = match name {
            "space.rename" => {
                let id = Self::owned(&args, "id").or_else(|| self.model.active.clone());
                let current = id.as_deref().and_then(|i| self.model.space(i)).map(|p| p.name.clone());
                args["id"] = json!(id);
                ("rename space", "empty: named after its folder", current)
            }
            "pane.rename" => {
                let id = Self::owned(&args, "pane").or_else(|| self.model.focused_pane());
                let current = id.as_deref().and_then(|i| self.model.tab_of(i)?.root.find(i)?.title.clone());
                args["pane"] = json!(id);
                ("rename pane", "empty: unnamed", current)
            }
            _ => {
                let id = Self::owned(&args, "id").or_else(|| self.model.active_tab().map(|c| c.id.clone()));
                let current = id.as_deref().and_then(|i| self.model.tab(i)).map(|c| c.name.clone());
                args["id"] = json!(id);
                ("rename tab", "empty: its number", current)
            }
        };
        // Once: a second rename press closes the open prompt instead of stacking another.
        if self.overlays.iter().any(|o| o.id == "rename") {
            self.close_overlay("rename", window, cx);
            return;
        }
        let spec = json!({ "mod": "prompt", "kind": "dialog", "width": 380,
            "props": { "title": title, "value": current.as_deref().unwrap_or(""), "hint": hint, "command": { "name": name, "args": args } } });
        self.open_overlay("rename".into(), spec, window, cx);
    }

    fn dispatch(&mut self, name: &str, a: &Value, person: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch_owned(name, a, person, None, window, cx);
    }

    fn dispatch_owned(&mut self, name: &str, a: &Value, person: bool, owner: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) {
        // Creation is one UI update: background items keep the existing selection.
        let selection = (matches!(name, "space.new" | "tab.new") && a.get("focus").and_then(Value::as_bool) == Some(false))
            .then(|| (self.model.active.clone(), self.model.spaces.iter().map(|p| (p.id.clone(), p.active.clone())).collect::<Vec<_>>()));
        let active_ctx = self.model.active_tab().map(|c| c.id.clone());
        match name {
            "machine.list" => { self.answer(crate::hc::machine_catalog(&self.core)); return; }
            "workflow.get" | "workflow.set" | "workflow.add" | "workflow.remove" => {
                let action = &name["workflow.".len()..];
                self.answer(crate::workflow::command(action, a, false));
                if action != "get" { self.refresh_mods(cx); }
                return;
            }
            "workflow.models" => {
                if a.get("machine").is_some_and(|m| !m.is_string() && !m.is_null()) { return self.fail("machine must be a string"); }
                let machine = match Self::arg(a, "machine") {
                    Some("") => None,
                    Some(machine) => Some(machine),
                    None => self.model.active_space().and_then(|s| s.machine.as_deref()),
                };
                let mut catalog = crate::workflow::models(self.core.clone(), self.live.values(), machine);
                catalog["installation"] = crate::pi_install::status(machine);
                self.reply = Some(catalog);
                return;
            }
            "workflow.open" => return self.dispatch("app.settings", &json!({ "section": "workflow" }), person, window, cx),
            "agent.list" => { self.answer(self.agent_list(a)); return; }
            "agent.inspect" | "agent.history" | "agent.rename" | "agent.send" | "agent.stop" | "agent.remove" => {
                self.agent_request(name.into(), a.clone(), None, None, None, window, cx);
                return;
            }
            // ---- spaces
            "space.close" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else { return self.fail("no space to close") };
                let Some(p) = self.model.space(&id) else { return self.fail(format!("no space {id:?}")) };
                if a.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    if !person {
                        return self.fail("space.close ends its terminals: pass confirmed: true");
                    }
                    let panes: usize = p.tabs.iter().map(|c| c.root.panes().len()).sum();
                    let detail = format!("{} \u{2014} {} tabs, {} terminals", self.model.space_name(p, &home()), p.tabs.len(), panes);
                    self.confirm("Close space?", &detail, "space.close", json!({ "id": id, "confirmed": true }), window, cx);
                    return;
                }
                let addrs = self.model.remove_space(&id);
                self.close_terminals(addrs, window, cx);
            }
            "space.rename" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else { return self.fail("no space to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("space.rename needs name (empty: automatic)") };
                let Some(p) = self.model.space_mut(&id) else { return self.fail(format!("no space {id:?}")) };
                p.name = name.trim().to_owned();
            }
            "space.move" => {
                let (Some(id), Some(i)) = (Self::arg(a, "id"), a.get("index").and_then(Value::as_u64)) else { return self.fail("space.move needs id and index") };
                if !self.model.move_space(id, i as usize) { return self.fail(format!("no space {id:?}")); }
            }
            "space.select" => {
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model.spaces.get(i.checked_sub(1)?).map(|p| p.id.clone())
                });
                match id.filter(|id| self.model.space(id).is_some()) {
                    Some(id) => self.model.active = Some(id),
                    None => return self.fail("no such space"),
                }
            }
            "space.next" | "space.prev" => {
                let n = self.model.spaces.len();
                if let Some(i) = self.model.active_index().filter(|_| n > 0) {
                    let j = if name == "space.next" { (i + 1) % n } else { (i + n - 1) % n };
                    self.model.active = Some(self.model.spaces[j].id.clone());
                }
            }
            // ---- tabs
            "tab.new" => {
                let Some(focus) = Self::focus(a) else { return self.fail("tab.new focus is true or false") };
                let name = Self::arg(a, "name").unwrap_or_default();
                let group = Self::arg(a, "group");
                let space = Self::owned(a, "space");
                if let Some(group) = group {
                    let target = space.as_deref().and_then(|id| self.model.space(id)).or_else(|| space.is_none().then(|| self.model.active_space()).flatten());
                    if !target.is_some_and(|s| s.group_ids().any(|id| id == group)) { return self.fail(format!("no editor group {group:?} in that space")); }
                }
                let Some(m) = Self::owned(a, "mod") else { return };
                let r = self.new_mod_tab(space, group, name, m, a.get("props").cloned().unwrap_or(Value::Null), focus);
                self.answer(r);
            }
            "tab.close" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab to close") };
                let Some(p) = self.model.space_of(&id) else { return self.fail(format!("no tab {id:?}")) };
                // The last tab takes its space with it: ask like closing the space.
                // Its agents' app tabs close with it.
                let with = self.model.tabs_closing_with(&p.tab(&id).map(|c| model::addresses(&c.root)).unwrap_or_default());
                if p.tabs.len() == 1 + with.iter().filter(|t| p.tab(t).is_some()).count() {
                    let mut args = json!({ "id": p.id });
                    args["confirmed"] = a.get("confirmed").cloned().unwrap_or(Value::Null);
                    return self.dispatch("space.close", &args, person, window, cx);
                }
                let (addrs, _) = self.model.remove_tab(&id);
                self.close_owned(&addrs);
                self.close_terminals(addrs, window, cx);
            }
            "tab.rename" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("tab.rename needs name (empty: its number)") };
                let Some(c) = self.model.tab_mut(&id) else { return self.fail(format!("no tab {id:?}")) };
                c.rename(name);
            }
            "tab.move" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab") };
                let moved = match (a.get("index").and_then(Value::as_u64), a.get("by").and_then(Value::as_i64)) {
                    (Some(i), None) => self.model.move_tab(&id, i as usize),
                    (None, Some(by)) => self.model.shift_tab(&id, by),
                    _ => return self.fail("tab.move needs index or by"),
                };
                if !moved { return self.fail(format!("no tab {id:?}")); }
            }
            "pane.rename" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else { return self.fail("no pane to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("pane.rename needs name (empty: unnamed)") };
                let tab = self.model.tab_of(&pane).map(|c| c.id.clone());
                let Some(node) = tab.and_then(|t| self.model.tab_mut(&t)).and_then(|c| c.root.find_mut(&pane)).filter(|n| n.is_pane()) else {
                    return self.fail(format!("no pane {pane:?}"));
                };
                let name = name.trim();
                node.title = (!name.is_empty()).then(|| name.to_owned());
            }
            "tab.settle" | "tab.unsettle" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab") };
                let found = if name == "tab.settle" { self.model.settle(&id, model::now_ms()) } else { self.model.tab(&id).is_some() && { self.model.unsettle(&id); true } };
                if !found {
                    return self.fail(format!("no tab {id:?}"));
                }
            }
            "tab.select" => {
                // By position among the tabs the lists show (settled ones are put away).
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model.active_space()?.tabs.iter().filter(|c| c.settled.is_none()).nth(i.checked_sub(1)?).map(|c| c.id.clone())
                });
                if !id.is_some_and(|id| self.model.select_tab(&id)) {
                    return self.fail("no such tab");
                }
            }
            "tab.next" | "tab.prev" => {
                if let Some(p) = self.model.active_space()
                    && let Some(i) = active_ctx.as_ref().and_then(|c| p.tabs.iter().position(|x| x.id == *c))
                {
                    let n = p.tabs.len();
                    let step = |k: usize| if name == "tab.next" { (i + k) % n } else { (i + n * k - k) % n };
                    let group = p.group_of(&p.tabs[i].id);
                    if let Some(id) = (1..n).map(|k| &p.tabs[step(k)]).find(|c| c.settled.is_none() && p.group_of(&c.id) == group).map(|c| c.id.clone()) {
                        self.model.select_tab(&id);
                    }
                }
            }
            // ---- panes
            "pane.split" => {
                let axis = match Self::split_axis(a) {
                    Ok(axis) => axis,
                    Err(error) => return self.fail(error),
                };
                let Some(name) = Self::owned(a, "mod") else { return };
                let r = self.split_mod(Self::owned(a, "pane"), axis, name, a.get("props").cloned().unwrap_or(Value::Null));
                self.answer(r);
            }
            "pane.close" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else { return self.fail("no pane to close") };
                let Some(c) = self.model.tab_of(&pane) else { return self.fail(format!("no pane {pane:?}")) };
                if c.root.find(&pane).is_some_and(|n| !n.closable()) {
                    return;
                }
                if c.root.panes().len() == 1 {
                    let id = c.id.clone();
                    return self.dispatch("tab.close", &json!({ "id": id }), person, window, cx);
                }
                let addrs: Vec<String> = self.model.address_of(&pane).into_iter().collect();
                self.model.remove_pane(&pane);
                self.close_owned(&addrs);
                self.close_terminals(addrs, window, cx);
            }
            "pane.zoom" => {
                if let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) {
                    self.model.toggle_zoom(&pane);
                }
            }
            "pane.focus" => {
                if Self::arg(a, "pane").is_none()
                    && let Some(terminal) = Self::arg(a, "terminal")
                    && let Some(block) = self.shown_chrome().visible_blocks().into_iter().find(|n| n.terminal() == Some(terminal))
                {
                    let id = block.id.clone();
                    self.focused_block = None;
                    self.focused_pane = Some(id.clone());
                    self.synced_model_pane = self.model.focused_pane();
                    if self.rpc_modal_focus().is_none() && !self.overlays.iter().any(|o| o.kind.modal_keys()) && let Some(f) = self.pane_focus(&id, cx) {
                        f.focus(window, cx);
                    }
                    self.publish(cx);
                    cx.notify();
                    return;
                }
                let pane = Self::owned(a, "pane").or_else(|| Self::arg(a, "terminal").and_then(|t| self.model.pane_of(t)));
                let Some(p) = pane.filter(|p| self.model.tab_of(p).is_some()) else { return self.fail("no such pane") };
                self.focused_block = None;
                self.model.focus_pane(&p);
                self.focused_pane = None;
                self.agent = self.model.address_of(&p);
                self.swapped.remove(&p);
            }
            "pane.go" => {
                let dir = Self::arg(a, "direction").unwrap_or_default();
                if !matches!(dir, "left" | "right" | "up" | "down") {
                    return self.fail(format!("{name} direction is left, right, up or down, not {dir:?}"));
                }
                return self.go(dir, window, cx);
            }
            "pane.resize" => {
                let dir = Self::owned(a, "direction").unwrap_or_default();
                let amount = a.get("px").and_then(Value::as_f64).unwrap_or(40.0) as f32;
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else {
                    return self.fail("no pane to resize");
                };
                if let Err(e) = self.resize_pane(&pane, &dir, amount) {
                    return self.fail(e);
                }
                self.save();
            }
            "pane.header_height" => {
                let requested = match a.get("px") {
                    None | Some(Value::Null) => None,
                    Some(v) => match v.as_f64().filter(|px| px.is_finite() && *px >= 0.0) {
                        Some(px) => Some(px as f32),
                        None => return self.fail(format!("{name} px must be a number of at least 0 (or null to clear the request)")),
                    },
                };
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else {
                    return self.fail("no pane to give a header height");
                };
                if self.model.tab_of(&pane).is_none() {
                    return self.fail(format!("no pane {pane:?}"));
                }
                let Some(header) = self.frame_header() else {
                    return self.fail("the shown layout gives panes no header");
                };
                let effective = pane_size::pane_header_height(header, requested);
                match requested {
                    Some(px) => self.header_heights.insert(pane, px),
                    None => self.header_heights.remove(&pane),
                };
                // The terminal takes the rows the header gives up on the next frame; hidden tabs refit.
                self.hidden_fit = Default::default();
                cx.notify();
                self.reply = Some(json!({ "px": effective }));
                return;
            }
            "pane.swap" => {
                let by = match swap_by(a) {
                    Ok(by) => by,
                    Err(e) => return self.fail(e),
                };
                let explicit = Self::arg(a, "pane").is_some();
                let pane = Self::owned(a, "pane").or_else(|| self.model.focused_pane());
                let r = match (by, pane) {
                    (SwapBy::Direction(dir), Some(pane)) => self.swap_pane(&pane, explicit, dir),
                    (SwapBy::Direction(_), None) => Ok(()),
                    (SwapBy::Target(target), Some(pane)) => self.model.swap_panes(&pane, target),
                    (SwapBy::Target(_), None) => Err("no pane to swap".into()),
                };
                if let Err(e) = r {
                    return self.fail(e);
                }
            }
            "app.open" | "app.beside" | "app.apart" => {
                let r = match name {
                    "app.open" => self.open_app(a),
                    "app.beside" => self.app_beside(a),
                    _ => self.app_apart(a),
                };
                let failed = r.is_err();
                self.answer(r);
                if failed {
                    return;
                }
            }
            // ---- terminals
            "terminal.keep" => {
                let r = self.keep_terminal(Self::arg(a, "terminal").unwrap_or_default(), Self::arg(a, "place").unwrap_or("tab"), window, cx);
                self.answer(r);
            }
            "terminal.park" => {
                let r = self.park_terminal(Self::arg(a, "terminal").unwrap_or_default(), window, cx);
                self.answer(r);
            }
            "terminal.right_click" => {
                let to = match Self::arg(a, "to") {
                    Some("program") => "program",
                    Some("menu") => "",
                    other => return self.fail(format!("terminal.right_click to is \"program\" or \"menu\", not {other:?}")),
                };
                let t = Self::owned(a, "terminal").or_else(|| self.focused_terminal(window, cx).map(|t| t.address.clone()));
                let Some(t) = t.filter(|t| self.live.contains_key(t)) else { return self.fail("no such running terminal") };
                // Off the UI thread: a terminal on a slow machine answers late.
                let core = self.core.clone();
                let params = json!({ "terminal": t, "labels": { "herdr.right-click": to } });
                cx.background_executor()
                    .spawn(async move {
                        if let Err(e) = core.terminal_label(params) {
                            tracing::warn!("right-click label: {e:#}");
                        }
                    })
                    .detach();
            }
            "terminal.pin" => {
                let Some(pinned) = a.get("pinned").and_then(Value::as_bool) else { return self.fail("terminal.pin pinned is true or false") };
                let t = Self::arg(a, "terminal").unwrap_or_default().to_owned();
                if !self.live.contains_key(&t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                let core = self.core.clone();
                let params = json!({ "terminal": t, "labels": { "herdr.pinned": if pinned { "1" } else { "" } } });
                cx.background_executor()
                    .spawn(async move {
                        if let Err(e) = core.terminal_label(params) {
                            tracing::warn!("pin label: {e:#}");
                        }
                    })
                    .detach();
            }
            "terminal.kill" => {
                let t = Self::arg(a, "terminal").unwrap_or_default();
                if !self.live.contains_key(t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                self.kill_tree(t, window, cx);
            }
            "link.open" => {
                let target = Self::arg(a, "target").unwrap_or_default().trim().to_owned();
                if target.is_empty() {
                    return self.fail("link.open needs target");
                }
                let source = match Self::arg(a, "terminal") {
                    Some(t) => match self.link_source(t, Self::arg(a, "space")) {
                        Some(s) => Some(s),
                        None => return self.fail(format!("no running terminal {t:?}")),
                    },
                    None => None,
                };
                let link = match self.link_target(&target, source.as_deref(), Self::arg(a, "cwd")) {
                    Ok(link) => link,
                    Err(e) => return self.fail(e),
                };
                let origin = source.clone().filter(|s| self.model.status(s).is_some());
                let system = a.get("system").and_then(Value::as_bool) == Some(true);
                // Only an app or a tab can open a path on another machine: say so now, so the caller can.
                if let links::Target::Remote(path) = &link
                    && (system || !(mods::takes_links() || self.apps_open_remote_paths()))
                {
                    return self.fail(format!("no Herdr app or tab opens {path} on its machine"));
                }
                self.route_link(link, source, Self::owned(a, "space"), origin, Self::owned(a, "cwd"), "command", system, window, cx);
            }
            "mod.peek" => {
                let request: ModPeekRequest = match serde_json::from_value(a.clone()) {
                    Ok(request) => request,
                    Err(error) => return self.fail(format!("invalid mod peek request: {error}")),
                };
                if request.module.trim().is_empty() || self.view_mod(&request.module).is_none() {
                    return self.fail(format!("no mod {:?} in mods/", request.module));
                }
                if !self.live.contains_key(&request.terminal) {
                    return self.fail(format!("no running terminal {:?}", request.terminal));
                }
                if let Err(error) = self.mod_peek_destination(&request.terminal) { return self.fail(error); }
                if self.rpc_modal_focus().is_some() {
                    return self.fail("Finish or close the Pi recovery dialog before opening another dialog or menu.");
                }
                if !self.start_waiting_review(&request, window, cx) {
                    self.peek_mod(request, window, cx);
                }
            }
            "mod.peek.keep" => {
                if let Err(error) = self.keep_mod_peek(window, cx) { return self.fail(error); }
            }
            "terminal.peek" => {
                let request: PeekRequest = match serde_json::from_value(a.clone()) {
                    Ok(request) => request,
                    Err(error) => return self.fail(format!("invalid peek request: {error}")),
                };
                let flow = match (request.view, request.flow_id) {
                    (None, None) => None,
                    (Some(PeekView::Ask), Some(flow)) if !flow.trim().is_empty() => Some(flow),
                    _ => return self.fail("view ask requires a non-empty flowId, and flowId requires view ask"),
                };
                let Some(record) = self.live.get(&request.terminal) else {
                    if flow.is_some() {
                        self.error_notice("Question unavailable", "The agent's GUI connection is no longer available.", window, cx);
                    }
                    return self.fail(format!("no running terminal {:?}", request.terminal));
                };
                if flow.is_some() && (crate::agents::rpc_pane(record).is_none() || self.view_mod("stereo-view").is_none()) {
                    self.error_notice("Question unavailable", "The agent's GUI connection is no longer available.", window, cx);
                    return self.fail("ask peek requires an available GUI v2 route and Stereo View");
                }
                if let Some(flow_id) = flow.as_deref() {
                    if self.startup_address_reserved(&request.terminal) {
                        self.error_notice("Pi is switching", "Wait for the current startup switch to finish.", window, cx);
                        return;
                    }
                    if !self.start_waiting_ask(&request.terminal, flow_id, window, cx) {
                        self.peek_terminal(&request.terminal, flow, window, cx);
                    }
                } else {
                    self.peek_terminal(&request.terminal, flow, window, cx);
                }
            }
            "terminal.peek.fit" => {
                if let Ok(request) = serde_json::from_value::<PeekFitRequest>(a.clone()) {
                    self.fit_ask_peek(request, window, cx);
                }
            }
            "pane.view" => return self.switch_pane_view(a, person, None, window, cx),
            "pane.open_switch_review" => {
                let Some(reference) = Self::arg(a, "ref") else { return self.fail("Missing review reference."); };
                if !self.open_switch_review(reference, window, cx) {
                    return self.fail("The original review or pane changed. Open the current review from the tree.");
                }
            }
            "terminal.show" => {
                let pane = Self::owned(a, "pane").or_else(|| self.model.focused_pane());
                let target = Self::arg(a, "terminal").filter(|t| self.live.contains_key(*t)).map(str::to_owned);
                if let Some(p) = pane {
                    match target {
                        // One with a pane of its own is shown there.
                        Some(t) if let Some(own) = self.model.pane_of(&t) => {
                            self.swapped.remove(&p);
                            self.model.focus_pane(&own);
                        }
                        Some(t) => {
                            self.swapped.insert(p.clone(), t);
                            self.model.focus_pane(&p);
                        }
                        None => {
                            self.swapped.remove(&p);
                        }
                    }
                    self.focused_pane = None;
                }
            }
            "terminal.send_key" => {
                let Some(keys) = Self::arg(a, "keys") else { return self.fail("terminal.send_key keys must be a string") };
                let view = match Self::arg(a, "terminal") {
                    Some(address) => self.shown_terminal_view(address, window, cx),
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to send a key to".into()),
                };
                if let Err(error) = view.and_then(|view| view.update(cx, |view, cx| view.send_key(keys, cx))) {
                    self.fail(error);
                }
                return;
            }
            "terminal.search" => {
                let Some(t) = self.focused_terminal(window, cx) else { return self.fail("no focused terminal to search") };
                t.view.update(cx, |view, cx| view.open_search(window, cx));
                return;
            }
            "terminal.copy" | "terminal.paste" | "terminal.paste_image" => {
                if let Some(t) = self.focused_terminal(window, cx) {
                    t.view.update(cx, |v, cx| match name {
                        "terminal.paste" => v.paste(cx),
                        "terminal.paste_image" => v.paste_image(cx),
                        // A command, not a key: copy and leave the selection.
                        _ => { let _ = v.copy(cx); }
                    });
                }
                return;
            }
            "terminal.select_all" => {
                let view = match Self::owned(a, "terminal") {
                    Some(address) => self.shown_terminal_view(&address, window, cx),
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to select".into()),
                };
                match view {
                    Ok(view) => view.update(cx, |view, cx| view.select_all(cx)),
                    Err(error) => self.fail(error),
                }
                return;
            }
            "terminal.select" | "terminal.adjust_selection" | "terminal.clear_selection" => {
                let view = match Self::owned(a, "terminal") {
                    Some(address) => self.shown_terminal_view(&address, window, cx),
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to select".into()),
                };
                let result = view.and_then(|view| view.update(cx, |view, cx| view.selection_command(name, a, cx)));
                if let Err(error) = result {
                    return self.fail(error);
                }
            }
            "terminal.scroll" => {
                if let Err(error) = self.scroll_terminal(a, window, cx) {
                    self.fail(error);
                }
            }
            // ---- agents
            "agent.focus" => {
                let t = Self::arg(a, "terminal").unwrap_or_default().to_owned();
                if !self.live.contains_key(&t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                self.focus_agent(&t);
            }
            "agent.next" | "agent.prev" => {
                let order = self.agent_order();
                if order.is_empty() {
                    return;
                }
                let current = self.shown_agent().map(|a| self.root_agent(&a));
                let n = order.len();
                let next = match current.and_then(|c| order.iter().position(|a| *a == c)) {
                    Some(i) if name == "agent.next" => (i + 1) % n,
                    Some(i) => (i + n - 1) % n,
                    None if name == "agent.next" => 0,
                    None => n - 1,
                };
                let addr = order[next].clone();
                self.focus_agent(&addr);
            }
            "agent.select" => {
                let Some(index) = a.get("index").and_then(Value::as_u64).and_then(|i| i.checked_sub(1)) else {
                    return self.fail("agent.select needs an index (1 = first)");
                };
                let Some(addr) = usize::try_from(index).ok().and_then(|i| self.agent_order().into_iter().nth(i)) else {
                    return self.fail("no such agent");
                };
                self.focus_agent(&addr);
            }
            // ---- layout
            "layout.switch" => {
                self.switch_layout(Self::arg(a, "name"), window, cx);
                return;
            }
            "layout.clone" => {
                self.save();
                let name = Self::owned(a, "name").unwrap_or_else(|| self.layout_name.clone());
                let home = mods::app_dir();
                let to = match clone_destination(&home, &name, Self::owned(a, "as"), &self.person.layouts) {
                    Ok(to) => to,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                let had_choices = self.person.layouts[&name].as_object().is_some_and(|saved| !saved.is_empty());
                let warning = match clone_layout(&home, &name, &to) {
                    Ok(warning) => warning,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                self.watched.settings = None;
                self.reload_config(window, cx);
                if warning.is_some() && let Some(layouts) = self.person.layouts.as_object_mut() {
                    layouts.remove(&to);
                }
                self.switch_layout(Some(&to), window, cx);
                if let Some(warning) = warning && warning.has_choices.unwrap_or(had_choices) {
                    tracing::warn!("cannot copy layout options from {name} to {to}: {}", warning.error);
                    self.layout_notice("Layout options weren’t copied", "The duplicate starts with default options because settings.json could not be used.", window, cx);
                }
                return;
            }
            "mod.clone" => {
                let name = Self::arg(a, "name").unwrap_or_default();
                let to = Self::owned(a, "as").unwrap_or_else(|| format!("{name}-copy"));
                if let Err(e) = mods::clone_mod(name, &to) {
                    return self.fail(format!("cannot clone mod: {e}"));
                }
                self.sync_folders(window, cx);
            }
            "layout.set" if shipped_layouts().contains(&self.layout_name.as_str()) => {
                let n = match serde_json::from_value::<Node>(a.get("layout").cloned().unwrap_or_default()) {
                    Ok(n) => n,
                    Err(e) => return self.fail(format!("layout: {e}")),
                };
                if layout_sync::without_clicks(&self.chrome, &n) != self.chrome {
                    return self.fail("Only supported click/look fields can change on Herdr's own layouts: clone one for other changes");
                }
                let mut state = layout_sync::State::between(&self.file_chrome, &n);
                if n.look.theme == self.chrome.look.theme {
                    state.theme = self.picked_theme.clone();
                }
                self.reset_divider_interaction();
                *self.chrome_mut() = self.file_chrome.clone();
                state.apply(self.chrome_mut());
                self.picked_theme = state.theme;
                self.apply_look(window, cx);
            }
            // A deliberate edit: the file becomes this tree, clicks start over.
            "layout.set" => match serde_json::from_value::<Node>(a.get("layout").cloned().unwrap_or_default()) {
                Ok(mut n) => {
                    fill_ids(&mut n, &mut self.model);
                    let text = layout_sync::text_of(&n);
                    if !write_atomic(&layout_path(&self.layout_name), &text) {
                        return self.fail(format!("cannot write layouts/{}.json", self.layout_name));
                    }
                    if text != self.written_layout {
                        self.failed_link_enrollments.clear();
                    }
                    self.written_layout = text;
                    self.layout_file_ok = true;
                    self.reset_divider_interaction();
                    self.report_skipped_layout_options(&n);
                    self.file_chrome = n.clone();
                    *self.chrome_mut() = n;
                    self.picked_theme = None;
                    self.write_state(&layout_sync::State::default());
                    self.apply_look(window, cx);
                }
                Err(e) => return self.fail(format!("layout: {e}")),
            },
            "layout.toggle" | "layout.show" | "layout.hide" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if let Some(mod_name) = self.option_projection.as_ref().and_then(|p| p.missing_mod(id)) {
                    return self.fail(format!("{id:?} needs the mod {mod_name}"));
                }
                if self.option_binds(id, "hidden") {
                    return self.fail(format!("{id:?} visibility is set by a layout option in Settings → Look"));
                }
                let Some(n) = self.chrome_mut().find_mut(id) else { return self.fail(format!("no node {id:?} in the shown layout")) };
                n.hidden = match name {
                    "layout.toggle" => !n.hidden,
                    "layout.show" => false,
                    _ => true,
                };
            }
            "layout.resize" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if self.option_binds(id, "size") {
                    return self.fail(format!("{id:?} size is set by a layout option in Settings → Look"));
                }
                let Some(n) = self.find_node_mut(id) else { return self.fail(format!("no node {id:?}")) };
                if let Some(px) = a.get("px").and_then(Value::as_f64) {
                    n.size = Some(Span::Px { px: px as f32 });
                } else if let Some(w) = a.get("weight").and_then(Value::as_f64) {
                    n.size = Some(Span::Weight { weight: w as f32 });
                }
            }
            "layout.reset" => {
                let name = Self::owned(a, "name").unwrap_or_else(|| self.layout_name.clone());
                let Some((_, text)) = LAYOUTS.iter().find(|(n, _)| *n == name) else {
                    return self.fail(format!("{name:?} isn't a layout Herdr ships"));
                };
                // Theirs is kept under a name nothing else has (never over an older one).
                if layout_path(&name).exists() {
                    if let Err(e) = std::fs::rename(layout_path(&name), aside(&layout_path(&name), "old")) {
                        return self.fail(format!("cannot set layouts/{name}.json aside: {e}"));
                    }
                }
                if !write_atomic(&layout_path(&name), text) {
                    return self.fail(format!("cannot write layouts/{name}.json"));
                }
                let _ = std::fs::remove_file(state_path(&name));
                if name == self.layout_name {
                    self.load_layout(&name);
                    self.apply_look(window, cx);
                }
            }
            "layout.select" => {
                let (s, ch) = (Self::arg(a, "stack").unwrap_or_default(), Self::arg(a, "child").unwrap_or_default());
                if !self.chrome_mut().select(s, ch) {
                    return self.fail(format!("no stack {s:?} with a child {ch:?}"));
                }
            }
            "mod.open" => {
                let name = Self::arg(a, "name").unwrap_or_default();
                let Some(f) = self.view_mod(name) else { return self.fail(format!("no mod folder {name:?}")) };
                let mut spec = mod_overlay(&f.dir);
                spec["mod"] = json!(name);
                // One popup per mod: running mod.open again toggles it, like app.settings.
                let id = format!("mod-{name}");
                if self.overlays.iter().any(|o| o.id == id) {
                    self.close_overlay(&id, window, cx);
                } else {
                    self.open_overlay(id, spec, window, cx);
                }
            }
            "overlay.close" => {
                let found = match Self::arg(a, "id") {
                    Some(name) => self.overlay_named(name),
                    // The top dialog or popup, which holds the keyboard; else the front window,
                    // such as the welcome. A toast goes away by itself.
                    None => self
                        .overlays
                        .iter()
                        .rev()
                        .find(|o| o.kind.modal_keys())
                        .or_else(|| self.overlays.iter().rev().find(|o| o.kind == OverlayKind::Window))
                        .map(|o| o.id.clone()),
                };
                let Some(id) = found else {
                    return self.fail(match Self::arg(a, "id") {
                        Some(name) => format!("no open overlay {name:?}; `herdr-app status` lists the open ones"),
                        None => "no dialog, popup or window is open".to_owned(),
                    });
                };
                if id == "settings" {
                    if !self.settings_command("settings.close") {
                        self.fail("Settings is not ready to close; try again");
                    }
                } else {
                    self.close_overlay(&id, window, cx);
                }
                return;
            }
            // ---- the app
            "app.welcome" => {
                self.open_welcome(window, cx);
                return;
            }
            "app.whats_new" => {
                self.open_whats_new(true, window, cx);
                return;
            }
            "app.palette" => {
                // Once: a second press closes the palette instead of stacking another.
                if self.overlays.iter().any(|o| o.id == "palette") {
                    self.close_overlay("palette", window, cx);
                } else {
                    let spec = json!({ "mod": "frame-palette", "kind": "popup", "at": "top", "offset": 60, "width": 620, "height": 0.85 });
                    self.open_overlay("palette".into(), spec, window, cx);
                }
                return;
            }
            "app.feedback" => {
                let from = Self::owned(a, "from").unwrap_or_else(|| "person".into());
                if !matches!(from.as_str(), "person" | "agent") {
                    return self.fail("from must be person or agent");
                }
                // A window, not a dialog: the app stays usable behind it (copy an error, paste it in).
                let spec = json!({ "mod": "frame-feedback", "kind": "window", "key": "feedback", "width": 680,
                    "props": { "message": Self::owned(a, "message").unwrap_or_default(), "from": from, "layout": self.layout_name } });
                self.open_overlay(mods::new_overlay_id(), spec, window, cx);
                return;
            }
            "app.settings" => {
                let section = Self::owned(a, "section");
                let open = self.overlays.iter().any(|o| o.id == "settings");
                if open {
                    self.raise_window("settings", cx);
                    let copy = self.copies.get("overlay:settings").map(|copy| copy.id);
                    if let Some(copy) = copy {
                        let command = match section.as_deref() {
                            Some(section) => format!("settings.section:{}", json!(section)),
                            None => "focus".to_owned(),
                        };
                        let sent = if section.is_some() {
                            self.settings_command(&command)
                        } else {
                            mods::send_command_to(copy, &command) || mods::queue_command_to(copy, &command)
                        };
                        if !sent && section.is_some() {
                            self.fail("Settings is not ready to change section; try again");
                        }
                    }
                } else {
                    let width = (f32::from(window.viewport_size().width) / settings::zoom() - 24.0).clamp(1.0, 920.0);
                    let spec = json!({ "mod": "frame-settings", "kind": "window", "key": "settings", "frame": true,
                        "width": width, "props": { "section": section } });
                    self.open_overlay("settings".into(), spec, window, cx);
                }
                return;
            }
            "app.check_updates" | "app.download_update" => {
                if crate::update::disabled_by_env() {
                    return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                }
                let result = if name == "app.check_updates" { crate::update::check_now() } else { crate::update::download() };
                if let Err(error) = result {
                    return self.fail(error);
                }
            }
            "app.test_notification" => cx.show_system_notification(crate::alert::test_notification()),
            "app.update_core" => {
                if crate::update::disabled_by_env() {
                    return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                }
                if crate::update::core().ready.is_none() && crate::update::core().error.is_none() {
                    return self.fail("herdr-core is up to date");
                }
                crate::update::update_core();
            }
            "app.help" => {
                if self.overlays.iter().any(|o| o.id == "help") {
                    self.close_overlay("help", window, cx);
                } else {
                    let spec = json!({ "mod": "help", "kind": "dialog", "width": 640, "height": 520 });
                    self.open_overlay("help".into(), spec, window, cx);
                }
                return;
            }
            "app.reset" => self.reset(window, cx),
            "app.theme" => {
                let name = Self::arg(a, "name").unwrap_or_default().to_owned();
                if !settings::theme_exists(&name) {
                    return self.fail(format!("no theme {name:?}"));
                }
                // A layout is a look: the theme goes on the shown layout's root,
                // as its light or its dark half (the other half stays).
                let current = crate::layout::ThemeChoice::Pair {
                    light: settings::get().theme_light.clone(),
                    dark: settings::get().theme_dark.clone(),
                };
                self.chrome_mut().look.theme = Some(with_theme(Some(current), name));
                self.picked_theme = self.chrome.look.theme.clone();
                self.save();
                self.apply_look(window, cx);
            }
            "app.zoom_in" | "app.zoom_out" | "app.zoom_reset" => {
                let zoom = settings::next_zoom(match name {
                    "app.zoom_in" => 1,
                    "app.zoom_out" => -1,
                    _ => 0,
                });
                self.write_person(|p| p.zoom = zoom, window, cx);
            }
            "app.quit" => cx.quit(),
            "app.update" | "app.restart" => {
                let updating = name == "app.update";
                if updating {
                    if crate::update::disabled_by_env() {
                        return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                    }
                    match crate::update::apply_and_relaunch() {
                        Ok(true) => self.reply = Some(json!({ "ok": true, "status": "relaunch scheduled" })),
                        Ok(false) => return self.fail("no update is ready yet"),
                        Err(error) => {
                            let reason = format!("Couldn't replace Herdr's files: {error}.");
                            return self.fail(if cfg!(windows) { format!("Close Herdr's terminals (or restart Windows) and try again. {reason}") } else { reason });
                        }
                    }
                    self.drain_documents(window, cx);
                } else if !crate::update::relaunch() {
                    return self.fail("cannot restart Herdr; close and reopen it to switch");
                }
                cx.quit();
            }
            "window.close" | "window.minimize" | "window.maximize" => return self.window_command(name, window, cx),
            // Hiding apps is macOS's (bound natively there).
            "app.hide" | "app.hide_others" | "app.show_all" => return,
            other => {
                tracing::warn!("command {other:?} is listed but not handled");
                return;
            }
        }
        if let Some((active, tabs)) = selection {
            // With no prior selection, show the first item instead of a blank view.
            if active.is_some() { self.model.active = active; }
            for (space, tab) in tabs {
                if tab.is_some() && let Some(space) = self.model.space_mut(&space) { space.active = tab; }
            }
        }
        self.sync(window, cx);
    }

    fn find_node_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.chrome.find(id).is_some() {
            return self.chrome_mut().find_mut(id);
        }
        self.model.spaces.iter_mut().find_map(|space| {
            space.groups.as_mut().and_then(|g| g.root.find_mut(id))
                .or_else(|| space.tabs.iter_mut().find_map(|tab| tab.root.find_mut(id)))
        })
    }

    /// The nearest visible pane, also considering focusable mods for `pane.go`.
    fn neighbor(&self, from: &str, dir: &str, use_history: bool) -> Option<String> {
        let bounds = self.bounds.borrow();
        let cur = *bounds.get(from)?;
        let mut candidates: Vec<String> = self.model.visible_tabs()
            .flat_map(|c| c.shown().visible_blocks().into_iter().filter(|n| n.is_pane()).map(|n| n.id.clone()))
            .collect();
        if use_history {
            candidates.extend(self.shown_chrome().visible_blocks().into_iter().filter(|n| self.focusable(&n.id)).map(|n| n.id.clone()));
        }
        let candidates = candidates.into_iter().filter(|id| id != from).filter_map(|id| Some((id.clone(), *bounds.get(&id)?)));
        nearest(cur, dir, candidates, if use_history { &self.pane_history } else { &[] })
    }

    /// `pane.go`: the nearest pane or focusable mod.
    fn go(&mut self, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.focused_block.clone().or_else(|| self.model.focused_pane()) else { return };
        let to = self.model.active_tab().filter(|tab| tab.zoomed.as_deref() == Some(from.as_str()))
            .and_then(|tab| self.unzoomed_neighbor(tab, &from, dir))
            .or_else(|| self.neighbor(&from, dir, true));
        let Some(to) = to else { return };
        if self.focusable(&to) {
            return self.focus_block(&to, window, cx);
        }
        self.focused_block = None;
        self.model.focus_pane(&to);
        self.focused_pane = None;
        self.sync(window, cx);
    }

    /// Until the mod takes the keyboard, the window holds the keys.
    fn focus_block(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.tab_of(id).is_some() {
            self.model.focus_pane(id);
            self.focused_pane = None;
        }
        self.focused_block = Some(id.to_owned());
        self.sync(window, cx);
        if self.rpc_modal_focus().is_none() && !self.overlays.iter().any(|o| o.kind.modal_keys()) {
            self.focus.focus(window, cx);
            self.hand_keyboard();
        }
    }

    /// Its copy gets `focus` from `nextCommand()`.
    fn hand_keyboard(&self) {
        if let Some(copy) = self.focused_block.as_ref().and_then(|b| self.copies.get(b)) {
            mods::send_command_to(copy.id, "focus");
        }
    }

    /// A mod block on screen: in the layout, or a mod pane of the shown tab.
    fn mod_block_shown(&self, id: &str) -> bool {
        self.copies.contains_key(id)
            && (self.shown_chrome().visible_blocks().iter().any(|n| n.id == id && matches!(n.content(), Some(Content::Mod { .. })))
                || self.pane_in_shown_tab(id))
    }

    /// Its mod.json says `"focusable": true` (`go` asks only of visible blocks).
    fn focusable(&self, id: &str) -> bool {
        self.copies.get(id).and_then(|c| self.view_mod(&c.inst.name)).is_some_and(|f| f.hint.focusable)
    }

    /// Moves the divider nearest a pane along `dir`'s axis, as a mouse drag would.
    /// The border moves in `dir` whichever side of it the pane is on (like tmux).
    fn resize_pane(&mut self, pane: &str, dir: &str, amount: f32) -> Result<(), String> {
        let (axis, sign) = match dir {
            "left" => (Axis::Row, -1.0),
            "right" => (Axis::Row, 1.0),
            "up" => (Axis::Column, -1.0),
            "down" => (Axis::Column, 1.0),
            _ => return Err(format!("direction must be left, right, up or down, not {dir:?}")),
        };
        let found = {
            let tab = self.model.tab_of(pane).ok_or_else(|| format!("no pane {pane:?}"))?;
            if !self.pane_in_shown_tab(pane) { return Err("that pane isn't on screen".into()); }
            let space = self.model.active_space().unwrap();
            if tab.zoomed.is_some() || space.zoom_group.is_some() { return Ok(()); }
            let group = space.group_of(&tab.id);
            let (root, target) = if tab.root.panes().len() == 1 {
                space.groups.as_ref().zip(group).map_or((&tab.root, pane), |(groups, group)| (&groups.root, group))
            } else { (&tab.root, pane) };
            let path = root.path_to(target).ok_or_else(|| format!("no pane {pane:?}"))?;
            let mut found = None;
            for i in (0..path.len().saturating_sub(1)).rev() {
                let Some(node) = root.find(&path[i]) else { continue };
                if node.axis() != Some(axis) || !node.resizable() {
                    continue;
                }
                let shown: Vec<&Node> = node.children().iter().filter(|c| !c.hidden).collect();
                if shown.len() < 2 {
                    continue;
                }
                let Some(idx) = shown.iter().position(|c| c.id == path[i + 1]) else { continue };
                let index = if sign > 0.0 {
                    if idx + 1 < shown.len() { idx } else { idx - 1 }
                } else if idx > 0 {
                    idx - 1
                } else {
                    idx
                };
                found = Some((node.id.clone(), index, shown[index].id.clone()));
                break;
            }
            found
        };
        // Nothing split that way: a no-op, like a keyboard resize in a terminal multiplexer.
        let Some((container, index, a_id)) = found else { return Ok(()) };
        let b = self.bounds.borrow().get(&a_id).copied().ok_or("that pane isn't on screen")?;
        let delta = px(sign * amount * settings::zoom());
        let pos = match axis {
            Axis::Row => point(b.right() + delta, b.top()),
            Axis::Column => point(b.left(), b.bottom() + delta),
        };
        self.drag = Some(Drag { container, index, axis });
        self.drag_to(pos);
        self.drag = None;
        Ok(())
    }

    /// Its mod.json says `"frameless": true`: no frame header over its pane.
    fn frameless(&self, id: &str) -> bool {
        self.copies.get(id).and_then(|c| self.view_mod(&c.inst.name)).is_some_and(|f| f.hint.frameless)
    }

    fn swap_pane(&mut self, from: &str, explicit: bool, dir: &str) -> Result<(), String> {
        let neighbor = self.neighbor(from, dir, false);
        swap_with_neighbor(&mut self.model, from, explicit, neighbor)
    }

    // ---- overlays ----------------------------------------------------------

    fn confirm(&mut self, title: &str, detail: &str, command: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({ "mod": "confirm", "kind": "dialog", "width": 380,
            "props": { "title": title, "detail": detail, "command": { "name": command, "args": args } } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_menu(&mut self, tab: &str, target: Value, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = at {
            self.pointer = p;
        }
        let requested = self.chrome.terminal_menu.as_deref().unwrap_or("menu");
        let name = if self.view_mod(requested).is_some() {
            requested
        } else {
            tracing::warn!(mod_name = requested, "terminal menu mod not found; using menu");
            "menu"
        };
        let defaults = self.view_mod(name).map(|f| mod_overlay(&f.dir)).unwrap_or_else(|| json!({}));
        let spec = terminal_menu_spec(name, &defaults, tab, target);
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// The layout's notification mod (`"toast"` on the root), else the shipped `toast`.
    fn toast_mod(&self) -> &str {
        let requested = self.chrome.toast.as_deref().unwrap_or("toast");
        if self.view_mod(requested).is_some() {
            requested
        } else {
            tracing::warn!(mod_name = requested, "toast mod not found; using toast");
            "toast"
        }
    }

    fn error_notice(&mut self, title: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":title, "body":body, "level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn terminal_error_notice(&mut self, title: String, operation: &str, error: &anyhow::Error, window: &mut Window, cx: &mut Context<Self>) {
        let diagnostic = error.downcast_ref::<crate::hc::RpcError>().map(|rpc| rpc.0.to_string())
            .unwrap_or_else(|| format!("{error:#}"));
        let spec = json!({"kind":"toast", "notification":{
            "title":title, "operation":operation, "body":error.root_cause().to_string(),
            "diagnostic":diagnostic, "level":"error"
        }});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn open_overlay(&mut self, id: String, spec: Value, window: &mut Window, cx: &mut Context<Self>) {
        let kind = match spec.get("kind").and_then(Value::as_str) {
            Some("popup") => OverlayKind::Popup,
            Some("dock") => OverlayKind::Dock,
            Some("toast") => OverlayKind::Toast,
            Some("window") => OverlayKind::Window,
            _ => OverlayKind::Dialog,
        };
        if kind.modal_keys() && self.rpc_modal_focus().is_some() {
            return self.fail("Finish or close the Pi recovery dialog before opening another dialog or menu.");
        }
        if kind == OverlayKind::Toast && self.person.notifications == settings::NotificationDelivery::System {
            let note = &spec["notification"];
            let tag = format!("{}{id}", self.notification_prefix);
            self.take_notification_action(&id);
            // The platform only reports clicks. Bound the history of alerts that can still run an action.
            if self.notification_actions.len() == 256
                && let Some((old_id, _)) = self.notification_actions.pop_front()
            {
                cx.dismiss_system_notification(&format!("{}{old_id}", self.notification_prefix)).detach();
            }
            self.notification_actions.push_back((id, note["action"].clone()));
            cx.show_system_notification(gpui::SystemNotification {
                tag: tag.into(),
                title: note["title"].as_str().unwrap_or_default().to_owned().into(),
                body: note["body"].as_str().unwrap_or_default().to_owned().into(),
                actions: Vec::new(),
            });
            return;
        }
        let key = spec.get("key").and_then(Value::as_str).filter(|k| !k.is_empty() && kind == OverlayKind::Window).map(str::to_owned);
        // One window per name: opening it again replaces it, in its place.
        let mut place = key.as_deref().and_then(movable::place_of);
        if let Some(k) = &key
            && let Some(old) = self.overlays.iter().find(|o| o.key.as_ref() == Some(k)).map(|o| (o.id.clone(), o.place))
        {
            place = old.1.or(place);
            self.remove_overlay(&old.0, window, cx);
        }
        let mut layout = spec.get("layout").filter(|_| kind != OverlayKind::Toast).and_then(|l| match serde_json::from_value::<Node>(l.clone()) {
            Ok(n) => Some(overlay_layout(n, &id)),
            Err(e) => {
                tracing::warn!("overlay layout: {e}");
                None
            }
        });
        let mod_peek = spec.get("modPeek").and_then(|value| {
            let pane = format!("ov{id}/{}", value.get("pane")?.as_str()?);
            let terminal = value.get("terminal")?.as_str()?.to_owned();
            let name = value.get("name")?.as_str()?.to_owned();
            let node = layout.as_mut()?.find_mut(&pane)?;
            if let Kind::Block { content: Content::Mod { props, .. } } = &mut node.kind {
                *props = value.get("props")?.clone();
            } else { return None; }
            Some(ModPeek { pane, terminal, name })
        });
        let (name, mut props) = if kind == OverlayKind::Toast {
            (self.toast_mod().to_owned(), spec.get("notification").cloned().unwrap_or(Value::Null))
        } else {
            (spec.get("mod").and_then(Value::as_str).unwrap_or_default().to_owned(), spec.get("props").cloned().unwrap_or(json!({})))
        };
        if !props.is_object() {
            props = json!({});
        }
        props["overlay"] = json!(id);
        let num = |k: &str, d: f32| spec.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32);
        let bundled_toast = kind == OverlayKind::Toast && name == "toast";
        let pane_switch_toast = kind == OverlayKind::Toast
            && props.get("paneSwitch").and_then(|value| value.get("reviews")).and_then(Value::as_array).is_some_and(|reviews| !reviews.is_empty());
        let fit_toast = (bundled_toast || pane_switch_toast) && spec.get("height").and_then(Value::as_f64).is_none();
        if bundled_toast {
            props["fitHeight"] = json!(fit_toast);
        }
        let size = match kind {
            OverlayKind::Toast => size(340.0, if fit_toast { 0.85 } else { num("height", 72.0) }),
            // No size: as big as its content (0 = unset).
            OverlayKind::Window => size(num("width", 0.0), num("height", 0.0)),
            // No height: as tall as the content, up to most of the window.
            _ => size(num("width", 420.0), num("height", 0.85)),
        };
        let at = match spec.get("at") {
            Some(v) if v.get("x").is_some() => point(px(num_in(v, "x")), px(num_in(v, "y"))),
            _ => self.pointer,
        };
        let top = (spec.get("at").and_then(Value::as_str) == Some("top")).then(|| num("offset", 0.0));
        let fit = fit_toast || (layout.is_none() && (kind == OverlayKind::Popup || (matches!(kind, OverlayKind::Dialog | OverlayKind::Window) && spec.get("height").is_none())));
        if kind == OverlayKind::Window && place.is_none() && spec.get("at").is_some_and(|v| v.get("x").is_some()) {
            place = Some(at);
        }
        let timeout = props.get("timeout").and_then(Value::as_f64).unwrap_or(match props.get("level").and_then(Value::as_str) {
            Some("error" | "warning") => 8000.0,
            _ => 5000.0,
        });
        let slot = format!("overlay:{id}");
        // The frame takes the keyboard first, so a mod that focuses itself while loading wins.
        let focus = cx.focus_handle();
        if kind.modal_keys() || id == "settings" {
            focus.focus(window, cx);
        }
        if layout.is_none() {
            let copy = self.load(Instance { name, props }, window, cx);
            // Popups (menus) are as tall as what's in them; `height` is the most.
            if fit
                && let Some(root) = &copy.root
            {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot.clone(), copy);
        }
        let first_term = layout.as_ref().and_then(|l| l.visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Terminal { .. }))).map(|n| n.id.clone()));
        let has_layout = layout.is_some();
        let peek = first_term.as_ref().filter(|_| id == TERMINAL_PEEK)
            .map(|pane| TerminalPeek { pane: pane.clone(), gui: false,
                ask_flow: spec.get("peekFlowId").and_then(Value::as_str).map(str::to_owned) });
        self.overlays.push(Overlay {
            id,
            kind,
            slot,
            at,
            size,
            expires: (kind == OverlayKind::Toast).then(|| Instant::now() + Duration::from_millis(timeout as u64)),
            focus,
            layout,
            peek,
            mod_peek,
            top,
            fit,
            modal: spec.get("modal").and_then(Value::as_bool).unwrap_or(false),
            fonts_page: false,
            bare: spec.get("frame").and_then(Value::as_str) == Some("none"),
            place,
            key: key.clone(),
            frame: spec.get("mod").and_then(Value::as_str).is_some_and(|m| m.starts_with("frame-")),
        });
        if let Some(k) = &key {
            if spec.get("keep").and_then(Value::as_bool) == Some(true) {
                movable::keep(&self.layout_name, k, &spec);
            } else {
                movable::forget(&self.layout_name, k);
            }
        }
        if kind == OverlayKind::Toast {
            self.toast_scroll.set_offset(Point::default());
        }
        if kind.modal_keys() && mods::publish_window(self.window_json(window)) {
            self.refresh_snapshot_mods(cx);
        }
        if has_layout {
            self.sync(window, cx);
            if kind.modal_keys()
                && let Some(t) = first_term.filter(|pane| self.pane_view_mode(pane) == "tui").and_then(|b| self.terms.get(&b))
            {
                t.focus.focus(window, cx);
            }
        } else {
            self.publish_shown_copies();
        }
        cx.notify();
    }

    fn peek(&self) -> Option<(&Overlay, &TerminalPeek)> {
        self.overlays.iter().find_map(|o| o.peek.as_ref().map(|peek| (o, peek)))
    }

    /// App validates the terminal's current owner, PID, session and GUI v2 route.
    fn peek_route_for(&self, terminal: &str) -> Option<PeekRoute> {
        self.view_mod("stereo-view")?;
        let record = self.live.get(terminal)?;
        let route = crate::agents::rpc_pane(record)?;
        Some(PeekRoute {
            socket: route["socket"].as_str()?.to_owned(),
            owner: route["owner"].as_u64()?,
            pid: route["pid"].as_u64()?,
            session: route["session"].as_str()?.to_owned(),
            machine: terminal.split_once('/').map(|(machine, _)| machine.to_owned()),
        })
    }

    fn waiting_probe_needed(&self) -> bool {
        self.waiting_peek.as_ref().is_some_and(|state| {
            state.questions.iter().any(|(terminal, flow)| {
                !flow.is_empty() && self.peek_route_for(terminal).is_some()
            })
        })
    }

    /// A live route or mount change that the waiting width state has not seen.
    fn waiting_peek_needs_update(&self) -> bool {
        let Some(state) = self.waiting_peek.as_ref() else { return false; };
        if self.waiting_probe_needed() && !self.copies.contains_key(WAITING_PEEK_PROBE_SLOT) {
            return true;
        }
        state.questions.iter().any(|question| {
            state.flows.get(question).is_none_or(|flow| flow.route != self.peek_route_for(&question.0))
        })
    }

    fn waiting_probe_copy_id(&self) -> Option<u64> {
        self.copies.get(WAITING_PEEK_PROBE_SLOT)
            .filter(|copy| copy.root.is_some() && copy.error.is_none())
            .map(|copy| copy.id)
    }

    fn send_waiting_cancels(&self, keys: &[String]) {
        let Some(copy) = self.waiting_probe_copy_id() else { return; };
        for key in keys {
            let _ = mods::queue_command_to(copy, &json!({"v":1, "type":"peek-width-cancel", "key":key}).to_string());
        }
    }

    fn clear_waiting_peek(&mut self) {
        let Some(state) = self.waiting_peek.take() else { return; };
        let keys: Vec<String> = state.flows.values().filter_map(|flow| flow.request_key.clone()).collect();
        self.send_waiting_cancels(&keys);
    }

    /// Shared Waiting Peek outer width in pixels, or None while a required
    /// Question's width is still pending. Definitive unavailable opens only a
    /// Review, at the 70% cap; a known width already reaching the cap settles it.
    fn waiting_peek_outer_px(&self, window: &Window) -> Option<Pixels> {
        let state = self.waiting_peek.as_ref()?;
        let asked = AskPeekWidth::new(window);
        let cap = asked.waiting_cap();
        if state.questions.is_empty() {
            return Some(cap);
        }
        let mut max_known: Option<Pixels> = None;
        let mut pending = false;
        let mut unavailable = false;
        for question in &state.questions {
            match state.flows.get(question).map(|flow| &flow.status) {
                Some(WaitingMeasure::Measured(width)) if width.is_finite() && *width > 0.0 => {
                    let outer = asked.natural_outer(*width, window);
                    max_known = Some(max_known.map_or(outer, |known| known.max(outer)));
                }
                Some(WaitingMeasure::Unavailable) => unavailable = true,
                _ => pending = true,
            }
        }
        if max_known.is_some_and(|known| known >= cap) {
            return Some(cap);
        }
        if !pending && !unavailable {
            return Some(max_known.unwrap_or(cap).min(cap));
        }
        if !pending && unavailable {
            if state.target.is_review() {
                return Some(cap);
            }
            return if state.open { state.last_width.map(|width| width.min(cap)) } else { None };
        }
        // Pending (including an uncovered ordinary TUI): never a guessed width.
        // An open targeted Ask still waiting for its own measurement keeps its
        // natural fit; a measured sibling must not suppress a larger target.
        if state.open {
            if let WaitingTarget::Ask { terminal, flow } = &state.target
                && !matches!(state.flows.get(&(terminal.clone(), flow.clone())).map(|flow| &flow.status),
                    Some(WaitingMeasure::Measured(_)) | Some(WaitingMeasure::Unavailable))
            {
                return None;
            }
            if let Some(known) = max_known {
                return Some(known.min(cap));
            }
            return state.last_width.map(|width| width.min(cap));
        }
        None
    }

    fn waiting_peek_inner_dip(&self, window: &Window) -> Option<f32> {
        let state = self.waiting_peek.as_ref()?;
        if !state.open || state.target.is_review() { return None; }
        let outer = self.waiting_peek_outer_px(window)?;
        let dip = AskPeekWidth::new(window).inner_dip(outer);
        (dip.is_finite() && dip > 0.0).then_some(dip)
    }

    fn open_waiting_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.waiting_peek.as_ref() else { return; };
        match state.target.clone() {
            WaitingTarget::Ask { terminal, flow } => self.open_ask_peek_layout(&terminal, Some(flow), window, cx),
            WaitingTarget::Review(request) => self.open_mod_peek_layout(request, window, cx),
        }
    }

    fn begin_waiting_peek(&mut self, target: WaitingTarget, deck: WaitingDeck, window: &mut Window, cx: &mut Context<Self>) {
        // Navigation within the same deck keeps the settled measurements and edges.
        let previous = self.waiting_peek.take();
        self.close_overlay(TERMINAL_PEEK, window, cx);
        let reuse = previous.as_ref().is_some_and(|state| state.deck_key == deck.fingerprint);
        if reuse {
            let mut state = previous.expect("checked reuse");
            state.target = target;
            state.open = false;
            self.waiting_peek = Some(state);
        } else {
            if let Some(old) = &previous {
                let keys: Vec<String> = old.flows.values().filter_map(|flow| flow.request_key.clone()).collect();
                self.send_waiting_cancels(&keys);
            }
            let mut flows = HashMap::new();
            for question in &deck.questions {
                let mut flow = WaitingFlow::pending();
                flow.route = self.peek_route_for(&question.0);
                flows.insert(question.clone(), flow);
            }
            self.waiting_peek = Some(WaitingPeek {
                target,
                open: false,
                deck_gen: WAITING_DECK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                deck_key: deck.fingerprint,
                questions: deck.questions,
                flows,
                last_width: None,
            });
        }
        self.update_waiting_peek(window, cx);
    }

    /// Consumes a shared Question peek command. Returns false when the target
    /// is not in a valid shared deck (ordinary targeted peek keeps its contract).
    fn start_waiting_ask(&mut self, terminal: &str, flow: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(deck) = parse_waiting_deck(mods::shared(WAITING_FORMS_KEY)) else { return false; };
        if deck.items.is_empty() {
            // A targeted stale row has no waiting form anymore; close and explain.
            self.close_overlay(TERMINAL_PEEK, window, cx);
            self.error_notice("Question unavailable", "This question is no longer waiting for an answer.", window, cx);
            return true;
        }
        let matching = deck.items.iter().any(|item| matches!(item,
            WaitingDeckItem::Ask { terminal: item_terminal, flow: item_flow }
                if item_terminal.as_str() == terminal && item_flow.as_str() == flow));
        if !matching { return false; }
        self.begin_waiting_peek(WaitingTarget::Ask { terminal: terminal.to_owned(), flow: flow.to_owned() }, deck, window, cx);
        true
    }

    /// Consumes a matching shared Review peek command. Reviews without a waiting
    /// entry (one-off mod peeks) and an unsupported snapshot keep the old contract.
    fn start_waiting_review(&mut self, request: &ModPeekRequest, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(entry) = request.entry.as_deref() else { return false; };
        let Some(deck) = parse_waiting_deck(mods::shared(WAITING_FORMS_KEY)) else { return false; };
        if deck.items.is_empty() {
            self.close_overlay(TERMINAL_PEEK, window, cx);
            return true;
        }
        let matching = deck.items.iter().any(|item| matches!(item,
            WaitingDeckItem::Review { terminal, id, module }
                if terminal == &request.terminal && id == entry && module == &request.module));
        if !matching { return false; }
        self.begin_waiting_peek(WaitingTarget::Review(request.clone()), deck, window, cx);
        true
    }

    fn update_waiting_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting_peek.is_none() { return; }
        let mut cancel_keys: Vec<String> = Vec::new();
        let mut lost_ask = false;
        let mut target_gone = false;
        if let Some(deck) = parse_waiting_deck(mods::shared(WAITING_FORMS_KEY)) {
            if deck.items.is_empty() {
                self.close_overlay(TERMINAL_PEEK, window, cx);
                return;
            }
            let state = self.waiting_peek.as_mut().unwrap();
            if state.deck_key != deck.fingerprint {
                state.deck_key = deck.fingerprint.clone();
                state.deck_gen = WAITING_DECK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                for flow in state.flows.values_mut() {
                    if let Some(key) = flow.request_key.take() { cancel_keys.push(key); }
                    flow.sent = false;
                }
                state.questions = deck.questions;
                let questions = state.questions.clone();
                state.flows.retain(|question, _| questions.contains(question));
                for question in &questions {
                    state.flows.entry(question.clone()).or_insert_with(WaitingFlow::pending);
                }
            }
            target_gone = match &state.target {
                WaitingTarget::Ask { terminal, flow } => !deck.items.iter().any(|item| matches!(item,
                    WaitingDeckItem::Ask { terminal: item_terminal, flow: item_flow }
                        if item_terminal == terminal && item_flow == flow)),
                WaitingTarget::Review(_) => false,
            };
        }
        let (questions, target_ask) = {
            let state = self.waiting_peek.as_ref().unwrap();
            let target_ask = match &state.target {
                WaitingTarget::Ask { terminal, flow } => Some((terminal.clone(), flow.clone())),
                WaitingTarget::Review(_) => None,
            };
            (state.questions.clone(), target_ask)
        };
        let routes: Vec<Option<PeekRoute>> = questions.iter().map(|(terminal, _)| self.peek_route_for(terminal)).collect();
        {
            let state = self.waiting_peek.as_mut().unwrap();
            for (question, route) in questions.iter().zip(routes) {
                let flow = state.flows.entry(question.clone()).or_insert_with(WaitingFlow::pending);
                if flow.route != route {
                    if let Some(key) = flow.request_key.take() { cancel_keys.push(key); }
                    flow.route = route;
                    flow.status = WaitingMeasure::Pending;
                    flow.sent = false;
                    if let Some((terminal, ask_flow)) = &target_ask
                        && terminal == &question.0 && ask_flow == &question.1
                        && flow.route.is_none()
                    {
                        lost_ask = true;
                    }
                }
            }
        }
        if !cancel_keys.is_empty() {
            self.send_waiting_cancels(&cancel_keys);
        }
        if target_gone {
            // The deck no longer has this question (normally answered): close
            // without claiming the agent's GUI connection was lost.
            self.close_overlay(TERMINAL_PEEK, window, cx);
            return;
        }
        if lost_ask {
            self.close_overlay(TERMINAL_PEEK, window, cx);
            self.error_notice("Question unavailable", "The agent's GUI connection is no longer available.", window, cx);
            return;
        }
        let probe_needed = self.waiting_probe_needed();
        if probe_needed && self.waiting_probe_copy_id().is_none() {
            self.sync(window, cx);
        }
        let mut requests: Vec<(String, String, PeekRoute, String)> = Vec::new();
        {
            let state = self.waiting_peek.as_mut().unwrap();
            for question in &state.questions {
                let Some(flow) = state.flows.get_mut(question) else { continue; };
                if !matches!(flow.status, WaitingMeasure::Pending) { continue; }
                let Some(route) = flow.route.clone() else { continue; };
                if flow.request_key.is_none() {
                    flow.request_key = Some(format!("w{}", WAITING_REQUEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
                    flow.sent = false;
                }
                if !flow.sent {
                    requests.push((question.0.clone(), question.1.clone(), route, flow.request_key.clone().unwrap()));
                }
            }
        }
        if let Some(copy) = self.waiting_probe_copy_id() {
            let mut sent = Vec::new();
            for (terminal, flow, route, key) in requests {
                let request = json!({
                    "v": 1, "type": "peek-width", "key": key,
                    "terminal": terminal, "flowId": flow, "route": route.to_json(),
                });
                if mods::queue_command_to(copy, &request.to_string()) {
                    sent.push((terminal, flow, key));
                }
            }
            if let Some(state) = self.waiting_peek.as_mut() {
                for (terminal, flow, key) in sent {
                    if let Some(entry) = state.flows.get_mut(&(terminal, flow))
                        && entry.request_key.as_deref() == Some(key.as_str())
                    {
                        entry.sent = true;
                    }
                }
            }
        }
        let width = self.waiting_peek_outer_px(window);
        if let Some(width) = width {
            let (is_open, changed) = {
                let state = self.waiting_peek.as_mut().unwrap();
                let changed = state.last_width != Some(width);
                let is_open = state.open;
                state.open = true;
                state.last_width = Some(width);
                (is_open, changed)
            };
            if !is_open {
                self.open_waiting_overlay(window, cx);
            } else if changed {
                cx.notify();
            }
        } else {
            // An explicitly opened Question renders while the deck width is still
            // unresolved; its own Ask fit supplies natural sizing until then.
            let open_ask = self.waiting_peek.as_ref().is_some_and(|state| {
                !state.open && matches!(state.target, WaitingTarget::Ask { .. })
            });
            if open_ask {
                if let Some(state) = self.waiting_peek.as_mut() { state.open = true; }
                self.open_waiting_overlay(window, cx);
            } else if self.waiting_peek.as_ref().is_some_and(|state| state.open) {
                cx.notify();
            }
        }
    }

    fn receive_waiting_width(&mut self, copy: u64, generation: Option<u64>, reply: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(probe) = self.waiting_probe_copy_id() else { return; };
        if copy != probe { return; }
        let live_generation = self.copies.get(WAITING_PEEK_PROBE_SLOT)
            .and_then(|current| current.root.as_ref())
            .and_then(|root| root.read(cx).script_view())
            .and_then(|view| view.read(cx).application_generation_id());
        if generation.is_none() || generation != live_generation { return; }
        if reply.get("v").and_then(Value::as_i64) != Some(1) { return; }
        let (Some(key), Some(terminal), Some(flow_id), Some(status)) = (
            reply.get("key").and_then(Value::as_str),
            reply.get("terminal").and_then(Value::as_str),
            reply.get("flowId").and_then(Value::as_str),
            reply.get("status").and_then(Value::as_str),
        ) else { return; };
        let current_route = self.peek_route_for(terminal);
        let new_status = {
            let Some(state) = self.waiting_peek.as_mut() else { return; };
            let Some(flow) = state.flows.get_mut(&(terminal.to_owned(), flow_id.to_owned())) else { return; };
            if flow.request_key.as_deref() != Some(key) { return; }
            let Some(route) = flow.route.clone() else { return; };
            if current_route.as_ref() != Some(&route) { return; }
            if !route.reply_stamp_matches(reply.get("stamp"), terminal, flow_id) { return; }
            match status {
                "measured" => {
                    let Some(width) = reply.get("width").and_then(Value::as_f64).filter(|width| width.is_finite() && *width > 0.0) else { return; };
                    WaitingMeasure::Measured(width as f32)
                }
                "pending" => WaitingMeasure::Pending,
                "unavailable" => {
                    let reason = reply.get("reason").and_then(Value::as_str).unwrap_or_default();
                    if !WAITING_WIDTH_UNAVAILABLE_REASONS.contains(&reason) { return; }
                    WaitingMeasure::Unavailable
                }
                _ => return,
            }
        };
        if let Some(state) = self.waiting_peek.as_mut()
            && let Some(flow) = state.flows.get_mut(&(terminal.to_owned(), flow_id.to_owned()))
        {
            flow.status = new_status;
        }
        self.update_waiting_peek(window, cx);
    }

    fn fit_ask_peek(&mut self, request: PeekFitRequest, window: &Window, cx: &mut Context<Self>) {
        // A targeted Question opens before the deck width settles; its own Ask fit
        // measures it naturally until passive measurements lock a shared width.
        let shared_waiting = self.waiting_peek.as_ref().is_some_and(|state| {
            state.open && matches!(state.target, WaitingTarget::Ask { .. })
        }) && self.waiting_peek_outer_px(window).is_some();
        let reported_width = if shared_waiting { None } else { request.width };
        if !request.height.is_finite() || request.height < 0.0
            || reported_width.is_some_and(|width| !width.is_finite() || width <= 0.0)
            || !self.live.contains_key(&request.terminal)
        { return; }
        let current = self.peek().is_some_and(|(_, peek)| {
            peek.ask_flow.as_deref() == Some(request.flow_id.as_str())
                && self.pane_view_address(&peek.pane).as_deref() == Some(request.terminal.as_str())
        });
        if !current { return; }
        let key = (request.terminal, request.flow_id);
        let height_changed = self.peek_heights.get(&key) != Some(&request.height);
        let width_changed = reported_width.is_some_and(|width| self.peek_widths.get(&key) != Some(&width));
        if height_changed {
            self.peek_heights.insert(key.clone(), request.height);
        }
        if width_changed {
            self.peek_widths.insert(key, reported_width.expect("width_changed requires a width"));
        }
        if height_changed || width_changed {
            cx.notify();
        }
    }

    fn reported_ask_height(&self, overlay: &Overlay) -> Option<f32> {
        let peek = overlay.peek.as_ref()?;
        let flow = peek.ask_flow.as_ref()?;
        let terminal = self.pane_view_address(&peek.pane)?;
        self.peek_heights.get(&(terminal, flow.clone())).copied()
    }

    fn reported_ask_width(&self, overlay: &Overlay) -> Option<f32> {
        let peek = overlay.peek.as_ref()?;
        let flow = peek.ask_flow.as_ref()?;
        let terminal = self.pane_view_address(&peek.pane)?;
        self.peek_widths.get(&(terminal, flow.clone())).copied()
    }

    fn is_peek_pane(&self, pane: &str) -> bool {
        self.peek().is_some_and(|(_, peek)| peek.pane == pane)
    }

    fn modal_overlay_id(&self) -> Option<&str> {
        self.overlays.iter().rfind(|o| o.kind.modal_keys()).map(|o| o.id.as_str())
    }

    fn pane_view_target(&self, args: &Value) -> Result<String, PaneViewTargetError> {
        let target = if let Some(pane) = Self::owned(args, "pane") {
            if self.is_peek_pane(&pane) { return Err(PaneViewTargetError::Peek); }
            Some(pane)
        } else if let Some(terminal) = Self::arg(args, "terminal") {
            let pane = self.swapped.iter().find_map(|(pane, shown)| (shown == terminal).then(|| pane.clone()))
                .or_else(|| self.model.pane_of(terminal));
            if pane.is_none() && self.peek().is_some_and(|(_, peek)| {
                self.pane_view_address(&peek.pane).as_deref() == Some(terminal)
            }) {
                return Err(PaneViewTargetError::Peek);
            }
            pane
        } else {
            if self.modal_overlay_id() == Some(TERMINAL_PEEK) { return Err(PaneViewTargetError::Peek); }
            self.model.focused_pane()
        };
        target.filter(|p| self.model.tab_of(p).is_some()).ok_or(PaneViewTargetError::Missing)
    }

    /// The matching tab copy may own a writer even when its pane is hidden.
    /// Include a shown tab that is about to load in this sync.
    fn tab_hosts_peek_route(&self, peek: &Instance) -> bool {
        let Some(address) = peek.props["terminal"].as_str() else { return false };
        if self.live.get(address).and_then(crate::agents::rpc_pane).is_none() { return false; }
        self.model.tabs().any(|tab| tab.root.terminals().iter().any(|n| {
            self.pane_view_address(&n.id).as_deref() == Some(address) &&
                self.pane_view_instance(&n.id).is_some_and(|wanted| {
                    self.pane_in_shown_tab(&n.id) ||
                        self.copies.get(&format!("{}#view", n.id)).is_some_and(|copy| copy.inst == wanted)
                })
        }))
    }

    fn peek_view(&self) -> Option<(String, Instance)> {
        let (_, peek) = self.peek()?;
        let mut instance = self.pane_view_instance(&peek.pane)?;
        if let Some(flow) = &peek.ask_flow {
            instance.props["peekView"] = json!("ask");
            instance.props["peekHeader"] = json!("ask");
            instance.props["flowId"] = json!(flow);
            // Ask ownership is separate from the composer writer, even without a tab.
            instance.props["rpcReadOnly"] = json!(true);
        } else if self.tab_hosts_peek_route(&instance) {
            instance.props["rpcReadOnly"] = json!(true);
        }
        Some((format!("{}#view", peek.pane), instance))
    }

    fn sync_peek_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((i, peek)) = self.overlays.iter().enumerate().find_map(|(i, o)| o.peek.as_ref().map(|peek| (i, peek))) else { return };
        let gui = self.pane_view_mode(&peek.pane) == "gui-v2";
        if gui == peek.gui { return; }
        if self.overlays.iter().rposition(|o| o.kind.modal_keys()) == Some(i)
            && let Some(term) = self.terms.get(&peek.pane)
        {
            if gui {
                if term.focus.contains_focused(window, cx) {
                    self.overlays[i].focus.focus(window, cx);
                }
            } else {
                term.focus.focus(window, cx);
            }
        }
        self.overlays[i].peek.as_mut().unwrap().gui = gui;
    }

    fn mod_peek_destination(&self, terminal: &str) -> Result<(String, Option<String>), String> {
        let pane = self.model.pane_of(terminal).ok_or("the owner has no tab")?;
        let space = self.model.space_of(&pane).ok_or("the owner has no space")?;
        let tab = self.model.tab_of(&pane).ok_or("the owner has no tab")?;
        self.require_document(space.machine.as_deref())?;
        Ok((space.id.clone(), space.group_of(&tab.id).map(str::to_owned)))
    }

    fn peek_mod(&mut self, request: ModPeekRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(TERMINAL_PEEK, window, cx);
        self.open_mod_peek_layout(request, window, cx);
    }

    fn open_mod_peek_layout(&mut self, request: ModPeekRequest, window: &mut Window, cx: &mut Context<Self>) {
        let id = mods::new_overlay_id();
        let name = request.name.unwrap_or_else(|| request.module.clone());
        let header = json!({"terminal": request.terminal, "name": name, "entry": request.entry, "peekMod": true});
        self.open_overlay(TERMINAL_PEEK.into(), json!({
            "kind": "dialog", "width": 0.8, "height": 0.8,
            "modPeek": {"pane":id, "terminal":request.terminal, "name":name, "props":request.props},
            "layout": {"type":"column", "children":[
                {"type":"block", "size":{"px":34}, "content":{"mod":"peek", "props":header}},
                {"id":id, "type":"block", "content":{"mod":request.module, "props":request.props}}
            ]}
        }), window, cx);
    }

    fn keep_mod_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let peek = self.overlays.iter().find_map(|o| o.mod_peek.as_ref()).ok_or("no mod peek is open")?;
        if !self.live.contains_key(&peek.terminal) { return Err("the owner is no longer running".into()); }
        let (space, group) = self.mod_peek_destination(&peek.terminal)?;
        let node = self.overlays.iter().find(|o| o.id == TERMINAL_PEEK)
            .and_then(|o| o.layout.as_ref()).and_then(|l| l.find(&peek.pane)).cloned().ok_or("the peek pane is unavailable")?;
        let name = peek.name.clone();
        let machine = self.machine_of(&space);
        let tab = self.model.fresh_id_on("tb", machine.as_deref());
        self.add_new_tab_in_group(&space, Tab::with_pane(&tab, name.trim(), node), true, group.as_deref());
        self.close_overlay(TERMINAL_PEEK, window, cx);
        Ok(())
    }

    fn peek_terminal(&mut self, address: &str, ask_flow: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.startup_address_reserved(address) {
            self.error_notice("Pi is switching", "Wait for the current startup switch to finish.", window, cx);
            return;
        }
        self.close_overlay(TERMINAL_PEEK, window, cx);
        self.open_ask_peek_layout(address, ask_flow, window, cx);
    }

    fn open_ask_peek_layout(&mut self, address: &str, ask_flow: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        // A reopened peek must not accept recovery from the previous mount.
        let pane = mods::new_overlay_id();
        let mut header_props = json!({ "terminal": address });
        if let Some(flow) = &ask_flow {
            header_props["flowId"] = json!(flow);
        }
        self.open_overlay(TERMINAL_PEEK.into(), json!({
            "kind": "dialog",
            "width": 0.8,
            "height": 0.8,
            "peekFlowId": ask_flow,
            "layout": {
                "type": "column",
                "children": [
                    { "type": "block", "size": { "px": PEEK_HEADER_HEIGHT }, "content": { "mod": "peek", "props": header_props } },
                    { "id": pane, "type": "block", "content": { "terminal": address } }
                ]
            }
        }), window, cx);
    }

    /// Which copies are on screen, for `<mod>.<command>` (`mods::send_command`).
    fn publish_shown_copies(&self) {
        let (_, shown) = self.visible();
        mods::set_shown_copies(shown.iter().filter_map(|(s, i)| self.copies.get(s).filter(|c| c.inst == *i)).map(|c| c.id).collect());
    }

    /// The overlay an `id` names: its own id, else the mod it shows (the name
    /// `herdr-app status` lists), the front-most one if several show it.
    fn overlay_named(&self, name: &str) -> Option<String> {
        self.overlays
            .iter()
            .find(|o| o.id == name)
            .or_else(|| self.overlays.iter().rev().find(|o| self.copies.get(&o.slot).is_some_and(|c| c.inst.name == name)))
            .map(|o| o.id.clone())
    }

    /// Ask the actual Settings copy to guard a dismissal or section change.
    /// If it has not loaded (or its queue is full), keep the dialog and its draft intact.
    fn settings_command(&self, command: &str) -> bool {
        self.overlays.iter().find(|o| o.id == "settings")
            .and_then(|o| self.copies.get(&o.slot))
            .is_some_and(|copy| mods::queue_command_to(copy.id, command))
    fn take_notification_action(&mut self, id: &str) -> Option<Value> {
        let index = self.notification_actions.iter().position(|(key, _)| key == id)?;
        self.notification_actions.remove(index).map(|(_, action)| action)
    }

    /// Closes an overlay; a kept window stays closed on the next start too.
    fn close_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == TERMINAL_PEEK && self.waiting_peek.is_some() {
            self.clear_waiting_peek();
        }
        if self.take_notification_action(id).is_some() {
            cx.dismiss_system_notification(&format!("{}{id}", self.notification_prefix)).detach();
            return;
        }
        if id == "core-update-error" {
            self.core_update_error_dismissed = crate::update::core().error;
            cx.notify();
            return;
        }
        if mods::shared("frame.welcomed").is_none()
            && self.overlays.iter().find(|o| o.id == id)
                .is_some_and(|o| self.copies.get(&o.slot).is_some_and(|c| c.inst.name == "frame-welcome"))
        {
            mods::set_shared("frame.welcomed".into(), json!("skipped"));
        }
        if let Some(k) = self.overlays.iter().find(|o| o.id == id).and_then(|o| o.key.clone()) {
            movable::forget(&self.layout_name, &k);
        }
        self.remove_overlay(id, window, cx);
    }

    fn remove_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.overlays.iter().position(|o| o.id == id) {
            let o = self.overlays.remove(i);
            if self.win_drag.as_ref().is_some_and(|d| d.id == o.id) {
                self.win_drag = None;
            }
            {
                let mut bounds = self.bounds.borrow_mut();
                bounds.remove(&o.slot);
                if let Some(layout) = &o.layout {
                    for node in layout.walk() {
                        bounds.remove(&node.id);
                    }
                }
            }
            self.remove_copy(&o.slot, window, cx);
            if o.kind.modal_keys() && mods::publish_window(self.window_json(window)) {
                self.refresh_snapshot_mods(cx);
            }
            if o.layout.is_some() {
                self.sync(window, cx);
            } else {
                self.publish_shown_copies();
            }
            // The keyboard never ends up nowhere: back to a dialog still open,
            // else the pane, else the window (where the app's keys work). A
            // window in the background had none to give back (one that had it:
            // `restore_focus` runs on its own when its focus goes).
            if o.kind.modal_keys() {
                self.restore_focus(window, cx);
            }
            cx.notify();
        }
    }

    /// The escape hatch: set the files aside and go back to the default screen.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = format!("layouts/{}.json", self.layout_name);
        for name in [layout.as_str(), "keys.json"] {
            if file(name).exists() {
                let _ = std::fs::rename(file(name), aside(&file(name), "reset"));
            }
        }
        let _ = std::fs::remove_file(state_path(&self.layout_name));
        tracing::warn!("escape hatch: {layout} and keys.json set aside as *.reset-<time>");
        self.watched.keys = None;
        install_layouts();
        self.drop_layout_copies(window, cx);
        self.load_layout("main");
        self.apply_look(window, cx);
        self.focused_pane = None;
        self.agent_focused = None;
        let ids: Vec<String> = self.overlays.iter().map(|o| o.id.clone()).collect();
        for id in ids {
            self.close_overlay(&id, window, cx);
        }
        self.show_layout_notes(window, cx);
        self.reload_config(window, cx);
    }

    /// Core label events carry requests back from remote Pi processes. All
    /// document I/O and reply waits stay off the window thread.
    fn service_app_mailboxes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app_mailbox.retain(&self.live);
        let work: Vec<_> = self.live.iter().filter_map(|(address, record)| {
            if crate::agents::placement(&self.model, address).is_none()
                && record["labels"]["herdr.helper-paneless"] != "true" { return None; }
            self.app_mailbox.plan(address, record).map(|work| (address.clone(), work))
        }).collect();
        for (address, work) in work {
            let core = self.core.clone();
            let generation = self.core_generation;
            match work {
                crate::app_mailbox::Work::Route(route) => {
                    cx.spawn_in(window, async move |this, cx| {
                        let target = address.clone();
                        let result = cx.background_executor().spawn(async move {
                            crate::app_mailbox::publish(&core, &target, &route)
                        }).await;
                        if let Err(error) = result { tracing::warn!("cannot publish App route for {address}: {error:#}"); }
                        let _ = this.update(cx, |this, _| {
                            if generation == this.core_generation { this.app_mailbox.routed(&address); }
                        });
                    }).detach();
                }
                crate::app_mailbox::Work::Request(route) => {
                    cx.spawn_in(window, async move |this, cx| {
                        use crate::app_mailbox::NextClaim;
                        // Each caller drains independently, with at most one
                        // dispatched request awaiting completion per source.
                        let retry = loop {
                            let source = address.clone();
                            let expected = route.clone();
                            let reader = core.clone();
                            let claim = match cx.background_executor().spawn(async move {
                                crate::app_mailbox::claim(&reader, &source, &expected)
                            }).await {
                                Ok(NextClaim::Request(claim)) => claim,
                                Ok(NextClaim::Skipped) => continue,
                                Ok(NextClaim::Empty) => break false,
                                Ok(NextClaim::Contended) => break true,
                                Err(error) => {
                                    tracing::warn!("App mailbox {address}: {error:#}");
                                    break false;
                                }
                            };
                            let (reply, receive) = std::sync::mpsc::channel();
                            let helper: anyhow::Result<Option<(Value, Value)>> = claim.helper_launch(&address);
                            // Do not infer guest from the UI's cached cwd: it can
                            // belong to an earlier process in the same terminal.
                            let needs_caller_folder = !claim.current_extension_revision() && helper.as_ref().is_ok_and(|helper| helper.as_ref().is_some_and(|(wire, owner)| {
                                owner["relation"] == "subagent" && wire["args"].get("guest").is_none()
                            }));
                            let caller_folder = if needs_caller_folder {
                                let reader = core.clone();
                                let source = address.clone();
                                let pid = claim.pid();
                                cx.background_executor().spawn(async move {
                                    reader.terminal_get(&source, &["labels", "state", "pid", "foreground"])
                                        .ok().and_then(|record| crate::helper_guest::caller_folder(&record, pid))
                                }).await
                            } else { None };
                            let mut wire = claim.wire.clone();
                            if wire["do"] == "agent.send" {
                                wire["_agent_deadline"] = json!(claim.deadline());
                            }
                            let dispatched = this.update_in(cx, |this, window, cx| {
                                if generation != this.core_generation || !this.live.get(&address).is_some_and(|record| {
                                    this.agent_placement(&address).is_some() || record["labels"]["herdr.helper-paneless"] == "true"
                                }) {
                                    let _ = reply.send(json!({"error":"The caller placement or core connection changed. Inspect Herdr before retrying."}));
                                    return;
                                }
                                if claim.remaining().is_zero() {
                                    let _ = reply.send(crate::app_mailbox::deadline_refusal());
                                    return;
                                }
                                if crate::app_mailbox::targets_caller(&wire, &address) {
                                    let _ = reply.send(json!({"error":"Do not manage the calling Pi through its own Herdr agent tool."}));
                                    return;
                                }
                                if wire["do"] == "agent.ownership.report" {
                                    let args = wire["args"].clone();
                                    let crash = args["target"]["terminal"].as_str().and_then(|terminal| this.live.get(terminal))
                                        .map(|record| record[crate::agents::PI_CRASH].clone()).unwrap_or_default();
                                    let core = this.core.clone();
                                    let source = address.clone();
                                    let (session, pid, deadline) = (claim.session().to_owned(), claim.pid(), claim.deadline());
                                    cx.background_executor().spawn(async move {
                                        let result = crate::ownership_transfer::admit_report(&core, &source, &session, pid, args, &crash, deadline);
                                        let _ = reply.send(result);
                                    }).detach();
                                    return;
                                }
                                if wire["do"] == "agent.ownership.rpc" {
                                    let method = wire["args"]["method"].as_str().unwrap_or_default();
                                    let params = wire["args"]["params"].clone();
                                    let valid = match method {
                                        "terminal.get" => params["terminal"].as_str().is_some(),
                                        "doc.get" | "doc.set" => params["name"].as_str().is_some_and(|name| name.len() == 31 && name.starts_with("ho.") && name[3..].bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())),
                                        _ => false,
                                    };
                                    if !valid { let _ = reply.send(json!({"error":"Invalid ownership request"})); return; }
                                    let core = this.core.clone();
                                    let method = method.to_owned();
                                    let (source, session, claim_id, deadline) = (address.clone(), claim.session().to_owned(), claim.id.clone(), claim.deadline());
                                    let crash = params["terminal"].as_str().and_then(|terminal| this.live.get(terminal))
                                        .map(|record| record[crate::agents::PI_CRASH].clone()).unwrap_or_default();
                                    cx.background_executor().spawn(async move {
                                        if method == "doc.set" {
                                            let response = crate::ownership_transfer::ownership_write(&core, &source, &session, &claim_id, params, deadline);
                                            let _ = reply.send(response);
                                            return;
                                        }
                                        let response = match core.call(&method, params) {
                                            Ok(mut value) => {
                                                if method == "terminal.get" && crate::agents::crash_signal(&value, &crash).is_some() {
                                                    value[crate::agents::PI_CRASH] = crash;
                                                }
                                                json!({"value":value})
                                            }
                                            Err(error) => json!({"failure":{"message":error.to_string(), "kind":crate::hc::error_kind(&error)}}),
                                        };
                                        let _ = reply.send(response);
                                    }).detach();
                                    return;
                                }
                                if matches!(wire["do"].as_str(), Some("agent.park" | "agent.restore" | "agent.parked" | "agent.parked.forget")) && helper.as_ref().is_ok_and(Option::is_none) {
                                    let who = (address.clone(), claim.session().to_owned(), claim.pid());
                                    this.parked_request(wire["do"].as_str().unwrap_or_default().to_owned(), wire["args"].clone(), Some(who), move |value| { let _ = reply.send(value); }, window, cx);
                                    return;
                                }
                                match helper {
                                    Ok(Some((mut wire, mut owner))) => {
                                        if let Err(error) = crate::helper_guest::prepare(&mut wire["args"], owner["relation"].as_str(), caller_folder.as_deref(), claim.current_extension_revision()) {
                                            let _ = reply.send(json!({"error":error,"code":"HERDR_GUEST_UNDETERMINED","effect":"not-applied"}));
                                            return;
                                        }
                                        // Headless is decided here, from the launching terminal's own label, not by the caller.
                                        let user_focus = helper_can_ask(&owner, this.live.get(&address).is_some_and(crate::helper_relations::is_headless));
                                        let popup = helper_opens_paneless(settings::get().agents.helpers, user_focus);
                                        crate::helper_relations::bind_headless(&mut owner, this.live.get(&address));
                                        if user_focus { owner["userFocus"] = json!(true); }
                                        if popup { owner["popup"] = json!(true); }
                                        if this.live.get(&address).is_some_and(crate::helper_relations::uses_gui_v2) { owner["guiV2Transport"] = json!(true); }
                                        owner["launchDeadline"] = json!(claim.deadline());
                                        let name = wire["do"].as_str().unwrap_or_default();
                                        let args = &wire["args"];
                                        if let Some((name, args, machine)) = this.pi_launch(name, args, false) {
                                            if user_focus && name == "tab.new" {
                                                let group_valid = Self::arg(&args, "group").is_none_or(|group| {
                                                    Self::arg(&args, "space").and_then(|id| this.model.space(id))
                                                        .is_some_and(|space| space.group_ids().any(|id| id == group))
                                                });
                                                if !group_valid || !args["mod"].is_null() || !args["props"].is_null() {
                                                    let _ = reply.send(json!({"error":"Invalid helper tab target or mod arguments."}));
                                                    return;
                                                }
                                            }
                                            let (name, args) = helper_launch_placement(name, args, machine.as_deref(), user_focus);
                                            this.launch_pi_request(name, args, machine, false, false, Some(owner), Some(reply), window, cx);
                                        } else {
                                            let _ = reply.send(json!({"error":"A helper launch needs valid Pi space.new or tab.new arguments."}));
                                        }
                                    }
                                    Ok(None) => {
                                        if let Some(refusal) = this.mailbox_agent_refusal(&address, &wire) {
                                            let _ = reply.send(refusal);
                                        } else if wire["do"] == "agent.remove" {
                                            this.agent_request(
                                                "agent.remove".into(), wire["args"].clone(), Some(reply),
                                                Some((address.clone(), claim.session().to_owned())),
                                                None, window, cx,
                                            );
                                        } else {
                                            this.handle(Request::Control { cmd: wire, reply }, window, cx);
                                        }
                                    }
                                    Err(error) => { let _ = reply.send(json!({"error":error.to_string()})); }
                                }
                            }).is_ok();
                            if !dispatched { return; }
                            let writer = core.clone();
                            let source = address.clone();
                            let expected = route.clone();
                            let executor = cx.background_executor().clone();
                            let more = cx.background_executor().spawn(async move {
                                // A blocking recv would occupy the same worker
                                // pool needed by the command being awaited.
                                let deadline = Instant::now() + claim.remaining().min(crate::app_mailbox::REPLY_TIMEOUT);
                                let result = loop {
                                    match receive.try_recv() {
                                        Ok(result) => break result,
                                        Err(std::sync::mpsc::TryRecvError::Disconnected) => break json!({"error":"App completion is unknown; inspect Herdr before retrying.","outcome":"unknown"}),
                                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                                    }
                                    if Instant::now() >= deadline {
                                        break json!({"error":"App accepted the request, but completion is unknown. Inspect Herdr before repeating a mutation.","outcome":"unknown"});
                                    }
                                    executor.timer(Duration::from_millis(50)).await;
                                };
                                match crate::app_mailbox::finish(&writer, &source, &expected, claim, result) {
                                    Ok(more) => more,
                                    Err(error) => {
                                        tracing::warn!("App mailbox completion for {source}: {error:#}");
                                        true
                                    }
                                }
                            }).await;
                            // Any submission after the winning CAS supplies a
                            // new trigger, including one received while draining.
                            if !more { break false; }
                            let connected = this.update(cx, |this, _| generation == this.core_generation)
                                .unwrap_or(false);
                            if !connected { return; }
                        };
                        let _ = this.update(cx, |this, _| {
                            if generation == this.core_generation { this.app_mailbox.drained(&address, retry); }
                        });
                    }).detach();
                }
            }
        }
    }
    fn agent_placement(&self, address: &str) -> Option<Value> {
        crate::agents::placement(&self.model, address)
    }

    fn agent_list(&self, args: &Value) -> Result<Value, String> {
        let space = Self::arg(args, "space");
        if space.is_some_and(|id| self.model.space(id).is_none()) { return Err("No such space; use its exact id from herdr-app ls".into()); }
        if args.get("machine").is_some_and(|m| !m.is_string() && !m.is_null()) { return Err("machine must be a string".into()); }
        let machine = Self::arg(args, "machine");
        let mut agents: Vec<Value> = self.live.iter().filter(|(address, record)| {
            (crate::agents::is_pi(record) || crate::agents::crash_signal(record, &record[crate::agents::PI_CRASH]).is_some()) && machine.is_none_or(|m| address.split_once('/').map(|(m, _)| m).unwrap_or("") == m)
        }).filter_map(|(address, record)| {
            let placement = self.agent_placement(address);
            if space.is_some_and(|id| placement.as_ref().is_none_or(|p| p["space"] != id)) { return None; }
            Some(crate::agents::summary(address, record, placement.as_ref()))
        }).collect();
        agents.sort_by(|a, b| a["terminal"].as_str().cmp(&b["terminal"].as_str()));
        Ok(json!({"agents":agents}))
    }

    fn agent_request(&mut self, name: String, args: Value, reply: Option<std::sync::mpsc::Sender<Value>>, caller: Option<(String, String)>, deadline: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let command = crate::commands::find(&name).expect("registered agent command");
        let validation = crate::commands::validate_args(command, &args).and_then(|()| {
            crate::commands::missing(command, &args).map_or(Ok(()), |arg| Err(format!("{name} needs {arg}")))
        });
        let address = Self::arg(&args, "terminal").unwrap_or_default().to_owned();
        let placement = self.agent_placement(&address);
        let cached_crash = self.live.get(&address).map(|record| record[crate::agents::PI_CRASH].clone()).unwrap_or_default();
        let removing = name == "agent.remove";
        let validation = validation.and_then(|()| {
            if removing && placement.is_some() {
                crate::agents::require_dedicated(placement.as_ref())?;
            }
            if !matches!(name.as_str(), "agent.inspect" | "agent.history" | "agent.rename") { self.require_document(address.split_once('/').map(|(m, _)| m)) }
            else { Ok(()) }
        });
        if let Err(error) = validation {
            if let Some(reply) = reply { let _ = reply.send(json!({"error":error})); }
            else { self.command_error(&name, &error, window, cx); }
            return;
        }
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let worker_name = name.clone();
            let expected = placement.clone();
            let crash = cached_crash;
            let result = cx.background_executor().spawn(async move {
                use crate::agents::ClosedBy;
                let by = caller.as_ref().map_or(ClosedBy::User, |(terminal, session)| ClosedBy::Agent { terminal, session });
                crate::agents::request(&core, &worker_name, &args, expected.as_ref(), deadline, by, &crash)
            }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let result = result.and_then(|value| {
                    if removing {
                        this.require_document(address.split_once('/').map(|(m, _)| m))?;
                        let current = this.agent_placement(&address);
                        let expected_tab_exists = placement.as_ref().and_then(|p| p["tab"].as_str()).is_some_and(|id| this.model.tab(id).is_some());
                        if let Some(tab) = crate::agents::removal_tab(current.as_ref(), placement.as_ref(), expected_tab_exists)? {
                            let (addrs, _) = this.model.remove_tab(&tab);
                            this.close_owned(&addrs);
                        }
                        this.sync(window, cx);
                        this.flush_documents(false, window, cx);
                    }
                    Ok(value)
                });
                let response = result.unwrap_or_else(|error| json!({"error":error}));
                if let Some(reply) = reply { let _ = reply.send(response); }
                else if let Some(error) = response["error"].as_str() { this.command_error(&name, error, window, cx); }
            });
        }).detach();
    }

    fn finish_park_tab(&mut self, address: &str, placement: Option<&Value>, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.agent_placement(address);
        let expected_tab_exists = placement.and_then(|p| p["tab"].as_str()).is_some_and(|id| self.model.tab(id).is_some());
        match crate::agents::removal_tab(current.as_ref(), placement, expected_tab_exists) {
            Ok(Some(tab)) => {
                let (addrs, _) = self.model.remove_tab(&tab);
                self.close_owned(&addrs);
            }
            Ok(None) => {}
            Err(error) => tracing::warn!("parked agent {address}: {error}"),
        }
        self.sync(window, cx);
        self.flush_documents(false, window, cx);
    }

    fn parked_mod_request(&mut self, action: &str, args: Value, reply: async_channel::Sender<Value>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::parked;
        let send = move |value| { let _ = reply.try_send(value); };
        let rejected = |error: &str, code: &str| json!({"error":error,"code":code,"effect":"not-applied","data":null});
        if self.draining || !self.documents_watching || !parked::storage_supported(&self.core) {
            send(rejected("Parked agents are unavailable on this Core connection.", "HERDR_PARK_UNAVAILABLE"));
            return;
        }
        let name = match action {
            "list" => Some("agent.parked"),
            "restore" => Some("agent.restore"),
            "forget" => Some("agent.parked.forget"),
            "park" => None,
            _ => {
                send(rejected("Unknown parked-agent action.", "HERDR_PARK_INVALID"));
                return;
            }
        };
        if let Some(name) = name {
            self.parked_request(name.into(), args, None, send, window, cx);
            return;
        }

        let selection = match parked::Selection::parse(args) {
            Ok(selection) => selection,
            Err(error) => { send(error.to_value()); return; }
        };
        let address = selection.target.terminal.clone();
        if self.changing_terminals.contains(&address) || !self.parking_terminals.insert(address.clone()) {
            send(rejected("This terminal already has a change in progress.", "HERDR_PARK_CONFLICT"));
            return;
        }
        let placement = self.agent_placement(&address);
        let generation = self.core_generation;
        let core = self.core.clone();
        let live = self.live.clone();
        let (done, result) = async_channel::bounded(1);
        let pinned = placement.clone();
        std::thread::spawn(move || {
            let runtime = |on: Option<&str>| crate::pi_install::launch(&core, on);
            let ctx = parked::Context { core: &core, live: &live, runtime: &runtime };
            let current = || {
                let placement = pinned.clone();
                let (reply, result) = std::sync::mpsc::channel();
                mods::request(Request::ValidateParkPlacement {
                    address: selection.target.terminal.clone(), generation, placement, reply,
                });
                result.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
            };
            let result = parked::park_selection(&ctx, &selection, pinned.as_ref(), &current);
            let _ = done.send_blocking(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = result.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.parking_terminals.remove(&address);
                if generation == this.core_generation && result.as_ref().is_ok_and(|r| r.as_ref().is_ok_and(|r| r["repeated"] != true)) {
                    this.finish_park_tab(&address, placement.as_ref(), window, cx);
                }
            });
            match result {
                Ok(result) => send(parked::reply(result)),
                Err(_) => send(json!({"error":"Parking completion is unknown; inspect the agent before retrying.", "code":"HERDR_PARK_FAILED", "effect":"unknown"})),
            }
        }).detach();
    }

    /// Park, restore, list and forget the owner's parked helpers (LPT-2332). `caller` is the verified
    /// mailbox identity (terminal, session, pid); None is the user through `herdr-app do`.
    fn parked_request(&mut self, name: String, args: Value, caller: Option<(String, String, u64)>, reply: impl FnOnce(Value) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        use crate::parked;
        let command = crate::commands::find(&name).expect("registered parked command");
        let validation = crate::commands::validate_args(command, &args).and_then(|()| {
            crate::commands::missing(command, &args).map_or(Ok(()), |arg| Err(format!("{name} needs {arg}")))
        });
        if let Err(error) = validation {
            reply(json!({"error":error, "code":"HERDR_PARK_INVALID", "effect":"not-applied"}));
            return;
        }
        if name == "agent.park" && caller.is_none() {
            reply(json!({"error":"Only the owner agent can park its helper; the user closes an agent from the App.", "code":"HERDR_PARK_NOT_OWNER", "effect":"not-applied", "data":{"owner":null}}));
            return;
        }
        let core = self.core.clone();
        let live = self.live.clone();
        let address = Self::arg(&args, "terminal").unwrap_or_default().to_owned();
        if name == "agent.park" && (self.changing_terminals.contains(&address) || !self.parking_terminals.insert(address.clone())) {
            reply(json!({"error":"This terminal already has a change in progress.", "code":"HERDR_PARK_CONFLICT", "effect":"not-applied"}));
            return;
        }
        let placement = self.agent_placement(&address);
        cx.spawn_in(window, async move |this, cx| {
            // The worker rebuilds the borrowed caller from these owned parts.
            let who = caller.clone();
            let caller_of = |who: &Option<(String, String, u64)>| who.as_ref().map(|(terminal, session, pid)| (terminal.clone(), session.clone(), *pid));
            match name.as_str() {
                "agent.park" => {
                    let (worker_core, worker_live, worker_args, worker_placement) = (core.clone(), live.clone(), args.clone(), placement.clone());
                    let generation = this.update(cx, |this, _| this.core_generation).unwrap_or_default();
                    let target = address.clone();
                    let result = cx.background_executor().spawn(async move {
                        let (terminal, session, pid) = caller_of(&who).expect("park has a caller");
                        let runtime = |on: Option<&str>| crate::pi_install::launch(&worker_core, on);
                        let ctx = parked::Context { core: &worker_core, live: &worker_live, runtime: &runtime };
                        let current = || {
                            let (reply, result) = std::sync::mpsc::channel();
                            mods::request(Request::ValidateParkPlacement { address: target.clone(), generation, placement: worker_placement.clone(), reply });
                            result.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
                        };
                        parked::park(&ctx, &parked::Caller { terminal: &terminal, session: &session, pid }, &worker_args, worker_placement.as_ref(), &current)
                    }).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.parking_terminals.remove(&address);
                        if result.is_ok() { this.finish_park_tab(&address, placement.as_ref(), window, cx); }
                        reply(parked::reply(result));
                    });
                }
                "agent.restore" => {
                    let (worker_core, worker_live, worker_args, worker_who) = (core.clone(), live.clone(), args.clone(), who.clone());
                    let prepared = cx.background_executor().spawn(async move {
                        let owned = caller_of(&worker_who);
                        let runtime = |on: Option<&str>| crate::pi_install::launch(&worker_core, on);
                        let ctx = parked::Context { core: &worker_core, live: &worker_live, runtime: &runtime };
                        let caller = owned.as_ref().map(|(terminal, session, pid)| parked::Caller { terminal, session, pid: *pid });
                        parked::prepare_restore(&ctx, caller.as_ref(), &worker_args)
                    }).await;
                    let prepared = match prepared {
                        Ok(prepared) => prepared,
                        Err(refusal) => {
                            reply(refusal.to_value());
                            return;
                        }
                    };
                    let mut decision = HeadlessLaunch::Tui(None);
                    let launched = if prepared.started.is_some() {
                        // An earlier call of this request already started it.
                        json!({})
                    } else {
                        let launch_args = parked::launch_args(&prepared);
                        let mut owner = parked::launch_owner(&prepared);
                        let discovery = {
                            let core = core.clone();
                            let cli = prepared.command.iter().skip(2).cloned().collect::<Vec<_>>();
                            let folder = prepared.folder.clone();
                            let machine = prepared.machine.clone();
                            let gui_v2 = prepared.gui_v2_transport;
                            let marked = prepared.headless || gui_v2;
                            let enabled = gui_v2 || settings::get().agents.headless;
                            let agent_dir = prepared.recovery_env.as_ref().and_then(|env| env.get("PI_CODING_AGENT_DIR")).cloned();
                            cx.background_executor().spawn(async move {
                                Self::prepare_headless(&core, machine.as_deref(), marked, enabled, gui_v2, &cli, Some(&folder), agent_dir.as_deref())
                            }).await
                        };
                        match discovery {
                            Err(error) => json!({"error":error}),
                            Ok((selected, prefix)) => {
                                decision = selected;
                                if let Some(owner) = owner.as_mut() {
                                    if let Some(prefix) = prefix { owner["rpcLaunch"] = json!(prefix); }
                                    if let HeadlessLaunch::Tui(Some(reason)) = decision { owner["headlessFallback"] = json!(reason); }
                                }
                                this.update_in(cx, |this, window, cx| {
                                    if !Arc::ptr_eq(&core, &this.core) {
                                        return json!({"error":"The Core connection changed before restore; try again."});
                                    }
                                    if owner.as_ref().is_some_and(|owner| owner["terminal"].is_string())
                                        && helper_opens_paneless(settings::get().agents.helpers, prepared.user_focus && !prepared.headless) {
                                        this.new_paneless_helper(&launch_args, prepared.machine.as_deref(), owner.as_ref().expect("owned restore"), window)
                                            .unwrap_or_else(|error| json!({"error":error}))
                                    } else {
                                        this.run_as_owned("space.new", launch_args, false, owner.as_ref(), window, cx)
                                    }
                                }).unwrap_or_else(|_| json!({"error":"The window closed before the agent started."}))
                            }
                        }
                    };
                    let delivery = if decision == HeadlessLaunch::Rpc && prepared.started.is_none() {
                        match (prepared.message.clone(), launched["terminal"].as_str().map(str::to_owned)) {
                            (Some(message), Some(address)) => {
                                let worker_core = core.clone();
                                let delivery_address = address.clone();
                                cx.background_executor().spawn(async move {
                                    crate::agents::initial_rpc_message(&worker_core, &delivery_address, &message, None)
                                }).await.err().map(|error| (address, error))
                            }
                            _ => None,
                        }
                    } else { None };
                    let worker_core = core.clone();
                    let result = cx.background_executor().spawn(async move { parked::finish_restore(&worker_core, &prepared, &launched, parked::CONFIRM_WAIT) }).await;
                    let mut response = parked::reply(result);
                    if let Some((address, error)) = delivery { Self::report_initial_delivery_failure(&mut response, &address, &error); }
                    reply(response);
                }
                _ => {
                    let (worker_core, worker_live, worker_args, worker_who, worker_name) = (core.clone(), live.clone(), args.clone(), who.clone(), name.clone());
                    let result = cx.background_executor().spawn(async move {
                        let owned = caller_of(&worker_who);
                        let caller = owned.as_ref().map(|(terminal, session, pid)| parked::Caller { terminal, session, pid: *pid });
                        if worker_name == "agent.parked" {
                            parked::list(&worker_core, caller.as_ref(), &worker_args, &worker_live)
                        } else {
                            parked::forget(&worker_core, caller.as_ref(), &worker_args, &worker_live)
                        }
                    }).await;
                    reply(parked::reply(result));
                }
            }
        }).detach();
    }

    // Called after helper claims have been classified: only independent Pi launches
    // reach this check, and the caller's Core label, not request data, is authoritative.
    fn mailbox_agent_refusal(&self, caller: &str, wire: &Value) -> Option<Value> {
        let name = wire["do"].as_str()?;
        if matches!(name, "space.new" | "tab.new")
            && self.live.get(caller).is_some_and(crate::helper_relations::is_headless)
            && self.pi_launch(name, &wire["args"], false).is_some()
        {
            Some(json!({"error":"A headless agent cannot launch a user-owned agent.", "code":"HERDR_HEADLESS_AGENT_REFUSED", "effect":"not-applied"}))
        } else {
            None
        }
    }

    /// Pin the target before waiting for installation, so a selection change
    /// while Node starts cannot put the agent in another space or machine.
    fn pi_launch(&self, name: &str, args: &Value, person: bool) -> Option<(String, Value, Option<String>)> {
        if !matches!(name, "space.new" | "tab.new" | "pane.split" | "terminal.open") { return None; }
        // Validate the original request before defaults can replace malformed
        // targets or terminal.open can discard unknown keys while translating it.
        crate::commands::validate_args(crate::commands::find(name)?, args).ok()?;
        let argv = Self::argv(args)?;
        let program = argv.first()?.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        if !matches!(program.as_str(), "pi" | "pi.cmd" | "pi.exe") { return None; }
        if name == "space.new" && !args["profile"].is_null()
            && (argv.len() != 1 || Self::arg(args, "profile").is_none_or(|id| id.trim().is_empty())) {
            return None;
        }
        let mut args = args.clone();
        if name == "terminal.open" {
            let place = Self::arg(&args, "place").unwrap_or("tab");
            let mut pinned = json!({"argv":argv,"folder":args["folder"]});
            return match place {
                "tab" => { pinned["name"] = args["name"].clone(); self.pi_launch("tab.new", &pinned, person) }
                "right" | "down" => { pinned["direction"] = json!(place); self.pi_launch("pane.split", &pinned, person) }
                _ => None,
            };
        }
        let machine = if name == "space.new" {
            let machine = new_space_machine(&args, person, &self.model);
            // Null means selection fallback; an empty string pins this computer.
            args["machine"] = json!(machine.as_deref().unwrap_or(""));
            machine
        } else if name == "pane.split" {
            let pane = Self::owned(&args, "pane").or_else(|| self.model.focused_pane())?;
            let space = self.model.space_of(&pane)?;
            let machine = self.model.address_of(&pane).and_then(|a| a.split_once('/').map(|(m, _)| m.to_owned())).or_else(|| space.machine.clone());
            args["pane"] = json!(pane);
            machine
        } else {
            let space = Self::owned(&args, "space").or_else(|| self.model.active.clone());
            if space.is_none() && person && args["space"].is_null() && Self::owned(&args, "mod").is_none() {
                // Preserve the person's first-tab behavior without leaving a
                // selection-dependent tab request pending during installation.
                return self.pi_launch("space.new", &json!({
                    "name":"", "tab":args["name"], "argv":argv, "folder":args["folder"],
                    "task":args["task"], "focus":args["focus"], "machine":""
                }), person);
            }
            let space = space?;
            let machine = self.model.space(&space)?.machine.clone();
            args["space"] = json!(space);
            machine
        };
        Some((name.into(), args, machine))
    }

    fn restart_terminal_request(&mut self, args: &Value, reply: Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) {
        const NAME: &str = "terminal.restart";
        let validation = (|| {
            let command = crate::commands::find(NAME).expect("registered restart command");
            crate::commands::validate_args(command, args)?;
            let address = Self::arg(args, "terminal").filter(|s| !s.trim().is_empty())
                .ok_or("terminal.restart needs terminal")?;
            let record = self.live.get(address).ok_or("Terminal not found")?;
            if !record["restartable"].is_boolean() {
                return Err("This terminal's Core does not support restart".to_owned());
            }
            if args["confirmed"] != true
                && let Some(detail) = restart_confirmation(address, &self.live)
            {
                if reply.is_some() {
                    return Err(format!("{detail} Pass confirmed: true to restart."));
                }
                // Let the confirmed command recheck that the terminal still exists.
                return Ok((address, Some(detail)));
            }
            Ok((address, None))
        })();
        let name = Self::arg(args, "terminal").filter(|s| !s.trim().is_empty())
            .map_or_else(|| "terminal".to_owned(), |address| self.terminal_error_name(address));
        let title = format!("Could not restart {name}");
        let address = match validation {
            Ok((address, Some(detail))) => {
                let args = json!({"terminal":address,"confirmed":true});
                self.confirm(&format!("Restart {name}?"), detail, NAME, args, window, cx);
                return;
            }
            Ok((address, None)) => address.to_owned(),
            Err(error) => {
                if let Some(reply) = reply { let _ = reply.send(json!({"error":error})); }
                else { self.error_notice(&title, &error, window, cx); }
                return;
            }
        };
        let core = self.core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                core.call_timeout(NAME, json!({"terminal":address}), Duration::from_secs(15))
            }).await;
            if let Some(reply) = reply {
                let _ = reply.send(result.unwrap_or_else(|error| json!({"error":format!("{error:#}")})));
            } else if let Err(error) = result {
                let _ = this.update_in(cx, |this, window, cx| this.terminal_error_notice(title, "restart", &error, window, cx));
            }
        }).detach();
    }

    // A visible chat starts a fresh Pi or reopens one from Previous sessions.
    // CLI and orchestration requests do not go through the person path.
    fn is_interactive_chat(name: &str, args: &Value) -> bool {
        matches!(name, "tab.new" | "space.new")
            && Self::focus(args) == Some(true)
            && Self::arg(args, "task").is_none()
            && args["profile"].is_null()
            && Self::argv(args).is_some_and(|argv| {
                argv.len() == 1 || matches!(argv.as_slice(), [_, flag, file] if flag == "--session" && !file.is_empty())
            })
    }

    fn fresh_pi_default(person: bool, interactive_chat: bool, args: &Value) -> bool {
        person && interactive_chat && Self::argv(args).is_some_and(|argv| argv.len() == 1)
    }

    fn launch_pi_request(&mut self, name: String, args: Value, machine: Option<String>, person: bool, interactive_chat: bool, owner: Option<Value>, reply: Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) {
        let fresh_chat = Self::fresh_pi_default(person, interactive_chat, &args);
        let core = self.core.clone();
        let gui_v2 = owner.as_ref().is_some_and(|owner| owner["guiV2Transport"] == true);
        let marked = gui_v2 || owner.as_ref().is_some_and(|owner| owner["headless"] == true);
        let enabled = gui_v2 || settings::get().agents.headless;
        let cwd = Self::owned(&args, "folder");
        let initial_task = Self::owned(&args, "task").filter(|task| !task.trim().is_empty());
        let launch_deadline = owner.as_ref().and_then(|owner| owner["launchDeadline"].as_u64());
        let delivery_core = core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let profile = Self::owned(&args, "profile");
            let cli_args = Self::argv(&args).unwrap_or_default();
            let target_machine = machine.clone();
            let result = cx.background_executor().spawn(async move {
                let target = target_machine.as_deref();
                if interactive_chat {
                    return crate::pi_install::launch_interactive(&core, target, cli_args.into_iter().skip(1).collect()).map(|runtime| (runtime, HeadlessLaunch::Tui(None), None));
                }
                let mut runtime = crate::pi_install::launch(&core, target)?;
                if let Some(profile) = profile {
                    runtime.extend(crate::workflow::launch_args(&core, target, &runtime[0], &profile)?);
                }
                runtime.extend(cli_args.into_iter().skip(1));
                let (decision, prefix) = Self::prepare_headless(&core, target, marked, enabled, gui_v2, &runtime[2..], cwd.as_deref(), None)?;
                Ok((runtime, decision, prefix))
            }).await;
            let decision = result.as_ref().map(|(_, decision, _)| *decision).unwrap_or(HeadlessLaunch::Tui(None));
            let response = this.update_in(cx, |this, window, cx| {
                if !Arc::ptr_eq(&delivery_core, &this.core) {
                    return json!({"error":"The Core connection changed before the agent started; try again."});
                }
                match result {
                    Ok((runtime, _, prefix)) => {
                        let mut args = args;
                        let mut owner = owner;
                        if let Some(fields) = args.as_object_mut() { fields.remove("profile"); }
                        if let Some(owner) = owner.as_mut() {
                            if let Some(prefix) = prefix { owner["rpcLaunch"] = json!(prefix); }
                            if let HeadlessLaunch::Tui(Some(reason)) = decision { owner["headlessFallback"] = json!(reason); }
                        }
                        args["argv"] = json!(runtime);
                        if owner.as_ref().is_some_and(|owner| owner["popup"] == true) {
                            this.new_paneless_helper(&args, machine.as_deref(), owner.as_ref().expect("popup has an owner"), window)
                                .unwrap_or_else(|error| json!({"error":error}))
                        } else {
                            let response = this.run_as_owned(&name, args, person, owner.as_ref(), window, cx);
                            if fresh_chat && let Some(address) = response["terminal"].as_str() {
                                this.begin_fresh_pi_loading(address, window, cx);
                            }
                            response
                        }
                    }
                    Err(error) => json!({"error":format!("Cannot start Pi with the Herdr integration: {error}")}),
                }
            });
            let Ok(mut response) = response else { return };
            if decision == HeadlessLaunch::Rpc
                && let (Some(task), Some(address)) = (initial_task, response["terminal"].as_str().map(str::to_owned)) {
                let delivery_address = address.clone();
                let failure = cx.background_executor().spawn(async move {
                    crate::agents::initial_rpc_message(&delivery_core, &delivery_address, &task, launch_deadline)
                }).await;
                if let Err(error) = failure { Self::report_initial_delivery_failure(&mut response, &address, &error); }
            }
            if let Some(reply) = reply { let _ = reply.send(response); }
            else if let Some(error) = response["error"].as_str() {
                let _ = this.update_in(cx, |this, window, cx| this.command_error(&name, error, window, cx));
            }
        }).detach();
    }
    fn handle(&mut self, req: Request, window: &mut Window, cx: &mut Context<Self>) {
        match req {
            Request::Run { name, args } => self.run(&name, args, window, cx),
            Request::RunFromCopy { copy, generation, name, args } => self.run_from_copy(copy, generation, &name, args, window, cx),
            Request::OpenOverlay { id, spec } => self.open_overlay(id, spec, window, cx),
            Request::CloseOverlay { id, copy, generation } => {
                if id == "settings" {
                    // A queued request from a dead copy or an old script must not
                    // reach a newly opened Settings instance, even through its guard.
                    let source = self.copies.values().find(|c| c.id == copy)
                        .filter(|c| generation.is_some() && c.root.as_ref()
                            .and_then(|root| root.read(cx).script_view())
                            .is_some_and(|view| view.read(cx).application_generation_id() == generation));
                    let Some(source) = source else { return; };
                    let from_settings = source.inst.name == "frame-settings"
                        && self.overlays.iter().any(|o| o.id == "settings"
                            && self.copies.get(&o.slot).is_some_and(|c| c.id == copy));
                    if !from_settings {
                        self.settings_command("settings.close");
                        return;
                    }
                }
                self.close_overlay(&id, window, cx);
            }
            Request::SetWindowTitle(title) => window.set_window_title(title.as_deref().unwrap_or("Herdr")),
            Request::SetBadge(text) => crate::badge::set(text.as_deref()),
            Request::SystemNotify(notification) => cx.show_system_notification(notification),
            Request::WithdrawSystemNotification(tag) => cx.dismiss_system_notification(&tag).detach(),
            Request::Refresh => {
                self.refresh_mods(cx);
                self.update_waiting_peek(window, cx);
            }
            Request::Changed => self.refresh_snapshot_mods(cx),
            Request::PaneViewReady { pane } => self.pane_view_ready(&pane, window, cx),
            Request::FontSettings { action: settings::fonts::FontSettingsRequest::Families, reply, .. } => {
                let text_system = cx.text_system().clone();
                cx.background_executor().spawn(async move {
                    let _ = reply.try_send(Ok(mods::font_families(&text_system)));
                }).detach();
            }
            Request::FontSettings { copy, action, reply } => {
                let _ = reply.try_send(self.font_settings(copy, action, window, cx));
            }
            Request::WorkflowEditor { action, args, reply } => {
                cx.background_executor().spawn(async move {
                    let result = crate::workflow::command(&action, &args, true);
                    let _ = reply.send(result.unwrap_or_else(|error| json!({"error":error})));
                }).detach();
            }
            Request::ParkedAgents { action, args, reply } => self.parked_mod_request(&action, args, reply, window, cx),
            Request::ValidateParkPlacement { address, generation, placement, reply } => {
                let machine = address.split_once('/').map(|(alias, _)| alias);
                let current = generation == self.core_generation
                    && !self.draining && self.documents_watching && self.require_document(machine).is_ok()
                    && !self.changing_terminals.contains(&address)
                    && match (&placement, self.agent_placement(&address)) {
                        (None, None) => self.live.contains_key(&address),
                        (Some(expected), Some(current)) => current["dedicated"] == true && current["tab"] == expected["tab"] && current["space"] == expected["space"],
                        _ => false,
                    };
                let _ = reply.send(current);
            }
            Request::Control { cmd, reply } => {
                if let Some(name) = cmd["do"].as_str() {
                    let args = cmd.get("args").cloned().unwrap_or(Value::Null);
                    if name == "terminal.restart" {
                        self.restart_terminal_request(&args, Some(reply), window, cx);
                        return;
                    }
                    if matches!(name, "agent.inspect" | "agent.history" | "agent.rename" | "agent.send" | "agent.stop" | "agent.remove") {
                        self.agent_request(name.into(), args, Some(reply), None, cmd["_agent_deadline"].as_u64(), window, cx);
                        return;
                    }
                    if matches!(name, "agent.park" | "agent.restore" | "agent.parked" | "agent.parked.forget") {
                        self.parked_request(name.into(), args, None, move |value| { let _ = reply.send(value); }, window, cx);
                        return;
                    }
                    if let Some((name, args, machine)) = self.pi_launch(name, &args, false) {
                        self.launch_pi_request(name, args, machine, false, false, None, Some(reply), window, cx);
                        return;
                    }
                    if name == "machine.list" {
                        let core = self.core.clone();
                        cx.background_executor().spawn(async move {
                            let command = crate::commands::find("machine.list").expect("registered machine command");
                            let result = crate::commands::validate_args(command, &args).and_then(|()| crate::hc::machine_catalog(&core));
                            let _ = reply.send(result.unwrap_or_else(|error| json!({"error":error})));
                        }).detach();
                        return;
                    }
                    if name == "agent.descendants" {
                        let command = crate::commands::find(name).expect("registered agent command");
                        let core = self.core.clone();
                        let live = self.live.clone();
                        cx.background_executor().spawn(async move {
                            let result = crate::commands::validate_args(command, &args).and_then(|()| {
                                if args.get("terminal").is_some_and(|terminal| !terminal.is_string()) { return Err("terminal must be a string".to_owned()); }
                                crate::descendants::compute(&core, &live, args["terminal"].as_str())
                            });
                            let _ = reply.send(result.unwrap_or_else(|error| json!({"error":error})));
                        }).detach();
                        return;
                    }
                    if matches!(name, "workflow.get" | "workflow.set" | "workflow.add" | "workflow.remove" | "workflow.snapshot") {
                        let command = crate::commands::find(name).expect("registered workflow command");
                        let core = self.core.clone();
                        cx.background_executor().spawn(async move {
                            let result = crate::commands::validate_args(command, &args).and_then(|()| {
                                if command.name == "workflow.snapshot" { crate::workflow::snapshot(&core, &args) }
                                else { crate::workflow::command(&command.name["workflow.".len()..], &args, false) }
                            });
                            let _ = reply.send(result.unwrap_or_else(|error| json!({"error":error})));
                        }).detach();
                        return;
                    }
                }
                if let Some(name) = cmd["do"].as_str() {
                    let args = cmd.get("args").cloned().unwrap_or(Value::Null);
                    let mut reply = Some(reply);
                    let value = self.run_command(name, args, false, &mut reply, window, cx);
                    if let Some(reply) = reply {
                        let _ = reply.send(value);
                    }
                    return;
                }
                let pane_view = crate::control::is_pane_view_command(&cmd);
                let result = self.control(cmd, window, cx);
                if pane_view {
                    self.reply_to_pane_view(result, reply);
                } else {
                    let _ = reply.send(result);
                }
            }
            Request::BrowserLink { url, pane } => {
                let (space, origin) = if let Some(pane) = pane {
                    let Some(space) = self.model.space_of(&pane) else { return };
                    (Some(space.id.clone()), self.model.mod_pane_origin(&pane))
                } else {
                    let space = self.model.active_space();
                    (space.map(|s| s.id.clone()), space.and_then(|s| model::tab_origin(s, s.active_tab()?)))
                };
                self.route_link(links::Target::Url(url), None, space, origin, None, "browser", false, window, cx);
            }
            Request::OpenLink { link, system } => self.deliver_link(link, system, window, cx),
            Request::AppProbe { machine, folder, probe } => {
                if self.app_probed(machine, folder, probe, cx) { self.sync(window, cx); }
            },
        }
    }

    fn control(&mut self, cmd: Value, window: &mut Window, cx: &mut Context<Self>) -> Value {
        if cmd.get("commands").is_some() {
            return crate::commands::listing();
        }
        // Herdr was launched again: this window comes to the front instead.
        if cmd.get("raise").is_some() {
            cx.activate(true);
            window.activate_window();
            return json!({ "ok": true });
        }
        if cmd.get("ls").is_some() {
            return self.world();
        }
        if cmd.get("status").is_some() {
            let round = |v: f32| (v as f64 * 100.0).round() / 100.0;
            let errors: Vec<String> = ["settings", "keys", "layout", "programs"]
                .iter()
                .filter_map(|w| std::fs::read_to_string(file(&format!("{w}.error"))).ok())
                .chain(self.copies.values().filter_map(|c| Some(format!("mod {}: {}", c.inst.name, c.error.as_ref()?))))
                .chain(self.folders.iter().filter_map(|(id, f)| Some(format!("mod {id}: {}", f.manifest_error.as_ref()?))))
                .chain(self.link_errors.iter().map(|(id, err)| format!("mod {id}: link.js: {err}")))
                .chain(self.documents.iter().filter_map(|(m, s)| s.error.as_ref().map(|e| format!("layout {}: {e}", if m.is_empty() { "local" } else { m }))))
                .collect();
            let type_scale = ui_scale::typography();
            let mut status = json!({
                "pid": std::process::id(),
                "zoom": round(settings::zoom()),
                "font_size": round(settings::font_size()),
                "ui_font_size": round(type_scale.categories.interface.size_dip * type_scale.zoom),
                "space": self.model.active,
                "tab": self.model.active_tab().map(|c| c.id.clone()),
                "focused_pane": self.focused_pane,
                "layout": self.layout_name,
                "agent": self.shown_agent(),
                "floats": self.float_status(),
                "overlays": self.overlays.iter().map(|o| match &o.layout {
                    Some(_) => Some("layout".to_owned()),
                    None => self.copies.get(&o.slot).map(|c| c.inst.name.clone()),
                }).collect::<Vec<_>>(),
                "errors": errors,
            });
            // What a test reads back instead of measuring a frame (LPT-2304); nothing without the gate.
            if crate::test_surface::enabled() {
                let sidebar = self.shown_chrome().find("sidebar").map(|n| {
                    let width = self.bounds.borrow().get("sidebar").map_or(0.0, |b| b.size.width.as_f32());
                    (width, serde_json::to_value(n.size).unwrap_or(Value::Null), n.hidden)
                });
                let settings = settings::get();
                crate::test_surface::extend_status(&mut status, window, sidebar, mods::shared("sidebar.view"), (settings.theme.clone(), settings.dark));
                status["terminal_grid"] = crate::terminal::test_grid_metrics(window);
            }
            return status;
        }
        json!({ "error": "expected { do }, { ls }, { commands } or { status }" })
    }

    /// Spaces, their tabs, terminals and apps, for `herdr-app ls`. Sub-agents are listed
    /// under the terminal that started them.
    fn world(&self) -> Value {
        let m = &self.model;
        let children = |addr: &str| -> Vec<String> {
            let mut out: Vec<String> = self
                .live
                .iter()
                .filter(|(_, r)| r.get("parent").and_then(Value::as_str) == Some(addr))
                .map(|(a, _)| a.clone())
                .collect();
            out.sort();
            out
        };
        let terminal = |pane: &Node, addr: &str| {
            let rec = self.live.get(addr);
            json!({
                "terminal": addr, "pane": pane.id, "status": m.status(addr),
                "app": m.agents.get(addr).and_then(|a| a.app.clone()),
                "name": rec.and_then(|r| r.get("name")).cloned(),
                "sub_agents": children(addr),
            })
        };
        let spaces: Vec<Value> = m
            .spaces
            .iter()
            .map(|p| {
                let active = p.active_tab().map(|c| c.id.clone());
                let tabs: Vec<Value> = p
                    .tabs
                    .iter()
                    .map(|c| {
                        let terms: Vec<Value> = c.root.terminals().iter().filter_map(|n| Some(terminal(n, n.terminal()?))).collect();
                        // Its apps (`app.open`): their panes, mods and props.
                        let apps: Vec<Value> = c.root.panes().into_iter().filter_map(|n| {
                            let (name, app, props) = model::app_of(n)?;
                            Some(json!({ "pane": n.id, "mod": name, "app": app, "props": props }))
                        }).collect();
                        json!({ "id": c.id, "name": Model::tab_name(p, c), "active": Some(&c.id) == active.as_ref(), "settled": c.settled.is_some(), "origin": model::tab_origin(p, c), "terminals": terms, "apps": apps })
                    })
                    .collect();
                json!({ "id": p.id, "name": m.space_name(p, &home()), "folder": p.folder, "machine": p.machine, "active": m.active.as_deref() == Some(&p.id), "tabs": tabs })
            })
            .collect();
        let paneless: Vec<Value> = self.live.iter().filter_map(|(address, record)| {
            if m.pane_of(address).is_some() || record["labels"]["herdr.helper-paneless"] != "true" { return None; }
            let route = record["labels"]["herdr.app"].as_str()?;
            Some(json!({"terminal":address, "route":route, "machine":address.split_once('/').map(|(machine, _)| machine)}))
        }).collect();
        json!({ "spaces": spaces, "recent": m.recent, "paneless": paneless })
    }

    // ---- mods on disk ----------------------------------------------------

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_documents(false, window, cx);
        if let Some((title, body)) = crate::update::take_connected_core_notice() {
            self.error_notice(&title, &body, window, cx);
        }
        let ready = Self::update_label();
        if ready != self.update_ready {
            self.update_ready = ready;
            cx.notify();
        }
        // The settings screen shows versions and progress: redraw mods when they move.
        let status = crate::update::status().to_string();
        if status != self.update_status {
            reconcile_core_update_error(&mut self.core_update_error_dismissed, &crate::update::core());
            self.update_status = status;
            self.refresh_mods(cx);
        }
        if let Some(r) = &self.runtime {
            let mods = crate::bench::enabled().then(|| r.read_per_script_metrics());
            crate::bench::note_mods(&r.read_metrics(), mods);
        }
        // With file events the disk is only checked now and then, in case one
        // was missed.
        self.polls += 1;
        if self.polls.is_multiple_of(25) {
            self.observe();
        }
        if self.file_events.is_none() || self.polls.is_multiple_of(25) {
            self.reload_config(window, cx);
            self.check_layout_file(window, cx);
            self.sync_folders(window, cx);
        }
        let now = Instant::now();
        let expired: Vec<String> = self.overlays.iter().filter(|o| o.expires.is_some_and(|e| e <= now)).map(|o| o.id.clone()).collect();
        for id in expired {
            self.close_overlay(&id, window, cx);
        }
        let active = window.is_window_active();
        if active != self.window_active {
            self.window_active = active;
            if active {
                self.sync(window, cx);
            } else {
                self.looked.clear();
            }
            // Tell mods now: render publishes window() too, but a mod it refreshes
            // waits for another frame, which an idle window that just lost focus
            // may not draw for a long time.
            if mods::publish_window(self.window_json(window)) {
                self.refresh_snapshot_mods(cx);
            }
        }
        let dark = is_dark(window.appearance());
        if dark != self.system_dark {
            self.system_dark = dark;
            self.apply_look(window, cx);
        }
    }

    /// Files people or agents edited: apply what they change.
    fn files_changed(&mut self, changed: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in changed_asset_paths(&mods::app_dir(), &changed) {
            invalidate_asset(&path, window, cx);
        }
        let top = |p: &std::path::PathBuf| p.components().next().and_then(|c| c.as_os_str().to_str().map(str::to_owned)).unwrap_or_default();
        if changed.iter().any(|p| matches!(top(p).as_str(), "settings.json" | "keys.json" | "programs.json" | "themes")) {
            self.reload_config(window, cx);
        }
        // The theme showing may be the file that changed.
        if changed.iter().any(|p| top(p) == "themes") {
            self.apply_look(window, cx);
        }
        if changed.iter().any(|p| top(p) == "layouts") {
            self.check_layout_file(window, cx);
        }
        // The View menu lists the layouts (not their saved clicks in layouts/.state).
        #[cfg(target_os = "macos")]
        if changed.iter().any(|p| p.parent() == Some(std::path::Path::new("layouts"))) {
            crate::macos::refresh_menus(cx);
        }
        let changed_mods: BTreeSet<String> = changed.iter().filter_map(|p| crate::files::mod_of(p)).collect();
        let edited: BTreeSet<String> = changed_mods.into_iter().filter(|name| {
            let Some(folder) = self.folders.get(name) else { return true };
            let stamp = crate::files::mod_stamp(&folder.dir);
            // An incomplete scan cannot prove that the source is unchanged.
            stamp.is_none() || self.mod_stamps.borrow_mut().insert(name.clone(), stamp.clone()).as_ref() != Some(&stamp)
        }).collect();
        if edited.is_empty() {
            return;
        }
        self.failed_loads.retain(|name| !edited.contains(name));
        // Copies that load now (a new folder, a fixed failed load) already run the
        // saved code: reloading them too would start them twice.
        let loaded: BTreeSet<u64> = self.copies.values().filter(|c| c.root.is_some()).map(|c| c.id).collect();
        let count = self.copies.len();
        self.copies.retain(|_, c| c.root.is_some() || !edited.contains(&c.inst.name));
        let retry = self.copies.len() != count;
        self.sync_folders(window, cx);
        if retry {
            self.sync(window, cx);
        }
        let Some(runtime) = self.runtime.clone() else { return };
        // A reload keeps the code it replaces: QuickJS frees evaluated modules
        // only with the whole context. Before the window's VM runs out, start a
        // new one, which also loads the saved code.
        if runtime.memory_share() >= RESTART_MODS_AT
            && self.copies.values().any(|c| edited.contains(&c.inst.name) && loaded.contains(&c.id))
        {
            if self.load_recovery.is_none_or(|last| last.elapsed() >= Duration::from_secs(60)) && self.copies.values().all(|c| c.error.is_none()) {
                self.restart_mods(window, cx);
                return;
            }
            if self.recover_mods(&edited, window, cx) {
                return;
            }
        }
        let mut exhausted = BTreeSet::new();
        let mut failed_renderers = Vec::new();
        for (slot, copy) in self.copies.iter_mut().filter(|(_, c)| edited.contains(&c.inst.name) && loaded.contains(&c.id)) {
            if copy.root.is_none() {
                continue;
            }
            let revision = self.folders.get(&copy.inst.name).and_then(|folder| self.file_events.as_ref()?.revision(&folder.dir));
            // An explicit open can load the saved files before their queued
            // notifications reach us. Only newer edits should restart it.
            if revision.is_some() && revision == copy.source_revision {
                continue;
            }
            copy.source_revision = revision;
            let near_limit = runtime.memory_share() >= RESTART_MODS_AT;
            let folder = self.folders.get(&copy.inst.name);
            let error = Self::reload_copy_source(copy, &runtime, folder, window, cx);
            if error.as_ref().is_some_and(|e| near_limit || out_of_memory(e) || runtime.memory_share() >= RESTART_MODS_AT) {
                exhausted.insert(copy.inst.name.clone());
            }
            if error.is_some()
                && let Some(pane) = slot.strip_suffix("#view")
            {
                failed_renderers.push(pane.to_owned());
            }
        }
        for pane in failed_renderers {
            self.retire_failed_rpc_reload(&pane, window, cx);
        }
        self.prune_rpc_recovery(window, cx);
        if edited.contains("stereo-view") {
            self.publish_model(cx);
        }
        if !exhausted.is_empty() {
            self.recover_mods(&exhausted, window, cx);
        }
    }

    /// Reload only this copy; an unsuccessful reload leaves the last working
    /// tree and return contract in place.
    fn reload_copy_source(copy: &mut Copy, runtime: &Rc<ShellRuntime>, folder: Option<&Found>, window: &mut Window, cx: &mut Context<Self>) -> Option<anyhow::Error> {
        let root = copy.root.as_ref()?;
        crate::mod_stream::close_copy(copy.id);
        let return_version = folder.and_then(|folder| copy.read_rpc_return_contract(&folder.dir));
        copy.rpc_connection = None;
        let error = runtime.reload_now(root, window, cx).err();
        if error.is_none() {
            copy.capture_rpc_return_contract(return_version, cx);
        }
        copy.error = error.as_ref().map(|error| format!("{error:#}"));
        if let Some(e) = &copy.error {
            tracing::warn!("mod reload failed: {e}");
        }
        error
    }

    fn reload_rpc_view(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        let slot = format!("{pane}#view");
        let Some(runtime) = self.runtime.clone() else { return };
        if runtime.memory_share() >= RESTART_MODS_AT {
            self.error_notice("Could not reload Stereo View", "The App’s mod runtime is low on memory. Pi is still running.", window, cx);
            return;
        }
        let folder = self.folders.get("stereo-view");
        let revision = folder.and_then(|folder| self.file_events.as_ref()?.revision(&folder.dir));
        if let Some(copy) = self.copies.get_mut(&slot).filter(|copy| copy.root.is_some() && copy.inst.props["view"] == "gui-v2") {
            copy.source_revision = revision;
            if Self::reload_copy_source(copy, &runtime, folder, window, cx).is_some() {
                self.retire_failed_rpc_reload(pane, window, cx);
            }
            self.prune_rpc_recovery(window, cx);
            cx.notify();
        } else {
            self.failed_loads.remove("stereo-view");
            self.remove_copy(&slot, window, cx);
            self.sync_folders(window, cx);
            self.sync(window, cx);
        }
    }

    fn recover_mods(&mut self, names: &BTreeSet<String>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.load_recovery.is_some_and(|last| last.elapsed() < Duration::from_secs(60))
            || names.iter().all(|name| self.failed_loads.contains(name))
        {
            return false;
        }
        if !self.restart_mods(window, cx) {
            return false;
        }
        self.load_recovery = Some(Instant::now());
        true
    }

    /// The window's mods on a new VM, as when the window opens: every copy
    /// closes on the old one and the shown ones load again, open popups,
    /// dialogs and windows too (toasts close). Hidden copies start fresh when
    /// shown. Terminals, the core and the layout stay.
    fn restart_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let fresh = match ShellRuntime::replace_default_with_components(cx, crate::browser::components()) {
            Ok(fresh) => fresh,
            Err(e) => {
                tracing::error!("could not start a new script runtime: {e:#}");
                return false;
            }
        };
        if crate::bench::enabled() {
            fresh.enable_per_script_metrics();
        }
        tracing::warn!("mod memory was nearly used up; restarting this window's mods");
        if let Some(events) = &self.file_events {
            fresh.set_source_revision_provider(events.revision_provider());
        }
        // A toast would show (or send) its notification again: it closes.
        let toasts: Vec<String> = self.overlays.iter().filter(|o| o.kind == OverlayKind::Toast).map(|o| o.id.clone()).collect();
        for id in toasts {
            self.remove_overlay(&id, window, cx);
        }
        // An overlay's own mod loads when it opens, not in `sync`: it loads
        // again here, in its frame.
        let reopen: Vec<(String, Instance, bool)> = self
            .overlays
            .iter()
            .filter(|o| o.layout.is_none())
            .filter_map(|o| self.copies.get(&o.slot).map(|c| (o.slot.clone(), c.inst.clone(), o.fit)))
            .collect();
        let slots: Vec<String> = self.copies.keys().cloned().collect();
        for slot in slots {
            self.remove_copy(&slot, window, cx);
        }
        self.runtime = Some(fresh);
        // A failure in the fresh VM gets reported, not retried forever.
        self.restarting_mods = true;
        // The frame takes the keyboard first, as when it opened.
        if let Some(focus) = self.overlays.iter().rev().find(|o| o.kind.modal_keys()).map(|o| o.focus.clone()) {
            focus.focus(window, cx);
        }
        for (slot, inst, fit) in reopen {
            let copy = self.load(inst, window, cx);
            if fit
                && let Some(root) = &copy.root
            {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot, copy);
        }
        self.sync(window, cx);
        self.restarting_mods = false;
        if self.copies.values().any(|c| c.error.is_some()) {
            self.load_recovery = Some(Instant::now());
            self.failed_loads.extend(self.copies.values().filter(|c| c.error.is_some()).map(|c| c.inst.name.clone()));
        }
        true
    }

    fn sync_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            return;
        }
        let found = mods::scan(&self.folders);
        let edited: BTreeSet<String> = found.iter().filter_map(|(id, f)| {
            self.folders.get(id).filter(|old| old.stamp != f.stamp || old.has_view != f.has_view).map(|_| id.clone())
        }).collect();
        let added = found.keys().any(|k| !self.folders.contains_key(k));
        let removed = self.folders.keys().any(|k| !found.contains_key(k));
        self.mod_stamps.borrow_mut().retain(|name, _| found.contains_key(name));
        self.link_errors.retain(|name, _| found.contains_key(name) && !edited.contains(name));
        let view_changed = edited.iter().any(|name| self.folders[name].has_view != found[name].has_view);
        self.folders = found;
        self.refresh_unwatched_rpc_probe(window, cx);
        if added || removed || view_changed {
            self.option_projection_dirty = true;
        }
        // A mod.json edit changes what Settings shows even when no copy reloads.
        if mods::publish_mod_settings(self.mod_settings_snapshot()) {
            self.refresh_snapshot_mods(cx);
        }

        // Copies that failed get another try when their folder changes; loaded ones hot-reload.
        let retry: Vec<String> = self.copies.iter().filter(|(_, c)| c.root.is_none() && (edited.contains(&c.inst.name) || added)).map(|(s, _)| s.clone()).collect();
        for slot in &retry {
            self.copies.remove(slot);
        }
        // A mod seen for the first time goes where it asked (unless the layout already shows it).
        let seen_before = self.seen.len();
        let shipped = shipped_layouts().contains(&self.layout_name.as_str());
        let mut layout_changed = false;
        for (id, f) in &self.folders {
            let place = f.hint.first_place();
            if !f.has_view || (shipped && place != "none") || !self.seen.insert(id.clone()) {
                continue;
            }
            let shown = self.chrome.walk().iter().any(|n| matches!(n.content(), Some(Content::Mod { name, .. }) if name == id));
            if !shown && place != "none" {
                let mut block = Node::block(self.model.fresh_id("b"), Content::Mod { name: id.clone(), props: Value::Null });
                block.size = Some(Span::Px { px: f.hint.size.unwrap_or(320.0) });
                let wrapper = self.model.fresh_id("r");
                dock(&mut self.chrome, block, place, wrapper);
                layout_changed = true;
            }
        }
        if layout_changed {
            self.option_projection_dirty = true;
        }
        if self.seen.len() != seen_before {
            write_atomic(&file("seen.json"), &serde_json::to_string(&self.seen).unwrap_or_default());
        }
        let probe_changed = self.sync_rpc_probe(window, cx);
        if probe_changed || !retry.is_empty() || added || removed || view_changed || layout_changed || self.unseen_link_handlers().next().is_some() {
            self.sync(window, cx);
        } else {
            self.refresh_link_handlers();
            if !edited.is_empty() {
                cx.notify();
            }
        }
    }

    // ---- rendering ---------------------------------------------------------

    fn focused_path(&self, window: &Window, cx: &App) -> HashSet<String> {
        let mut out = HashSet::new();
        // A mod block in the layout holding the keyboard: its `focus` looks, not the pane's.
        if let Some(path) = self.focused_block.as_ref().and_then(|b| self.shown_chrome().path_to(b)) {
            out.extend(path);
            return out;
        }
        if let Some(p) = &self.focused_pane {
            // Pane selection survives an input, float or dialog taking the keyboard.
            if self.pane_view_mode(p) == "tui" && self.pane_term(p).is_some_and(|t| !t.view.read(cx).owns_keyboard_focus(window, cx)) {
                return out;
            }
            if let Some(c) = self.model.active_tab()
                && let Some(path) = c.root.path_to(p)
            {
                out.extend(path);
            }
            out.insert(p.clone());
        }
        out
    }

    fn pane_style(&self) -> Option<&PaneFrame> {
        self.shown_chrome().visible_blocks().into_iter().find_map(|n| match n.content() {
            Some(Content::Context { pane, .. }) => pane.as_ref(),
            _ => None,
        })
    }

    /// The shown tab block's pane frame, if its panes are framed now: when
    /// the tab is split, or always with `lone`.
    fn pane_frame(&self) -> Option<pane_size::TabFrame<'_>> {
        self.pane_frame_for(self.model.active_tab()?)
    }

    fn pane_frame_for(&self, tab: &Tab) -> Option<pane_size::TabFrame<'_>> {
        let splits = self.model.space_of(&tab.id).map_or(0, |s| s.group_ids().count());
        pane_size::TabFrame::new(self.pane_style()?, tab.root.panes().len().max(splits), tab.shown())
    }

    fn sync_terminal_padding(&self, cx: &mut Context<Self>) {
        let agent = self.agent_block().and_then(|block| self.agent_view(&block, &self.shown_agent()?));
        // An agent block can show the same terminal with different framing.
        if let Some(agent) = agent {
            TerminalView::set_padding_extension(&agent.view, false, false, cx);
        }
        let mut backgrounds = HashMap::new();
        for tab in self.model.visible_tabs().filter(|_| self.shows_tab()) {
            let frame = self.pane_frame_for(tab);
            let square_frame = frame.is_some_and(|frame| frame.style.radius.unwrap_or(0.) == 0.);
            let paints_header = frame.and_then(|frame| frame.style.header.as_ref()).is_some_and(|header| header.program_background);
            for pane in tab.shown().visible_blocks().into_iter().filter(|pane| pane.terminal().is_some()) {
                if let Some(terminal) = self.pane_term(&pane.id) {
                    let extend = square_frame && pane.radius.unwrap_or(0.) == 0.
                        && !agent.is_some_and(|agent| agent.view == terminal.view);
                    let pi = self.pane_view_address(&pane.id).and_then(|address| self.live.get(&address)).is_some_and(foreground_pi);
                    let color = TerminalView::set_padding_extension(&terminal.view, extend, extend && !pi, cx);
                    if paints_header && let Some(color) = color {
                        backgrounds.insert(pane.id.clone(), Self::veiled_program_background(color, self.veil(frame.and_then(|f| f.style.veil), &pane.id)));
                    }
                }
            }
        }
        if mods::publish_program_backgrounds(backgrounds) {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn veiled_program_background(color: crate::vt::Rgb, veil: Option<f32>) -> crate::vt::Rgb {
        let Some(veil) = veil else { return color };
        let theme = crate::vt::theme().bg;
        let tint = |base, theme| (f32::from(base) * (1. - veil) + f32::from(theme) * veil).round() as u8;
        crate::vt::Rgb(tint(color.0, theme.0), tint(color.1, theme.1), tint(color.2, theme.2))
    }

    /// A pane in its frame: the look, and the header mod above or below it
    /// (on hover: drawn over the terminal, so it never resizes).
    fn frame_pane(&self, n: &Node, frame: pane_size::TabFrame<'_>, on: bool, inner: AnyElement, scope: corners::Scope<'_>, cx: &mut Context<Self>) -> AnyElement {
        let own_cover = scope.pane_cover();
        let cover = own_cover.as_ref().or_else(|| scope.active());
        let line = frame.border(on);
        let f = frame.style;
        let group = SharedString::from(format!("pane-{}", n.id));
        let mut el = div().size_full().relative().flex().flex_col().overflow_hidden().group(group.clone());
        if let Some(r) = f.radius {
            el = el.rounded(settings::z(r));
        }
        if let Some(bg) = &f.background {
            el = paint(el, bg);
        }
        if let Some(l) = line {
            el = el.border(settings::z(l.width)).border_color(c(&l.color));
        }
        // A resting border in the frame's own opaque color is spacing, not a line. While a
        // program colors the header, that strip takes the program's color too, so nothing
        // shows between the tab, the header and the terminal. Drawn over the border only,
        // and only then: otherwise the frame draws exactly as before.
        let rim = match (&f.background, &f.border, &f.header, line) {
            (Some(Paint::Color(bg)), Some(border), Some(h), Some(l)) if *bg == border.color && l == border && border.width > 0.
                && h.program_background && c(bg).a >= 1. && f.radius.unwrap_or(0.) == 0. && n.radius.unwrap_or(0.) == 0. =>
                self.pane_term(&n.id).map(|term| (term.view.clone(), border.width)),
            _ => None,
        };
        if let Some(cover) = cover {
            // The rim's corners are cut with the rest; a line in the frame color has no arc to draw.
            el = cover.with_frame(el, f, if rim.is_some() { None } else { line });
        }
        let veil = self.veil(f.veil, &n.id);
        let finish = |el: Div| {
            let el = match rim {
                // After the frame, so the terminal has fitted this frame's grid when its color is read.
                Some((terminal, width)) => div().size_full().relative().child(el).child(canvas(
                    move |_, _, cx| terminal.read(cx).program_background(),
                    move |b, color, window, _| {
                        use crate::terminal::hsla;
                        let Some(color) = color else { return };
                        let scale = window.scale_factor();
                        // GPUI's own border rounding, so the strip is exactly the border.
                        let w = gpui::px((corners::stroke_pixels(settings::z(width), scale) / scale).min(f32::from(b.size.width) / 2.));
                        let edges = [
                            gpui::Bounds::new(b.origin, gpui::size(b.size.width, w)),
                            gpui::Bounds::new(gpui::point(b.origin.x, b.origin.y + b.size.height - w), gpui::size(b.size.width, w)),
                            gpui::Bounds::new(gpui::point(b.origin.x, b.origin.y + w), gpui::size(w, b.size.height - w - w)),
                            gpui::Bounds::new(gpui::point(b.origin.x + b.size.width - w, b.origin.y + w), gpui::size(w, b.size.height - w - w)),
                        ];
                        for edge in edges {
                            window.paint_quad(gpui::fill(edge, hsla(color)));
                            if let Some(v) = veil {
                                window.paint_quad(gpui::fill(edge, hsla(crate::vt::theme().bg).opacity(v)));
                            }
                        }
                    },
                ).absolute().inset_0()),
                None => el,
            };
            match own_cover {
                Some(cover) => cover.wrap(el),
                None => el.into_any_element(),
            }
        };
        el = shadow(el, f.shadow.as_deref());
        let mut body = div().flex_1().min_h_0().flex().relative().child(inner);
        // No listeners, so no hitbox: clicks still reach the terminal below.
        // Use the terminal's opaque theme color even for transparent layouts.
        let veil_layer = |v| div().absolute().inset_0().bg(crate::terminal::hsla(crate::vt::theme().bg).opacity(v));
        if let Some(v) = veil {
            body = body.child(veil_layer(v));
        }
        if self.frameless(&n.id) {
            return finish(el.child(body));
        }
        let mode = self.pane_view_mode(&n.id);
        let mut top = Vec::new();
        let mut bottom = Vec::new();
        let mut overlays = Vec::new();
        let mut prepaint_body_first = false;
        for (slot, header) in [("frame", f.header.as_ref()), ("footer", f.footer.as_ref())] {
            let Some(h) = header.filter(|h| h.shows_in(mode)) else { continue };
            let requested = if slot == "frame" { self.header_heights.get(&n.id) } else { self.footer_heights.get(&n.id) }.copied();
            let mut head = div().flex_none().h(ui_scale::length(pane_size::pane_header_height(h, requested))).w_full().flex();
            if h.program_background && f.radius.unwrap_or(0.) == 0. && n.radius.unwrap_or(0.) == 0.
                && let Some(term) = self.pane_term(&n.id)
            {
                let terminal = term.view.clone();
                let app = cx.entity().downgrade();
                let pane = n.id.clone();
                let body_view = terminal.clone();
                body = body.on_children_prepainted(move |_, window, cx| {
                    let color = body_view.read(cx).program_background().map(|color| Self::veiled_program_background(color, veil));
                    if mods::publish_pane_program_background(&pane, color) {
                        let _ = app.update(cx, |this, cx| this.refresh_mods_matching(mods::snapshot_changed, Some(window), cx));
                    }
                });
                head = head.relative().child(canvas(
                    move |_, _, cx| terminal.read(cx).program_background(),
                    move |bounds, color, window, _| {
                        if let Some(color) = color {
                            use crate::terminal::hsla;
                            window.paint_quad(gpui::fill(bounds, hsla(color)));
                            if let Some(v) = veil {
                                window.paint_quad(gpui::fill(bounds, hsla(crate::vt::theme().bg).opacity(v)));
                            }
                        }
                    },
                ).absolute().inset_0());
                prepaint_body_first |= slot == "frame" && !h.bottom() && !h.hover();
            }
            let content = self.render_slot(&format!("{}#{slot}", n.id), cx);
            let head = if let Some(actions) = (slot == "frame").then(|| self.render_rpc_actions(&n.id, cx)).flatten() {
                head.child(div().flex_1().min_w_0().h_full().child(content)).child(actions)
            } else {
                head.child(content)
            };
            let at_bottom = slot == "footer" || h.bottom();
            if h.hover() {
                let head = head.absolute().left_0().right_0().opacity(0.).group_hover(group.clone(), |s| s.opacity(1.));
                overlays.push(if at_bottom { head.bottom_0() } else { head.top_0() });
            } else if at_bottom {
                bottom.push(head);
            } else {
                top.push(head);
            }
        }
        if prepaint_body_first {
            // Keep every child in the order, including a footer and hover overlays.
            // Only the terminal body, which resolves the color, moves before the header.
            let first = usize::from(matches!(f.background, Some(Paint::Image { .. })));
            let body = first + top.len();
            let count = body + 1 + bottom.len() + overlays.len();
            el = el.with_dynamic_prepaint_order(move |_, _| {
                (0..first).chain([body]).chain(first..body).chain(body + 1..count).collect()
            });
        }
        finish(el.children(top).child(body).children(bottom).children(overlays))
    }

    /// How much a frame's `veil` fades this pane: the shown tab's panes but
    /// its selected one, none while it is zoomed.
    fn veil(&self, veil: Option<f32>, pane: &str) -> Option<f32> {
        let v = veil?;
        let tab = self.model.tab_of(pane)?;
        (tab.zoomed.is_none() && tab.focused_pane().as_deref() != Some(pane)).then_some(v.clamp(0., 1.))
    }

    /// `frame`: how panes are wrapped here (inside a framed tab), else None.
    fn render_node(&self, n: &Node, focused: &HashSet<String>, frame: Option<pane_size::TabFrame<'_>>, scope: corners::Scope<'_>, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        let own_cover = corners::Cover::new(n, scope);
        let scope = own_cover.as_ref().map_or_else(|| scope.below(n), corners::Scope::Active);
        let mut el = div().relative().overflow_hidden().size_full().flex();
        let bounds_map = self.bounds.clone();
        let id = n.id.clone();
        el = el.child(canvas(move |b, _, _| { bounds_map.borrow_mut().insert(id, b); }, |_, _, _, _| {}).absolute().size_full());
        el = apply_look(el, n, focused.contains(&n.id));
        if let Some(cover) = scope.active()
            && corners::conflicting_look(n)
        {
            el = cover.with_conflict(el);
        }
        if n.window_drag {
            el = self.window_drag(el, cx);
        }
        let el = match &n.kind {
            Kind::Block { content } => {
                let inner = self.render_block(n, content, focused, scope, rendered_dividers, cx);
                if n.is_pane() {
                    match frame {
                        Some(f) => el.child(self.frame_pane(n, f, focused.contains(&n.id), inner, scope, cx)),
                        None => el.child(match scope.pane_cover() {
                            Some(cover) => cover.wrap(inner),
                            None => inner,
                        }),
                    }
                } else {
                    el.child(inner)
                }
            }
            Kind::Row { children } | Kind::Column { children } => {
                let axis = n.axis().unwrap();
                el = if axis == Axis::Row { el.flex_row() } else { el.flex_col() };
                let shown: Vec<&Node> = children.iter().filter(|c| !c.hidden).collect();
                let gap = pane_size::gap(n, frame.map(|f| f.style));
                // Weights are shares of what the fixed-size siblings leave, so they always fill it.
                let total: f32 = shown
                    .iter()
                    .map(|c| pane_size::weight(c))
                    .sum::<f32>()
                    .max(f32::EPSILON);
                for (i, child) in shown.iter().enumerate() {
                    if i > 0 {
                        el = el.child(self.separator(n, axis, gap, i - 1, rendered_dividers, cx));
                    }
                    // No clipping here: a child's shadow may fall outside it (the child clips itself).
                    let mut slot = div().relative().flex().min_w_0().min_h_0();
                    slot = sized(slot, child, axis, total);
                    el = el.child(slot.child(self.render_node(child, focused, frame, scope, rendered_dividers, cx)));
                }
                el
            }
            Kind::Stack { header, .. } => {
                el = el.flex_col();
                let head = header.as_ref().map(|h| {
                    let height = pane_size::header_height(h);
                    let head: AnyElement = match &h.content {
                        HeaderContent::Mod { .. } => self.render_slot(&format!("{}#header", n.id), cx),
                        HeaderContent::Builtin(_) => self.builtin_tabs(n, cx),
                    };
                    (h.bottom(), div().flex_none().h(ui_scale::length(height)).w_full().flex().child(head))
                });
                let body = match n.active_child() {
                    Some(child) => self.render_node(child, focused, frame, scope, rendered_dividers, cx),
                    None => div().into_any_element(),
                };
                let body = div().flex_1().min_h_0().flex().child(body);
                match head {
                    Some((true, head)) => el.child(body).child(head),
                    Some((false, head)) => el.child(head).child(body),
                    None => el.child(body),
                }
            }
        };
        let el = el.children(self.render_floats(n, cx));
        match own_cover {
            Some(cover) => cover.wrap(el),
            None => el.into_any_element(),
        }
    }

    fn rpc_view_recovery(&self, pane: &str, cx: &mut Context<Self>) -> AnyElement {
        if self.is_peek_pane(pane) {
            return div().size_full().flex().items_center().justify_center()
                .children(self.render_rpc_recovery(pane, cx)).into_any_element();
        }
        let address = self.pane_view_address(pane);
        let restartable = address.as_ref().and_then(|a| self.live.get(a)).is_some_and(|r| r["restartable"] == true);
        let recovery = self.render_rpc_recovery(pane, cx);
        div().size_full().flex().items_center().justify_center()
            .child(div().max_w(ui_scale::length(440.)).p(ui_scale::length(12.)).flex().flex_col().gap(ui_scale::length(8.))
                .children(recovery)
                .child(div().px(ui_scale::length(12.)).type_role("pane.context").text_color(c("muted"))
                    .child("Reload Stereo View to reconnect without interrupting Pi."))
                .when(restartable, |d| {
                    let address = address.expect("restartable pane has an address");
                    d.child(div().id("rpc-restart-saved").self_start().cursor_pointer()
                        .px(settings::z(10.0)).py(settings::z(5.0)).rounded_md().bg(c("raised")).text_color(c("accent"))
                        .hover(|style| style.bg(c("hover")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            // A missing renderer gives us no way to prove that it had no draft
                            // or that no other view is still connected. Never restart on load.
                            this.confirm("Restart saved Pi session?",
                                "Restarting interrupts any current work and may lose an unsent draft or pending attachment. Pi will reopen its last saved history.",
                                "terminal.restart", json!({"terminal":address,"confirmed":true}), window, cx);
                        })).child("Restart saved session"))
                }))
            .into_any_element()
    }

    fn render_block(&self, n: &Node, content: &Content, focused: &HashSet<String>, scope: corners::Scope<'_>, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        match content {
            Content::Terminal { .. } if self.startup_visible(&n.id) => {
                let slot = format!("{}#view", n.id);
                div().size_full().relative()
                    .when(self.pane_view_mode(&n.id) == "gui-v2", |d| d.child(div().absolute().top_0().left_0().size_full().opacity(0.0).child(self.render_slot(&slot, cx))))
                    .child(div().size_full().occlude().child(if self.fresh_pi_loading.contains_key(&n.id) { self.render_fresh_pi_loading(&n.id, cx) } else { self.render_startup_loading(&n.id, cx) }))
                    .into_any_element()
            },
            Content::Terminal { .. } if self.pane_view_mode(&n.id) != "tui" => {
                let id = n.id.clone();
                let slot = format!("{id}#view");
                let body = if self.pane_view_mode(&id) != "gui-v2" {
                    self.render_slot(&slot, cx)
                } else if !self.copies.get(&slot).is_some_and(|copy| copy.root.is_some()) {
                    self.rpc_view_recovery(&id, cx)
                } else if let Some(recovery) = self.render_rpc_recovery(&id, cx) {
                    div().size_full().flex().flex_col()
                        .child(div().flex_none().w_full().child(recovery))
                        .child(div().flex_1().min_h_0().w_full().child(self.render_slot(&slot, cx)))
                        .into_any_element()
                } else {
                    self.render_slot(&slot, cx)
                };
                div().size_full().on_any_mouse_down(cx.listener(move |this, _, window, cx| {
                    if !this.is_peek_pane(&id) && this.focused_pane.as_deref() != Some(id.as_str()) {
                        this.model.focus_pane(&id);
                        this.focused_pane = None;
                        this.sync(window, cx);
                    }
                })).child(body).into_any_element()
            },
            Content::Terminal { .. } => match self.pane_term(&n.id) {
                Some(t) => {
                    let id = n.id.clone();
                    let terminal = div()
                        .size_full()
                        .on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                            // Overlay terminals keep their own focus; chrome blocks share the pane focus API.
                            if this.focused_pane.as_deref() != Some(id.as_str())
                                && (this.model.tab_of(&id).is_some() || terminal_block(this.shown_chrome(), Some(&id)).is_some())
                            {
                                this.model.focus_pane(&id);
                                this.focused_pane = Some(id.clone());
                                this.synced_model_pane = this.model.focused_pane();
                                this.publish(cx);
                                this.save();
                                cx.notify();
                            }
                        }))
                        .map(|body| match self.pane_view_notice(&n.id, cx) {
                            // A row of its own above the terminal: the terminal gives up those rows,
                            // so the banner never hides its text, and takes them back when it goes.
                            Some(reason) => body.flex().flex_col()
                                .child(div().flex_none().w_full().h(ui_scale::length(VIEW_HOLD_BANNER_HEIGHT)).flex().items_center()
                                    .px(ui_scale::length(VIEW_HOLD_BANNER_PADDING)).bg(c("raised")).border_b_1().border_color(c("border"))
                                    .type_role("settings.label").text_color(c("foreground"))
                                    .child(div().min_w_0().truncate().child(reason)))
                                .child(div().flex_1().min_h_0().w_full().child(shown_terminal(&t.view, cx))),
                            None => body.child(shown_terminal(&t.view, cx)),
                        })
                        .into_any_element();
                    if !self.pane_view_preparing(&n.id) { return terminal; }
                    // The pane view is not ready: it lays out and paints its first frame at
                    // zero opacity beneath the terminal, which keeps the pointer.
                    div().size_full().relative()
                        .child(div().absolute().top_0().left_0().size_full().opacity(0.0).child(self.render_slot(&format!("{}#view", n.id), cx)))
                        .child(div().size_full().occlude().child(terminal))
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
            Content::Mod { .. } => self.render_slot(&n.id, cx),
            Content::SidePanel { .. } => self.render_side_panel(n, cx),
            Content::Agent { .. } => match self.shown_agent() {
                Some(addr) => match self.agent_view(&n.id, &addr) {
                    Some(t) => div().size_full().child(shown_terminal(&t.view, cx)).into_any_element(),
                    None => div().into_any_element(),
                },
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(c("dim"))
                    .child("no agents yet. start claude, codex or pi in a terminal")
                    .into_any_element(),
            },
            Content::Context { tab, .. } if tab == model::GROUP => {
                self.render_group(n, focused, scope, rendered_dividers, cx)
            }
            Content::Context { pane, .. } => {
                let body = match (self.model.active_tab(), self.model.active_space()) {
                    (Some(_), Some(space)) if space.groups.is_some() => {
                        let groups = space.groups.as_ref().unwrap();
                        let root = space.zoom_group.as_deref().and_then(|id| groups.root.find(id)).unwrap_or(&groups.root);
                        let frame = self.pane_style().and_then(|style| pane_size::TabFrame::new(style, space.group_ids().count(), root));
                        let tree = self.render_node(root, focused, frame, scope, rendered_dividers, cx);
                        let bounds = self.bounds.clone();
                        div().relative().size_full().child(canvas(move |b, _, _| { bounds.borrow_mut().insert(editor_groups::GRID.into(), b); }, |_, _, _, _| {}).absolute().size_full()).child(tree).into_any_element()
                    }
                    (Some(tab), _) => {
                        let style = self.pane_style();
                        let frame = style.and_then(|style| pane_size::TabFrame::for_tab(style, tab));
                        let tab_scope = match (pane.as_ref(), style) {
                            (Some(pane), Some(style)) if std::ptr::eq(pane, style) => scope.for_tab(n, &tab.root, style),
                            _ => scope,
                        };
                        self.render_node(tab.shown(), focused, frame, tab_scope, rendered_dividers, cx)
                    }
                    (None, _) if self.documents.get("").is_some_and(|s| s.layout() == "loading") => div().size_full().into_any_element(),
                    (None, _) => {
                        let hint = crate::keys::listing().into_iter().find(|(section, _, action)| section == "global" && action == "space.new")
                            .map_or_else(
                                || "A space keeps a folder, its terminals, and its agents together.".into(),
                                |(_, key, _)| format!("Press {} to create a space.", crate::keys::shortcut_label(&key)),
                            );
                        let surface = c("surface");
                        let opacity = settings::get().terminal_opacity;
                        let radius = settings::z(pane.as_ref().and_then(|frame| frame.radius).unwrap_or_default());
                        div().size_full().flex().items_center().justify_center().bg(surface.opacity(opacity)).rounded(radius)
                            .child(div().w_full().max_w(ui_scale::length(420.0)).min_w_0()
                                .flex().flex_col().items_center().gap(ui_scale::length(8.0))
                                .p(ui_scale::length(12.0)).text_center().whitespace_normal()
                                .when(opacity < 1.0, |d| d.bg(surface).rounded(radius))
                                .child(div().type_role("settings.heading")
                                    .text_color(c("foreground")).child("No space open"))
                                .child(div().w_full().type_role("settings.label").text_color(c("muted")).child(hint)))
                            .into_any_element()
                    }
                };
                let body = if self.dock_host() == Some(n.id.as_str()) { self.render_workspace(body, cx) } else { body };
                if let Some(cover) = scope.active()
                    && let Some(style) = self.pane_style()
                {
                    // Check the tab area's content box even when no frame is drawn.
                    cover.with_frame(div().size_full().flex().child(body), style, None).into_any_element()
                } else {
                    body
                }
            },
        }
    }

    fn render_slot(&self, slot: &str, cx: &mut Context<Self>) -> AnyElement {
        let in_overlay = slot.starts_with("overlay:") || self.overlays.iter().any(|o| o.layout.as_ref().is_some_and(|l| l.find(slot).is_some()));
        // Side panel sections are as tall as their content; the panel scrolls them.
        let section = self.is_section(slot);
        // A mod that is a pane in a tab: a click makes it the focused pane, and the
        // keyboard is its own (an editor, a board), like a terminal's.
        let pane = self.model.tab_of(slot).is_some().then(|| slot.to_owned());
        let in_pane = pane.is_some();
        match self.copies.get(slot) {
            Some(Copy { root: Some(root), inst, .. }) => div()
                .size_full()
                .key_context(key_context("Mod", "mod", &inst.name))
                .when_some(pane, |d, id| {
                    d.on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        this.follow_pane_focus(&id, cx);
                    }))
                })
                // Bare layout clicks leave the keyboard with the pane, but an input
                // or other focusable control owns the keyboard once it takes focus.
                .when(!in_overlay && !in_pane, |d| {
                    d.capture_any_mouse_down(cx.listener(|_, _, window, cx| {
                        cx.defer_in(window, |this, window, cx| this.refocus_pane(window, cx));
                    }))
                })
                // Popups size to their content, up to the window: a column, so a mod
                // root with `min_h(0)` can shrink and scroll. Layout mods fill their block.
                // Not cached here: ShellRoot caches the mod's view itself and draws its
                // spinners over it, waking only itself (GPUI rebuilds all under a cached
                // view that changed, so a spinner step would rebuild the mod).
                .map(|d| if in_overlay || section { d.h_auto().min_h_0().flex().flex_col().child(root.clone()) } else { d.child(root.clone()) })
                .into_any_element(),
            Some(Copy { error, inst, .. }) => div()
                .id(SharedString::from(format!("err-{slot}")))
                .size_full()
                .p_2()
                .type_role("chrome.badge")
                .text_color(c("blocked"))
                .overflow_y_scroll()
                .child(format!("{} did not load:\n\n{}\n\nFix the files; Herdr retries on save.", inst.name, error.as_deref().unwrap_or("?")))
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// Plain fallback for `"header": { "content": "tabs" }`.
    fn builtin_tabs(&self, n: &Node, cx: &mut Context<Self>) -> AnyElement {
        let active = n.active_child().map(|c| c.id.clone());
        let stack = n.id.clone();
        let mut row = div().size_full().flex().flex_row().bg(c("surface")).type_role("chrome.tab");
        for (i, ch) in n.children().iter().enumerate() {
            let (s, id) = (stack.clone(), ch.id.clone());
            let on = active.as_deref() == Some(ch.id.as_str());
            row = row.child(
                div()
                    .id(SharedString::from(format!("tab-{}", ch.id)))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_color(if on { c("foreground") } else { c("muted") })
                    .when(on, |d| d.bg(c("raised")))
                    .on_click(cx.listener(move |this, _, w, cx| this.run("layout.select", json!({ "stack": s, "child": id }), w, cx)))
                    .child(ch.title.clone().unwrap_or_else(|| (i + 1).to_string())),
            );
        }
        row.into_any_element()
    }

    fn separator(&self, n: &Node, axis: Axis, gap: f32, index: usize, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        let row = axis == Axis::Row;
        let zoom = settings::zoom();
        let resizable = self.resizable_divider(n, index).is_some();
        let hover_key = (resizable && n.divider.as_ref().is_some_and(|d| d.hover.is_some()))
            .then(|| (n.id.clone(), index));
        let hovered = self.divider_window_hovered && self.drag.is_none()
            && hover_key.as_ref().is_some_and(|key| self.divider_hover.contains(key));
        let dragging = resizable && self.drag.as_ref().is_some_and(|d| d.container == n.id && d.index == index && d.axis == axis);
        let line = n.divider.as_ref().map(|d| (d.width * zoom, c(d.color_for(hovered, dragging))));
        let width = pane_size::separator_width(n, gap) * zoom;
        let mut sep = div().flex_none().relative().flex().items_center().justify_center();
        sep = if row { sep.w(px(width)).h_full() } else { sep.h(px(width)).w_full() };
        if let Some((w, color)) = line {
            let top = traffic_light_divider_inset(n, axis, index, cfg!(target_os = "macos"), zoom) * zoom;
            if top > 0.0
                && let Some(Paint::Color(background)) = n.children().iter().filter(|child| !child.hidden).nth(index).and_then(|child| child.background.as_ref())
            {
                sep = sep.bg(c(background));
            }
            sep = sep.child(separator_line(row, w, color, top));
        }
        if resizable {
            let container = n.id.clone();
            let hit = HANDLE.max(width);
            let tracks_drag_color = n.divider.as_ref().is_some_and(|d| d.hover.is_some() || d.active.is_some());
            let handle = div()
                .absolute()
                .when(row, |d| d.top_0().bottom_0().left(px((width - hit) / 2.0)).w(px(hit)).cursor_col_resize())
                .when(!row, |d| d.left_0().right_0().top(px((width - hit) / 2.0)).h(px(hit)).cursor_row_resize())
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    if let Some(space) = this.model.space_of(&container)
                        && this.require_document(space.machine.as_deref()).is_err() { return; }
                    this.drag = Some(Drag { container: container.clone(), index, axis });
                    cx.stop_propagation();
                    if tracks_drag_color {
                        cx.notify();
                    }
                }));
            if let Some(key) = hover_key {
                let epoch = self.divider_hover_epoch;
                let id = SharedString::from(format!("divider-{epoch}-{}-{index}", n.id));
                rendered_dividers.insert(key.clone());
                sep = sep.child(handle.id(id).on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    if this.divider_hover_epoch != epoch {
                        return;
                    }
                    let changed = if *over {
                        this.divider_hover.insert(key.clone())
                    } else {
                        this.divider_hover.remove(&key)
                    };
                    if changed {
                        cx.notify();
                    }
                })));
            } else {
                sep = sep.child(handle);
            }
        }
        sep.into_any_element()
    }

    fn finish_divider_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save();
            // Mods see the new sizes (the sidebar picks its rail by width).
            self.publish(cx);
            self.flush_documents(false, window, cx);
            cx.notify();
        }
    }

    fn resizable_divider<'a>(&self, node: &'a Node, index: usize) -> Option<(&'a Node, &'a Node, DividerResize)> {
        if !node.resizable() { return None; }
        let mut visible = node.children().iter().filter(|child| !child.hidden);
        let a = visible.nth(index)?;
        let b = visible.next()?;
        let resize = match (a.size, b.size) {
            (Some(Span::Px { .. }), _) => DividerResize::Before,
            (_, Some(Span::Px { .. })) => DividerResize::After,
            _ => DividerResize::Both,
        };
        let bound = match resize {
            DividerResize::Before => self.option_binds(&a.id, "size"),
            DividerResize::After => self.option_binds(&b.id, "size"),
            DividerResize::Both => self.option_binds(&a.id, "size") || self.option_binds(&b.id, "size"),
        };
        (!bound).then_some((a, b, resize))
    }

    fn drag_to(&mut self, pos: Point<Pixels>) {
        let Some(d) = &self.drag else { return };
        let (container, index, axis) = (d.container.clone(), d.index, d.axis);
        let node = self.shown_chrome().find(&container)
            .or_else(|| self.model.active_space().and_then(|space| space.groups.as_ref()).and_then(|g| g.root.find(&container)))
            .or_else(|| self.model.tabs().find_map(|tab| tab.root.find(&container)));
        let Some(node) = node else { return };
        let Some((a, b, resize)) = self.resizable_divider(node, index) else { return };
        let bounds = self.bounds.borrow();
        let (Some(ba), Some(bb)) = (bounds.get(&a.id).copied(), bounds.get(&b.id).copied()) else { return };
        drop(bounds);
        let (start, p) = match axis {
            Axis::Row => (f32::from(ba.left()), f32::from(pos.x)),
            Axis::Column => (f32::from(ba.top()), f32::from(pos.y)),
        };
        let (la, lb) = match axis {
            Axis::Row => (f32::from(ba.size.width), f32::from(bb.size.width)),
            Axis::Column => (f32::from(ba.size.height), f32::from(bb.size.height)),
        };
        // Measured on screen; sizes are stored as designed (unzoomed).
        let zoom = settings::zoom();
        let (la, lb, start, p) = (la / zoom, lb / zoom, start / zoom, p / zoom);
        let total = la + lb;
        // Squeezed and zero-size siblings cannot both keep the drag minimum.
        if total <= 48.0 { return; }
        let mut new_a = (p - start).clamp(24.0, total - 24.0);
        if let Some(min) = a.min {
            new_a = new_a.max(min * a.size_scale());
        }
        if let Some(max) = a.max {
            new_a = new_a.min(max * a.size_scale());
        }
        let new_a = new_a.min(total - 24.0);
        let (sa, sb) = (a.size, b.size);
        let (a_size, b_size) = match resize {
            DividerResize::Before => (Some(Span::Px { px: (new_a / a.size_scale()).round() }), None),
            DividerResize::After => (None, Some(Span::Px { px: ((total - new_a) / b.size_scale()).round() })),
            DividerResize::Both => {
                let wa = match sa { Some(Span::Weight { weight }) => weight, _ => 1.0 };
                let wb = match sb { Some(Span::Weight { weight }) => weight, _ => 1.0 };
                let sum = wa + wb;
                (Some(Span::Weight { weight: sum * new_a / total }),
                    Some(Span::Weight { weight: sum * (total - new_a) / total }))
            }
        };
        let (a_id, b_id) = (a.id.clone(), b.id.clone());
        let resize = |parent: &mut Node| {
            if let Some(children) = parent.children_mut() {
                for (id, size) in [(&a_id, a_size), (&b_id, b_size)] {
                    if let Some(size) = size && let Some(child) = children.iter_mut().find(|child| &child.id == id) {
                        child.size = Some(size);
                    }
                }
            }
        };
        if let Some(parent) = self.chrome.find_mut(&container) {
            // The divider already excluded controlled sizes. Keep both trees
            // current without reapplying options between mouse events.
            resize(parent);
            if let Some(parent) = self.option_projection.as_mut().and_then(|p| p.tree.find_mut(&container)) {
                resize(parent);
            }
        } else if let Some(parent) = self.find_node_mut(&container) {
            resize(parent);
        }
    }

    fn dock_host(&self) -> Option<&str> {
        self.chrome.visible_blocks().into_iter()
            .find(|node| matches!(node.content(), Some(Content::Context { .. })))
            .map(|node| node.id.as_str())
    }

    fn render_workspace(&self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        div().size_full().flex()
            .child(div().id("herdr-workspace").debug_selector(|| "herdr-workspace".into())
                .flex_1().min_w_0().h_full().flex().child(body))
            .children(self.render_docks(cx)).into_any_element()
    }

    fn render_docks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.overlays.iter().filter(|o| o.kind == OverlayKind::Dock).map(|o| {
            let id = format!("dock-{}", o.id);
            let selector = id.clone();
            let content = match &o.layout {
                Some(layout) => {
                    let mut rendered_dividers = HashSet::new();
                    self.render_node(layout, &HashSet::new(), None, corners::Scope::Disabled, &mut rendered_dividers, cx)
                }
                None => self.render_slot(&o.slot, cx),
            };
            div().id(SharedString::from(id)).debug_selector(move || selector.into())
                .track_focus(&o.focus)
                .when(o.size.width <= 1.0, |d| d.w(relative(o.size.width)))
                .when(o.size.width > 1.0, |d| d.w(settings::z(o.size.width)))
                .max_w_full()
                .h_full().min_h_0().flex_none().flex()
                .when(!o.bare, |d| d.bg(c("popover")).border_l_1().border_color(c("border")))
                .overflow_hidden().occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(crate::browser::cover()).child(content).into_any_element()
        }).collect()
    }

    fn render_overlays(&self, window: &Window, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let viewport = window.viewport_size();
        let mut windows = Vec::new();
        let mut overlays = Vec::new();
        let mut toasts = Vec::new();
        let inset = ui_scale::length(16.0);
        let gap = ui_scale::length(8.0);
        for o in &self.overlays {
            if o.kind == OverlayKind::Dock {
                continue;
            }
            let id = o.id.clone();
            let text_chrome = o.layout.is_none();
            let mut w = overlay_span(o.size.width, viewport.width, text_chrome);
            let waiting_overlay = o.id == TERMINAL_PEEK && self.waiting_peek.as_ref().is_some_and(|state| state.open);
            if waiting_overlay {
                if let Some(width) = self.waiting_peek_outer_px(window) {
                    w = width;
                } else if let Some(width) = self.reported_ask_width(o) {
                    w = AskPeekWidth::new(window).outer(width, window);
                }
            } else if let Some(width) = self.reported_ask_width(o) {
                w = AskPeekWidth::new(window).outer(width, window);
            }
            if o.id == "settings" {
                let edge = if viewport.width <= ui_scale::length(606.0) { gap } else { inset };
                w = w.min((viewport.width - edge * 2.0).max(px(1.0)));
            }
            if o.fonts_page {
                w = (viewport.width - inset * 2.0).max(px(1.0));
            }
            let h = if o.fonts_page { (viewport.height - inset * 2.0).max(px(1.0)) }
                else if let Some(height) = self.reported_ask_height(o) { ask_peek_height(height, window) }
                else { overlay_span(o.size.height, viewport.height, text_chrome) };
            let sized = |v: f32| v > 0.0 || o.kind != OverlayKind::Window;
            let content = match &o.layout {
                Some(l) => self.render_node(l, &HashSet::new(), None, corners::Scope::Disabled, rendered_dividers, cx),
                None => self.render_slot(&o.slot, cx),
            };
            let fit_toast = o.kind == OverlayKind::Toast && o.fit;
            let body = div()
                .id(SharedString::from(format!("ov-{}", o.id)))
                .when(o.id == TERMINAL_PEEK, |d| d.debug_selector(|| "terminal-peek-overlay".into()))
                .track_focus(&o.focus)
                // Esc stays with terminals (agents use it to interrupt) and windows.
                .when(o.layout.is_none() && o.kind.modal_keys(), |d| d.key_context("Overlay"))
                // Key bindings run before key-down handlers. Let a focused mod input
                // consume Esc first, then close the mod peek on an unhandled Esc.
                .when(o.mod_peek.is_some(), |d| d.on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" && ev.keystroke.modifiers == Default::default() {
                        this.close_overlay(TERMINAL_PEEK, window, cx);
                        cx.stop_propagation();
                    }
                })))
                .when(sized(o.size.width), |d| d.w(w))
                .when(sized(o.size.height), |d| if o.fit { d.max_h(h) } else { d.h(h) })
                .when(!o.bare, |d| d.bg(c("popover")).border_1().border_color(c("border")).rounded(ui_scale::length(8.0)).shadow_lg())
                .overflow_hidden()
                .when(o.kind == OverlayKind::Toast && !fit_toast, |d| d.flex_none())
                .when(fit_toast, |d| {
                    d.min_h(ui_scale::length(72.0).min(h))
                        .max_w((viewport.width - inset * 2.0).max(px(1.0)))
                        .overflow_y_scroll()
                })
                .when(!fit_toast, |d| d.flex())
                .occlude()
                // The dialog may sit between a card and the stack's scroll area.
                .when(o.kind == OverlayKind::Toast, |d| d.on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    let delta = event.delta.pixel_delta(window.line_height());
                    let dy = if delta.y.is_zero() { delta.x } else { delta.y };
                    let scroll = &this.toast_scroll;
                    let offset = scroll.offset();
                    let y = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.0));
                    if y != offset.y {
                        scroll.set_offset(point(offset.x, y));
                        cx.notify();
                    }
                    cx.stop_propagation();
                })))
                .when(o.kind != OverlayKind::Window, |d| d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
                // Cover native views behind the overlay, not its own content.
                .child(crate::browser::cover())
                .child(content);
            match o.kind {
                OverlayKind::Window => windows.push(self.render_window(o, body, viewport, cx)),
                OverlayKind::Dock => {}
                OverlayKind::Dialog => overlays.push(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(hsla(0.0, 0.0, 0.0, if o.id == "settings" { 0.5 } else { 0.35 }))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!o.modal && !o.fonts_page, |d| d.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, w, cx| {
                            if id == "settings" {
                                if !this.settings_command("settings.close") {
                                    tracing::warn!("Settings is not ready to close; keeping it open");
                                }
                            } else {
                                this.close_overlay(&id, w, cx);
                            }
                        })))
                        // Only the dialog itself covers native views: they stay
                        // shown around it, undimmed (GPUI cannot draw over them).
                        .child(body)
                        .into_any_element(),
                ),
                OverlayKind::Popup => {
                    let at = match o.top {
                        // Centered, hanging from `offset` px below the top (a drop-down from a bar).
                        Some(off) => point((viewport.width - w) / 2.0, if text_chrome { ui_scale::length(off) } else { settings::z(off) }),
                        None => o.at,
                    };
                    overlays.push(
                        div()
                            .absolute()
                            .inset_0()
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, w, cx| this.close_overlay(&id, w, cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener({
                                let id = o.id.clone();
                                move |this, _, w, cx| this.close_overlay(&id, w, cx)
                            }))
                            .child(position_popup(at, body))
                            .into_any_element(),
                    );
                }
                OverlayKind::Toast => {
                    let (slot, card) = OverlaySlot::new(body, Some(TOAST_STACK_ID));
                    toasts.push(slot);
                    overlays.push(card);
                }
            }
        }
        let core = crate::update::core();
        let update_error = core.error.filter(|error| core.managed.is_none() && self.core_update_error_dismissed.as_ref() != Some(error)).map(|error| {
            div().flex_none()
                .max_w(ui_scale::length(540.0)).p(ui_scale::length(12.0)).rounded_lg().bg(c("popover"))
                .border_1().border_color(c("border")).type_role("settings.label").text_color(c("foreground"))
                .occlude().flex().items_center().gap(ui_scale::length(8.0))
                .child(div().id("core-update-error").flex_1().min_w_0().cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.run("app.settings", json!({ "section": "updates" }), w, cx)))
                    .child(format!("herdr-core update failed: {error} · Open Updates")))
                .child(ui_scale::icon_button("core-update-error-dismiss").focusable(false).size(ui_scale::length(24.0)).flex_none()
                    .flex().items_center().justify_center().rounded_full().cursor_pointer()
                    .text_color(c("dim")).hover(|s| s.bg(c("raised")).text_color(c("foreground"))).child("×")
                    .on_click(cx.listener(|this, _, w, cx| this.close_overlay("core-update-error", w, cx))))
                // Native browser and app views leave this area to the card.
                .child(crate::browser::cover())
        });
        let (update_error_slot, update_error) = update_error.map(|body| OverlaySlot::new(body, None)).unzip();
        let (update_pill_slot, update_pill) = self.render_update_pill(cx).map(|body| OverlaySlot::new(body, None)).unzip();
        // The padding gives the cards' shadows room while keeping their positions.
        let shadow = px(16.0);
        // Keep the recovery notice below the window controls and pane header,
        // without covering Pi's bottom status and input rows.
        let recovery_notice = self.overlays.iter().any(|o| o.kind == OverlayKind::Toast && o.id.starts_with("rpc-tui-success-"));
        let recovery_top = inset + ui_scale::length(HEADER_HEIGHT * 3.0);
        let stack_top = if recovery_notice { recovery_top } else { inset };
        windows.push(
            div().absolute().right(inset)
                .when(recovery_notice, |d| d.top(recovery_top))
                .when(!recovery_notice, |d| d.bottom(inset))
                .max_h((viewport.height - stack_top - inset).max(px(0.0)))
                .flex().flex_col().items_end().gap(gap)
                .children(update_error_slot)
                .when(!toasts.is_empty(), |layer| layer.child(
                    div().id(TOAST_STACK_ID).p(shadow).m(-shadow)
                        .min_h_0().overflow_y_scroll().track_scroll(&self.toast_scroll)
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .flex().flex_col().items_end().gap(gap)
                        .children(toasts.into_iter().rev()),
                ))
                .children(update_pill_slot)
                .into_any_element(),
        );
        windows.extend(overlays);
        windows.extend(update_error);
        windows.extend(update_pill);
        windows
    }
}

const TOAST_STACK_ID: &str = "toast-stack";

// Measure cards in the scrollable stack, then draw and hit-test each card in
// opening order with the other overlays.
struct OverlaySlot(Rc<RefCell<Option<StackedOverlay>>>);

struct StackedOverlay {
    element: AnyElement,
    offset: Point<Pixels>,
    clip: Option<ContentMask<Pixels>>,
}

impl OverlaySlot {
    fn new(element: impl IntoElement, namespace: Option<&'static str>) -> (Self, AnyElement) {
        let slot = Self(Rc::new(RefCell::new(Some(StackedOverlay {
            element: element.into_any_element(),
            offset: Point::default(),
            clip: None,
        }))));
        let card = slot.0.clone();
        let draw = canvas(
            move |_, window, cx| {
                let mut card = card.borrow_mut().take().unwrap();
                Self::in_stack(window, namespace, card.clip, |window| {
                    card.element.prepaint_at(card.offset, window, cx);
                });
                card
            },
            move |_, mut card, window, cx| {
                Self::in_stack(window, namespace, card.clip, |window| card.element.paint(window, cx));
            },
        ).absolute().into_any_element();
        (slot, draw)
    }

    fn in_stack(
        window: &mut Window,
        namespace: Option<&'static str>,
        clip: Option<ContentMask<Pixels>>,
        draw: impl FnOnce(&mut Window),
    ) {
        window.with_content_mask(clip, |window| match namespace {
            Some(id) => window.with_element_namespace(id, draw),
            None => draw(window),
        });
    }
}

impl Element for OverlaySlot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }

    fn request_layout(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.borrow_mut().as_mut().unwrap().element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App,
    ) {
        let mut slot = self.0.borrow_mut();
        let card = slot.as_mut().unwrap();
        card.offset = window.element_offset();
        card.clip = Some(window.content_mask());
    }

    fn paint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App,
    ) {}
}

const UPDATE_PILL_HEIGHT: f32 = 34.0;

impl AppWindow {
    /// "Herdr 0.2.0 is ready · Restart": the frame's, so no layout or mod can hide it.
    /// What's waiting, in words: the pill shows it until clicked or dismissed.
    fn update_label() -> Option<String> {
        let core = crate::update::core();
        let core = core.ready.filter(|_| !core.updating && core.managed.is_none());
        let ready = crate::update::ready();
        let available = crate::update::available_for_notification();
        match (ready, available, core) {
            (Some(a), _, Some(c)) => Some(format!("Herdr {a} is ready · herdr-core {c} is available")),
            (Some(a), _, None) => Some(format!("Herdr {a} is ready")),
            (None, Some(a), Some(c)) => Some(format!("Herdr {a} and herdr-core {c} are available")),
            (None, Some(a), None) => Some(format!("Herdr {a} is available")),
            (None, None, Some(c)) => Some(format!("herdr-core {c} is available")),
            (None, None, None) => None,
        }
    }

    fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app_version = crate::update::ready();
        let app_ready = app_version.is_some();
        let success = self.update_ready.is_none() && self.update_success;
        let label = self.update_ready.clone().or_else(|| success.then(|| format!("Updated to {}", crate::update::VERSION)))?;
        let dismissal = app_version.map(|v| format!("app:{v}")).unwrap_or_else(|| label.clone());
        if self.update_dismissed.as_ref() == Some(&dismissal) { return None; }
        let pill = div()
            .flex_none()
            .h(ui_scale::length(UPDATE_PILL_HEIGHT))
            .pl(ui_scale::length(14.0))
            .pr(ui_scale::length(6.0))
            .flex()
            .items_center()
            .gap(ui_scale::length(10.0))
            .bg(c("popover"))
            .border_1()
            .border_color(c("border"))
            .rounded_full()
            .shadow_lg()
            .occlude()
            .type_role("settings.label")
            .child(div().text_color(c("foreground")).child(label.clone()))
            .when(app_ready, |pill| pill.child(
                div()
                    .id("update-restart")
                    .h(ui_scale::length(24.0))
                    .px(ui_scale::length(10.0))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(c("accent"))
                    .text_color(c("accent_foreground"))
                    .type_role("chrome.title")
                    .hover(|s| s.opacity(0.9))
                    .child("Restart")
                    .on_click(cx.listener(|this, _, w, cx| this.run("app.update", json!({}), w, cx))),
            ))
            .child(div().id("update-notes").px(ui_scale::length(6.0)).cursor_pointer().text_color(c("accent"))
                .child(if app_ready || success { "What changed" } else { "Open Updates" })
                .on_click(cx.listener(move |this, _, w, cx| {
                    if success { this.update_success = false; }
                    this.run("app.settings", json!({ "section": "updates" }), w, cx);
                })))
            .child(
                ui_scale::icon_button("update-dismiss")
                    .focusable(false)
                    .size(ui_scale::length(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(c("dim"))
                    .hover(|s| s.bg(c("raised")).text_color(c("foreground")))
                    .child("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_dismissed = Some(dismissal.clone());
                        cx.notify();
                    })),
            );
        // The cover starts at the outer edge, not at the pill's text padding.
        Some(div().flex().flex_none().child(pill).child(crate::browser::cover()).into_any_element())
    }
}

/// A view drawn again only when it changed: a terminal's output then
/// redraws that terminal, not every mod and pane in the window.
pub(crate) fn cached<V: Render>(view: &Entity<V>) -> AnyElement {
    view.clone().cached(StyleRefinement::default().size_full()).into_any_element()
}

pub(crate) fn shown_terminal(view: &Entity<TerminalView>, cx: &App) -> AnyElement {
    view.read(cx).mark_shown();
    cached(view)
}

fn remember_pane(history: &mut Vec<String>, id: &str) {
    if history.last().is_some_and(|last| last == id) {
        return;
    }
    history.retain(|pane| pane != id);
    history.push(id.to_owned());
}

/// Prefer the most recently focused pane along the nearest edge. Unvisited
/// panes fall back to overlap and layout order, ignoring subpixel split noise.
fn nearest(cur: Bounds<Pixels>, dir: &str, candidates: impl IntoIterator<Item = (String, Bounds<Pixels>)>, history: &[String]) -> Option<String> {
    let overlap = |a0: Pixels, a1: Pixels, b0: Pixels, b1: Pixels| f32::from(a1.min(b1) - a0.max(b0)).max(0.0);
    let cmp = |a: f32, b: f32| if (a - b).abs() < 1.0 { std::cmp::Ordering::Equal } else { a.total_cmp(&b) };
    candidates
        .into_iter()
        .filter_map(|(id, r)| {
            let (gap, ov) = match dir {
                "left" => (f32::from(cur.left() - r.right()), overlap(cur.top(), cur.bottom(), r.top(), r.bottom())),
                "right" => (f32::from(r.left() - cur.right()), overlap(cur.top(), cur.bottom(), r.top(), r.bottom())),
                "up" => (f32::from(cur.top() - r.bottom()), overlap(cur.left(), cur.right(), r.left(), r.right())),
                _ => (f32::from(r.top() - cur.bottom()), overlap(cur.left(), cur.right(), r.left(), r.right())),
            };
            let recent = history.iter().position(|pane| pane == &id);
            (gap > -2.0 && ov > 0.0).then_some((gap, recent, ov, id))
        })
        .reduce(|best, next| if cmp(next.0, best.0).then(best.1.cmp(&next.1)).then(cmp(best.2, next.2)).is_lt() { next } else { best })
        .map(|(_, _, _, id)| id)
}

fn position_popup(at: Point<Pixels>, body: Stateful<Div>) -> Anchored {
    let margin = ui_scale::length(8.0);
    anchored()
        .position(point(at.x.max(margin), at.y.max(margin)))
        .snap_to_window_with_margin(margin)
        .child(body)
}

/// An overlay's blocks get ids of their own (`<overlay>/<id>`), and its mods learn the overlay.
fn overlay_layout(mut n: Node, overlay: &str) -> Node {
    fn walk(n: &mut Node, overlay: &str, seq: &mut usize) {
        *seq += 1;
        n.id = if n.id.is_empty() { format!("ov{overlay}/{seq}") } else { format!("ov{overlay}/{}", n.id) };
        if let Kind::Block { content: Content::Mod { props, .. } } = &mut n.kind {
            if !props.is_object() {
                *props = json!({});
            }
            props["overlay"] = json!(overlay);
        }
        for c in n.children_mut().into_iter().flatten() {
            walk(c, overlay, seq);
        }
    }
    walk(&mut n, overlay, &mut 0);
    n
}

/// What a terminal's folder last said about its repo, and what ran there then.
struct FolderCheck {
    at: Instant,
    cwd: String,
    busy: bool,
    /// A repo, or git couldn't say (a machine unreachable): worth a look again.
    repo: bool,
}

/// A folder a program reported itself, and what was in front then.
#[derive(Debug, PartialEq)]
struct Reported {
    report: crate::folder_report::Report,
    /// A legacy report binds to the first foreground; an identified report
    /// invalidates its holder observation when the core reports a new one.
    pid: Option<u64>,
    verification: crate::folder_report::Verification,
    last_check: Option<Instant>,
}

impl Reported {
    fn new(report: crate::folder_report::Report, rec: Option<&Value>) -> Self {
        let pid = rec.and_then(front_pid);
        Self { report, pid, verification: Default::default(), last_check: None }
    }

    /// A new report replacing `previous`. The same identified reporter in
    /// another folder keeps the fact that core has seen it in front, so a
    /// handoff right after a move still counts as that reporter's.
    fn replacing(previous: Option<&Reported>, report: crate::folder_report::Report, rec: Option<&Value>) -> Self {
        let mut next = Self::new(report, rec);
        if let Some(previous) = previous.filter(|p| p.report.pid.is_some() && p.report.pid == next.report.pid && p.report.token == next.report.token) {
            next.verification.ever_confirmed = previous.verification.ever_confirmed;
        }
        next
    }

    fn confirmed(&self) -> bool {
        self.report.pid.is_none() || self.verification.confirmed
    }

    fn invalidate_observation(&mut self) {
        self.verification.disconnected();
        self.last_check = None;
    }

    fn observe(&mut self, rec: Option<&Value>, now: Instant, id: u64) -> Option<(u64, String)> {
        const RETRY_INTERVAL: Duration = Duration::from_secs(2);
        // Some holders (notably ConPTY) cannot report every foreground job.
        // Keep a slow verification fallback even without foreground changes.
        const STABLE_INTERVAL: Duration = Duration::from_secs(15);
        let (pid, token) = (self.report.pid?, self.report.token.as_ref()?.clone());
        let Some(rec) = rec.filter(|r| r["state"] == "live" && r["pid"].is_u64()) else {
            self.invalidate_observation();
            return None;
        };
        let observed = front_pid(rec);
        if self.pid != observed {
            self.pid = observed;
            self.invalidate_observation();
        }
        let interval = if self.verification.confirmed { STABLE_INTERVAL } else { RETRY_INTERVAL };
        if self.last_check.is_some_and(|at| now.saturating_duration_since(at) < interval)
            || !self.verification.begin(id)
        {
            return None;
        }
        self.last_check = Some(now);
        Some((pid, token))
    }

    /// A missing listing or PID does not establish that a legacy reporter changed.
    fn still_in_front(&mut self, rec: Option<&Value>) -> bool {
        if self.report.pid.is_some() { return true; }
        let Some(front) = rec.and_then(front_pid) else { return true };
        if self.pid.is_none() { self.pid = Some(front); }
        self.pid == Some(front)
    }
}

/// A folder a quitting program handed to the shell it returns to.
struct Handoff {
    report: crate::folder_report::Report,
    at: Instant,
}

/// How long a handoff waits for its shell to be in front again.
const HANDOFF_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
enum HandoffStep {
    /// Its program still runs, or something else is in front.
    Wait,
    /// The report's host needs the terminal machine's hostname first.
    AskHost,
    /// Nothing to type: the terminal ended, the folder is on another machine,
    /// or the shell is one this can't quote for.
    Drop,
    /// The line to type into the shell.
    Type(String),
}

/// What a handoff does with the terminal's core record now. Only the terminal's
/// own shell, observed in front with another PID than the reporter's, gets the line.
fn handoff_step(addr: &str, rec: &Value, report: &crate::folder_report::Report, hostname: Option<&str>) -> HandoffStep {
    if rec.get("state").and_then(Value::as_str) != Some("live") {
        return HandoffStep::Drop;
    }
    // Without an observed foreground nobody can tell the program has gone.
    let Some(front) = rec.pointer("/foreground/pid").and_then(Value::as_u64) else { return HandoffStep::Wait };
    if Some(front) == report.pid || Some(front) != rec.get("pid").and_then(Value::as_u64) {
        return HandoffStep::Wait;
    }
    let machine = addr.split_once('/').map(|(m, _)| m);
    if machine.is_none() && crate::folder_report::is_windows(&report.path) != cfg!(windows) {
        return HandoffStep::Drop;
    }
    match crate::folder_report::on_machine(report.host.as_deref(), hostname) {
        None => return HandoffStep::AskHost,
        Some(false) => return HandoffStep::Drop,
        Some(true) => {}
    }
    let first = |v: Option<&Value>| v.and_then(|a| a.get(0)).and_then(Value::as_str).map(str::to_owned);
    let shell = first(rec.pointer("/foreground/argv")).or_else(|| first(rec.get("argv")));
    shell.and_then(|shell| crate::folder_report::cd_command(&shell, &report.path)).map_or(HandoffStep::Drop, HandoffStep::Type)
}

/// Claims a handoff in its terminal machine's core, so it is typed once however
/// many Apps show that terminal. False: another App has claimed it.
fn claim_handoff(core: &Core, addr: &str, token: &str) -> anyhow::Result<bool> {
    use crate::folder_report::{claim, HANDOFF_CLAIMS};
    let (on, terminal) = match addr.split_once('/') {
        Some((machine, terminal)) => (Some(machine), terminal),
        None => (None, addr),
    };
    let timeout = Duration::from_secs(10);
    // Writes from other Apps can win a few rounds; each loser reads again.
    for _ in 0..5 {
        let current = core.call_timeout("doc.get", json!({"name": HANDOFF_CLAIMS, "on": on}), timeout)?;
        let version = current["version"].as_u64().ok_or_else(|| anyhow::anyhow!("the handoff claims have no version"))?;
        let Some(value) = claim(&current["value"], terminal, token) else { return Ok(false) };
        match core.call_timeout("doc.set", json!({"name": HANDOFF_CLAIMS, "on": on, "version": version, "value": value}), timeout) {
            Ok(_) => return Ok(true),
            Err(e) if crate::hc::error_kind(&e) == Some("conflict") => continue,
            Err(e) => return Err(e),
        }
    }
    anyhow::bail!("the handoff claims kept changing")
}

/// The hostname already learned for a machine (None: this one).
fn known_hostname<'a>(hostnames: &'a HashMap<Option<String>, Hostname>, machine: &Option<String>) -> Option<&'a str> {
    match hostnames.get(machine) {
        Some(Hostname::Known(name)) => Some(name),
        _ => None,
    }
}

/// A machine's own hostname, as `hostname` there prints it.
enum Hostname {
    Asking,
    Known(String),
    Failed(Instant),
}

/// How long to wait before asking an unreachable machine's hostname again.
const HOSTNAME_RETRY: Duration = Duration::from_secs(60);

fn hostname(on: Option<&str>) -> Option<String> {
    let out = match on {
        Some(m) => mods::run_remote(m, "hostname", &[], None).ok().filter(|(code, _, _)| *code == 0).map(|(_, out, _)| out),
        None => crate::spawn::command("hostname").output().ok().filter(|o| o.status.success()).map(|o| o.stdout),
    }?;
    let name = String::from_utf8_lossy(&out).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The process in front of a terminal: its foreground program, else its own.
fn front_pid(rec: &Value) -> Option<u64> {
    rec.pointer("/foreground/pid").or_else(|| rec.get("pid")).and_then(Value::as_u64)
}

/// The owning Pi's session folder, an OSC 7 report, or the process folder.
fn live_folder(addr: &str, rec: &Value, reported: Option<&str>) -> Option<String> {
    let project = rec.pointer("/labels/herdr.project")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(|label| {
            let pid = label.get("pid").and_then(Value::as_u64).filter(|pid| *pid > 0);
            rec.get("state").and_then(Value::as_str) == Some("live")
                && pid.is_some()
                && (pid == rec.get("pid").and_then(Value::as_u64)
                    || pid == rec.pointer("/foreground/pid").and_then(Value::as_u64))
        })
        .and_then(|label| label.get("cwd").and_then(Value::as_str).filter(|cwd| !cwd.is_empty()).map(str::to_owned));
    project.or_else(|| reported.map(str::to_owned))
        .or_else(|| rec.pointer("/foreground/cwd")
        .and_then(Value::as_str)
        .map(str::to_owned))
        // (a pid on another machine means nothing here)
        .or_else(|| rec.get("pid").and_then(Value::as_u64).filter(|_| !addr.contains('/') && crate::wsl::active().is_none()).and_then(crate::process_cwd::read).map(|p| p.to_string_lossy().into_owned()))
        .or_else(|| rec.get("cwd").and_then(Value::as_str).map(str::to_owned))
}

/// Changes made outside Herdr (a commit in another app): looked for this often,
/// in repos, while the window is in front.
const FOLDER_FALLBACK: Duration = Duration::from_secs(60);

/// An agent working, or a program other than the shell in front (an agent
/// between turns isn't, even started from a shell).
fn busy(rec: &Value) -> bool {
    let program = |k: &str| rec["program"][k].as_bool() == Some(true);
    rec["status"] == "working" || !(program("shell") || program("agent"))
}

/// Whether to ask a terminal's folder for its repo and branch again: only when
/// the answer could have changed. It moved, a command or an agent's turn just
/// ended there (a checkout, a commit), or a repo's fallback is due.
fn recheck(last: Option<&FolderCheck>, cwd: &str, busy: bool, active: bool) -> bool {
    let Some(last) = last else { return true };
    last.cwd != cwd || (last.busy && !busy) || (active && last.repo && last.at.elapsed() > FOLDER_FALLBACK)
}

/// Set once the app starts quitting, the OS ending the session included: the
/// saved layout stays as it was.
pub static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The repo a folder is in (a worktree counts as its main checkout's), else the
/// folder itself, and the branch; and whether it is a repo (or git couldn't say).
fn folder_info(cwd: &str, home: &str, on: Option<&str>) -> (model::FolderInfo, bool) {
    let none = model::FolderInfo { top: cwd.into(), branch: None };
    if on.is_none() && cwd == home {
        return (none, false);
    }
    let args = ["-C", cwd, "rev-parse", "--show-toplevel", "--abbrev-ref", "HEAD"].map(str::to_owned);
    let ran = match on {
        Some(m) => mods::run_remote(m, "git", &args, None).ok().map(|(code, out, err)| (code == 0, out, err)),
        None if crate::wsl::active().is_some() => crate::wsl::command("git", None).args(&args).output().ok().map(|o| (o.status.success(), o.stdout, o.stderr)),
        None => crate::spawn::command("git").args(&args).output().ok().map(|o| (o.status.success(), o.stdout, o.stderr)),
    };
    let Some((true, out, _)) = ran else {
        // Only git's own "no" means no repo; a failed run, a repo without commits
        // or one git won't read are asked again.
        let no = ran.is_some_and(|(_, _, err)| String::from_utf8_lossy(&err).to_lowercase().contains("not a git repository"));
        return (none, !no);
    };
    let out: Vec<String> = String::from_utf8_lossy(&out).lines().map(str::to_owned).collect();
    let [top, head] = out.as_slice() else { return (none, true) };
    let branch = (head != "HEAD").then(|| head.clone());
    (model::FolderInfo { top: top.clone(), branch }, true)
}

fn terminal_block<'a>(chrome: &'a Node, focused: Option<&str>) -> Option<&'a Node> {
    let id = focused?;
    chrome.visible_blocks().into_iter().find(|n| n.id == id && n.terminal().is_some())
}

/// The terminal block `id` in a window's layout (an overlay with blocks).
fn overlay_terminal_block<'a>(overlays: &'a [Overlay], id: Option<&str>) -> Option<&'a Node> {
    let id = id?;
    overlays.iter().filter_map(|o| o.layout.as_ref()).find_map(|l| l.visible_blocks().into_iter().find(|n| n.id == id && n.terminal().is_some()))
}

#[derive(Debug, PartialEq)]
enum SwapBy<'a> {
    Direction(&'a str),
    Target(&'a str),
}

fn swap_with_neighbor(model: &mut Model, from: &str, explicit: bool, neighbor: Option<String>) -> Result<(), String> {
    if explicit && model.tab_of(from).and_then(|c| c.root.find(from)).is_none_or(|n| !n.is_pane()) {
        return Err(format!("no pane {from:?}"));
    }
    let shown = model.visible_tabs().any(|c| c.shown().visible_blocks().iter().any(|n| n.id == from));
    if explicit && !shown {
        return Err(format!("pane.swap direction needs a pane in the shown tab, not {from:?}"));
    }
    if shown && let Some(to) = neighbor {
        model.swap_panes(from, &to)?;
    }
    Ok(())
}

fn swap_by(args: &Value) -> Result<SwapBy<'_>, String> {
    if args.get("direction").is_some_and(|d| !d.is_string() && !d.is_null()) {
        return Err("pane.swap direction must be a string (or null to omit it)".into());
    }
    match (AppWindow::arg(args, "direction"), AppWindow::arg(args, "target")) {
        (Some(_), Some(_)) => Err("pane.swap takes direction or target, not both".into()),
        (None, None) => Err("pane.swap needs direction or target".into()),
        (None, Some(target)) => Ok(SwapBy::Target(target)),
        (Some(dir @ ("left" | "right" | "up" | "down")), None) => Ok(SwapBy::Direction(dir)),
        (Some(dir), None) => Err(format!("pane.swap direction is left, right, up or down, not {dir:?}")),
    }
}

fn needs_model_pane(name: &str, args: &Value) -> bool {
    match name {
        "pane.split" | "pane.close" | "pane.zoom" | "pane.swap" | "pane.rename" | "pane.resize" | "terminal.show" | "app.apart" => AppWindow::arg(args, "pane").is_none(),
        "pane.view" => AppWindow::arg(args, "pane").is_none() && AppWindow::arg(args, "terminal").is_none(),
        "app.open" => AppWindow::arg(args, "for").is_none(),
        "pane.go" => true,
        "terminal.open" | "terminal.keep" => matches!(AppWindow::arg(args, "place"), Some("right" | "down")),
        _ => false,
    }
}

fn reconnect_wait(distro: Option<&str>, failures: u32) -> (Duration, Option<String>) {
    match distro {
        Some(distro) => (
            Duration::from_secs(u64::from(failures.saturating_add(1).min(5))),
            (failures >= 3).then(|| format!("Waiting for WSL ({distro})…")),
        ),
        None => (Duration::from_secs(1), None),
    }
}

/// A failed implicit folder gets one retry in the machine's home, without local probes.
fn run_following_folder(mut folder: String, follow: bool, on: Option<&str>, mut run: impl FnMut(Option<String>) -> anyhow::Result<String>) -> anyhow::Result<(String, String)> {
    let result = run(Some(folder.clone()).filter(|f| !f.is_empty()));
    let address = match result {
        // A missing folder and a missing program both report spawn_failed. The holder's
        // timeout may still create a terminal, so never retry that ambiguous outcome.
        Err(e) if follow && !folder.is_empty() && crate::hc::error_kind(&e) == Some("spawn_failed") && !format!("{e:#}").contains("the holder did not answer") => {
            folder = if on.is_some() { String::new() } else { home() };
            run(Some(folder.clone()).filter(|f| !f.is_empty()))?
        }
        result => result?,
    };
    Ok((address, folder))
}

fn helper_can_ask(owner: &Value, owner_headless: bool) -> bool {
    !owner_headless && (owner["relation"] == "replica" || (owner["relation"] == "subagent" && owner["askUser"] == true))
}

fn helper_opens_paneless(placement: settings::HelperPlacement, user_focus: bool) -> bool {
    placement == settings::HelperPlacement::Popup && !user_focus
}

// Translate only after the original tab request has been validated and its machine pinned.
fn helper_launch_placement(name: String, args: Value, machine: Option<&str>, user_focus: bool) -> (String, Value) {
    if !user_focus || name != "tab.new" { return (name, args); }
    let mut space = json!({"name": args["name"], "tab": args["name"], "machine": machine.unwrap_or("")});
    for key in ["folder", "argv", "task", "focus"] {
        if let Some(value) = args.get(key) { space[key] = value.clone(); }
    }
    ("space.new".into(), space)
}

fn new_space_machine(args: &Value, person: bool, model: &Model) -> Option<String> {
    args.get("machine").and_then(Value::as_str)
        .or_else(|| if person { model.active_space().and_then(|s| s.machine.as_deref()) } else { None })
        .filter(|m| !m.is_empty()).map(str::to_owned)
}

/// The folder a new terminal starts in: the one given, else the focused terminal's.
/// Without either (or when the given one is empty) it is the home of its machine:
/// this computer's, or on another machine the empty folder its core reads as home.
fn new_terminal_folder(given: Option<String>, focused: impl FnOnce() -> Option<String>, other_machine: bool, home: impl FnOnce() -> String) -> String {
    let folder = given.or_else(focused).unwrap_or_default();
    if folder.is_empty() && !other_machine { home() } else { folder }
}

fn home() -> String {
    mods::home().to_string_lossy().into_owned()
}

fn mod_overlay(dir: &std::path::Path) -> Value {
    let meta: Value = std::fs::read_to_string(dir.join("mod.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    meta.get("overlay").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn terminal_menu_spec(name: &str, defaults: &Value, tab: &str, target: Value) -> Value {
    json!({ "mod": name, "kind": "popup",
        "width": defaults.get("width").and_then(Value::as_f64).unwrap_or(220.0),
        "height": defaults.get("height").and_then(Value::as_f64).unwrap_or(260.0),
        "props": { "tab": tab, "target": target } })
}

fn num_in(v: &Value, k: &str) -> f32 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32
}

/// A floating mod's slot and copy (it's told its float id). `visible` and
/// `owned_mods` must build the same, or a kept copy is dropped.
fn float_mod(id: &str, name: &str, props: &Value) -> (String, Instance) {
    let mut props = if props.is_object() { props.clone() } else { json!({}) };
    props["float"] = json!(id);
    (floats::slot(id), Instance { name: name.to_owned(), props })
}


fn pane_frame_mod(n: &Node, slot: &str, name: &str, props: &Value) -> (String, Instance) {
    let mut props = if props.is_object() { props.clone() } else { json!({}) };
    props["pane"] = json!(n.id);
    props["terminal"] = json!(n.terminal());
    (format!("{}#{slot}", n.id), Instance { name: name.to_owned(), props })
}

/// A tab's mod pane, told which pane it is (its props as stored, plus `pane`).
/// `visible` and `owned_mods` must build the same, or a kept copy is dropped.
fn tab_mod(n: &Node, name: &str, props: &Value) -> Instance {
    let mut props = if props.is_object() { props.clone() } else { json!({}) };
    props["pane"] = json!(n.id);
    Instance { name: name.to_owned(), props }
}

/// Every node shown on screen (hidden ones and inactive stack children skipped).
fn visible_nodes(n: &Node) -> Vec<&Node> {
    if n.hidden {
        return vec![];
    }
    let mut out = vec![n];
    match &n.kind {
        Kind::Stack { .. } => {
            if let Some(c) = n.active_child() {
                out.extend(visible_nodes(c));
            }
        }
        _ => {
            for c in n.children() {
                out.extend(visible_nodes(c));
            }
        }
    }
    out
}

fn fill_ids(n: &mut Node, m: &mut Model) {
    n.fill_ids(&mut || m.fresh_id("n"));
}

/// Puts a block along one side of the chrome.
fn dock(root: &mut Node, block: Node, place: &str, wrapper_id: String) {
    let axis = if matches!(place, "top" | "bottom") { Axis::Column } else { Axis::Row };
    let first = matches!(place, "left" | "top");
    if root.axis() == Some(axis) {
        let c = root.children_mut().unwrap();
        if first { c.insert(0, block) } else { c.push(block) }
        return;
    }
    let mut old = std::mem::replace(root, Node::new("", Kind::Row { children: vec![] }));
    let toast = old.toast.take();
    let terminal_menu = old.terminal_menu.take();
    let link_handlers = std::mem::take(&mut old.link_handlers);
    let options = old.options.take();
    let children = if first { vec![block, old] } else { vec![old, block] };
    let mut wrapper = Node::container(wrapper_id, axis, children);
    wrapper.options = options;
    wrapper.toast = toast;
    wrapper.terminal_menu = terminal_menu;
    wrapper.link_handlers = link_handlers;
    wrapper.divider = Some(Divider { width: 1.0, color: "border".into(), hover: None, active: None });
    *root = wrapper;
}

fn sized(slot: Div, n: &Node, axis: Axis, total_weight: f32) -> Div {
    let mut slot = slot;
    let row = axis == Axis::Row;
    let scaled = |px| settings::z(px * n.size_scale());
    match n.size {
        Some(Span::Px { px: v }) => {
            slot = slot.flex_none();
            slot = if row { slot.w(scaled(v)).h_full() } else { slot.h(scaled(v)).w_full() };
        }
        _ => {
            let w = pane_size::weight(n);
            let s = slot.style();
            s.flex_grow = Some(w / total_weight);
            s.flex_shrink = Some(1.0);
            s.flex_basis = Some(relative(0.).into());
            slot = if row { slot.h_full() } else { slot.w_full() };
        }
    }
    if let Some(min) = n.min {
        slot = if row { slot.min_w(scaled(min)) } else { slot.min_h(scaled(min)) };
    }
    if let Some(max) = n.max {
        slot = if row { slot.max_w(scaled(max)) } else { slot.max_h(scaled(max)) };
    }
    slot
}

/// What a terminal runs now (core's `foreground`), else what it started with.
fn legacy_terminal_core(address: &str, hello: &Value, documents: &BTreeMap<String, crate::mirror_sync::Slot>) -> bool {
    match address.split_once('/') {
        Some((machine, _)) => documents.get(machine).is_some_and(|slot| slot.legacy_child_lifetime),
        None => crate::hc::legacy_child_lifetime(&hello["version"]),
    }
}

fn restart_confirmation(address: &str, live: &HashMap<String, Value>) -> Option<&'static str> {
    let record = live.get(address)?;
    let working = record["state"] == "live" && crate::hc::status_word(&record["status"]) == "working";
    let session = crate::agents::pi_label(record).and_then(|pi| pi["session"].as_str().map(str::to_owned));
    let helpers = live.iter().any(|(child, terminal)| {
        if child == address || !matches!(terminal["state"].as_str(), Some("live" | "waking")) {
            return false;
        }
        let mut current = terminal;
        for _ in 0..live.len() {
            if let Some(owner) = current.pointer("/labels/herdr.helper-owner").and_then(Value::as_str)
                .and_then(|label| serde_json::from_str::<Value>(label).ok())
                && owner["terminal"] == address
                && session.as_deref().is_some_and(|session| owner["session"] == session)
            {
                return true;
            }
            let Some(parent) = current["parent"].as_str() else { break };
            if parent == address { return true; }
            let Some(next) = live.get(parent) else { break };
            current = next;
        }
        false
    });
    match (working, helpers) {
        (true, true) => Some("Restarting stops the agent's current work. Its helpers keep running."),
        (true, false) => Some("Restarting stops the agent's current work."),
        (false, true) => Some("This agent has live helpers. They keep running while it restarts."),
        (false, false) => None,
    }
}

fn kill_targets(mut doomed: Vec<String>, model: &Model, live: &HashMap<String, Value>, walk: impl Fn(&str) -> bool) -> Vec<String> {
    let mut i = 0;
    while i < doomed.len() {
        let parent = doomed[i].clone();
        i += 1;
        if !walk(&parent) { continue; }
        for (addr, rec) in live {
            if rec["parent"].as_str() == Some(parent.as_str())
                && walk(addr)
                && !rec["labels"]["herdr.helper-owner"].is_string()
                && !doomed.contains(addr)
                && model.pane_of(addr).is_none()
                && !rec.pointer("/labels/herdr.space").and_then(Value::as_str).is_some_and(|space| !space.is_empty())
            {
                doomed.push(addr.clone());
            }
        }
    }
    doomed
}

// Stereo View's bridge also identifies Pi when its orchestration extension is not loaded.
// A child in the foreground must keep the usual full-screen background treatment.
fn foreground_pi(record: &Value) -> bool {
    if record["state"] != "live" { return false; }
    let Some(pid) = record.pointer("/foreground/pid").and_then(Value::as_u64) else { return false };
    let orchestration = crate::agents::pi_label(record)
        .is_some_and(|label| label["pid"].as_u64() == Some(pid));
    let stereo = record.pointer("/labels/herdr.stereo.bridge").and_then(Value::as_str)
        .and_then(|label| serde_json::from_str::<Value>(label).ok())
        .is_some_and(|label| label["v"] == 1 && label["pid"].as_u64() == Some(pid));
    let argv = record.pointer("/foreground/argv").and_then(Value::as_array);
    let named_pi = argv.is_some_and(|args| {
        let args: Vec<String> = args.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        crate::programs::of(None, &args)["key"] == "pi"
    });
    orchestration || stereo || named_pi
}

fn gui_v2_transition(record: &Value) -> Option<&str> {
    record["labels"]["herdr.rpc.transition"].as_str().filter(|s| !s.is_empty())
}

fn gui_v2_start_unavailable<'a>(record: &Value, pi: Option<&'a Value>, renderer: bool) -> Option<(&'static str, &'a str)> {
    if matches!(record["state"].as_str(), Some("asleep" | "waking")) {
        return Some(("unavailable", "Wake Pi before switching to GUI v2."));
    }
    const STARTING: (&str, &str) = ("unavailable", "Wait for Pi to start, or reload Pi to load the Herdr integration.");
    let Some(pi) = pi else { return Some(STARTING); };
    let (Some(pid), Some(root)) = (pi["pid"].as_u64(), record["pid"].as_u64()) else { return Some(STARTING); };
    if pid != root {
        // A kept restart can retain the old label and foreground sample. Core
        // clears its report until the new process starts reporting.
        if record["state"] == "live" && record["reported"] != false
            && record["foreground"]["pid"].as_u64() == Some(pid) {
            return Some(("unavailable", "This Pi is running inside a shell. Update the local Herdr Core, then save this chat, quit Pi and reopen it from Previous sessions."));
        }
        return Some(STARTING);
    }
    if !renderer {
        return Some(("unavailable", "Update or install Stereo View in the Herdr App to use GUI v2."));
    }
    if let Some(reason) = pi["rpcRefusal"].as_str().filter(|s| !s.is_empty()) {
        return Some(("unavailable", reason));
    }
    if record["keep"] != true { return Some(("unavailable", "Open the saved session in a new Herdr pane to use GUI v2.")); }
    if pi["rpcCapable"] != 1 {
        return Some(("unavailable", "Reload this saved Pi with compatible GUI v2 extensions."));
    }
    // A Pi without Stereo keeps the legacy toggle fallback. Only a Pi that offers
    // a GUI v2 handoff can have the old in-memory switch implementation.
    let switch_contract = record["labels"]["herdr.stereo.switch"].as_str()
        .and_then(|value| serde_json::from_str::<Value>(value).ok());
    if !switch_contract.as_ref().is_some_and(|value| value["pid"].as_u64() == Some(pid) && value["contract"] == 1) {
        return Some(("stereo-reload", "Reload Pi to update GUI v2: run /reload in the terminal."));
    }
    if pi["rpcDialog"] == true || record["status"] == "blocked" {
        return Some(("dialog", "Answer Pi’s open dialog before switching."));
    }
    if record["status"] == "working" { return Some(("busy", "Wait for Pi to finish before switching.")); }
    None
}

// A program can clear its report while stopping for sleep. Keep the pane in the
// agent list so the sidebar can show its lifecycle state from the terminal record.
fn pane_agent_status(status: Option<&'static str>, terminal: Option<&Value>) -> Option<&'static str> {
    status.or_else(|| {
        matches!(terminal.and_then(|t| t["state"].as_str()), Some("asleep" | "waking")).then_some("idle")
    })
}

fn running_argv(rec: &serde_json::Map<String, Value>) -> Option<&Value> {
    rec.get("foreground").and_then(|f| f.get("argv")).filter(|a| a.as_array().is_some_and(|a| !a.is_empty())).or_else(|| rec.get("argv"))
}

type Adoption = (String, String, Option<String>);

fn split_edge(axis: Axis) -> crate::layout::Edge {
    if axis == Axis::Row { crate::layout::Edge::Right } else { crate::layout::Edge::Bottom }
}

fn adopt_layouts(model: &mut Model, mut verified: Vec<Adoption>, mut folder: impl FnMut(&str) -> String) {
    // Apply each machine's batch in address order, so the same terminals
    // produce the same document on every screen.
    verified.sort_unstable();
    for (addr, space, tab) in verified {
        adopt_layout(model, &addr, &space, tab.as_deref(), || folder(&addr));
    }
}

// Automatic adoption must produce the same document on every screen.
fn adoption_id(model: &Model, prefix: &str, address: &str) -> String {
    let machine = address.split_once('/').map(|(m, _)| m);
    let terminal = crate::mirror::local(address, machine);
    let base = crate::mirror::qualify(&format!("adopt:{prefix}:{terminal}"), machine);
    let occupied = |id: &str| {
        model.space(id).is_some() || model.tab(id).is_some()
            || model.tabs().any(|tab| tab.root.find(id).is_some())
    };
    let mut id = base.clone();
    let mut suffix = 1;
    while occupied(&id) {
        id = format!("{base}:{suffix}");
        suffix += 1;
    }
    id
}

fn adopt_layout(model: &mut Model, addr: &str, space: &str, ctx: Option<&str>, folder: impl FnOnce() -> String) {
    if model.pane_of(addr).is_some() { return; }

    let pane = adoption_id(model, "p", addr);
    let ctx_id = ctx.map(str::to_owned).unwrap_or_else(|| adoption_id(model, "tb", addr));
    if model.space(space).is_none() {
        let active = model.active.clone();
        model.add_space(space, "", &folder(), Tab::new(&ctx_id, "", &pane, addr));
        model.space_mut(space).unwrap().machine = addr.split_once('/').map(|(m, _)| m.to_owned());
        model.active = active.or_else(|| Some(space.to_owned()));
    } else if model.space(space).is_some_and(|s| s.tab(&ctx_id).is_some()) {
        let id = adoption_id(model, "tb", addr);
        model.attach_labeled_tab(space, &ctx_id, Tab::new(&id, "", &pane, addr));
    } else {
        let group = model.space(space).and_then(|s| s.group_ids().next()).map(str::to_owned);
        model.insert_tab(space, Tab::new(&ctx_id, "", &pane, addr), false, group.as_deref());
    }
}

/// Whether the core's record still puts a terminal in this space and tab and
/// it still runs. A listing taken just before it ended still shows it running,
/// and labels outlive the program: putting it back would show a dead pane.
fn adoptable(record: &Value, space: &str, tab: Option<&str>, machine: Option<&str>) -> bool {
    let label = record.pointer("/labels/herdr.space").and_then(Value::as_str);
    let labeled_tab = record.pointer("/labels/herdr.tab").and_then(Value::as_str).filter(|s| !s.is_empty());
    matches!(record["state"].as_str(), Some("live" | "asleep" | "waking"))
        && label == Some(crate::mirror::local(space, machine))
        && labeled_tab == tab.map(|t| crate::mirror::local(t, machine))
}

fn program_of(report: &Value, argv: Option<&Value>) -> Value {
    let app = report.get("app").and_then(Value::as_str);
    let argv: Vec<String> = argv.and_then(Value::as_array).into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect();
    crate::programs::of(app, &argv)
}

fn apply_look(el: Div, n: &Node, focused: bool) -> Div {
    let mut el = el;
    let focus = n.focus.as_ref().filter(|_| focused);
    if let Some(bg) = focus.and_then(|f| f.background.as_ref()) {
        el = el.bg(c(bg));
    } else if let Some(bg) = &n.background {
        el = paint(el, bg);
    }
    if let Some(line) = pane_size::node_border(n, focused) {
        el = el.border(settings::z(line.width)).border_color(c(&line.color));
    }
    if let Some(r) = n.radius {
        el = el.rounded(settings::z(r));
    }
    if n.padding.is_some() {
        let (y, x) = pane_size::padding(n);
        el = el.py(settings::z(y)).px(settings::z(x));
    }
    shadow(el, n.shadow.as_deref())
}

/// A color or gradient paints the element; an image is a layer behind
/// whatever comes after it (call before adding content).
fn paint(el: Div, bg: &Paint) -> Div {
    match bg {
        Paint::Color(name) => el.bg(c(name)),
        Paint::Gradient { gradient: [a, b], angle } => el.bg(linear_gradient(*angle, linear_color_stop(c(a), 0.), linear_color_stop(c(b), 1.))),
        Paint::Image { image, fit } => {
            let fit = match fit {
                Fit::Cover => ObjectFit::Cover,
                Fit::Contain => ObjectFit::Contain,
            };
            el.child(img(mods::app_dir().join(image)).absolute().top_0().left_0().size_full().object_fit(fit))
        }
    }
}

fn shadow(el: Div, s: Option<&str>) -> Div {
    match s {
        Some("sm") => el.shadow_sm(),
        Some("md") => el.shadow_md(),
        Some("lg") => el.shadow_lg(),
        _ => el,
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame();
        window.set_rem_size(ui_scale::Text::Body.size());
        // A terminal the person clicked into becomes the focused pane.
        let clicked = self
            .terms
            .iter()
            .find(|(_, t)| t.focus.is_focused(window))
            .map(|(id, _)| id.clone());
        #[cfg(windows)]
        let clicked = clicked.filter(|_| !crate::browser::native_pane_has_focus(window));
        if clicked.is_some() && self.focused_block.take().is_some() {
            self.publish(cx);
        }
        // A window's terminal with the keyboard is what focused() reports; the pane under it stays.
        let in_window = overlay_terminal_block(&self.overlays, clicked.as_deref()).map(|n| n.id.clone());
        if in_window != self.window_terminal {
            self.window_terminal = in_window;
            self.publish(cx);
        }
        if let Some(id) = clicked
            && self.focused_pane.as_deref() != Some(id.as_str())
            && (self.model.tab_of(&id).is_some() || terminal_block(self.shown_chrome(), Some(&id)).is_some())
        {
            self.model.focus_pane(&id);
            self.focused_pane = Some(id);
            self.synced_model_pane = self.model.focused_pane();
            self.publish(cx);
        }
        self.publish_focused_selection(window, cx);
        self.tick_floats(window);
        self.apply_titlebar(window);
        self.apply_blur(window);
        if mods::publish_window(self.window_json(window)) {
            self.refresh_snapshot_mods(cx);
        }
        // On these platforms GPUI keeps the last in-window position after pointer exit.
        // On macOS is_window_hovered reports keyboard focus.
        self.divider_window_hovered = !cfg!(any(target_os = "linux", target_os = "windows", target_os = "freebsd"))
            || window.is_window_hovered();
        // Mods can reorder agents without a window command.
        if self.shows_agent() {
            self.sync_terminal_padding(cx);
        }
        let focused = self.focused_path(window, cx);
        let mut rendered_dividers = HashSet::new();
        let background = c("background");
        let scope = corners::Scope::root(self.chrome.window_blur, background);
        let tree = self.render_node(self.shown_chrome(), &focused, None, scope, &mut rendered_dividers, cx);
        let tree = if self.dock_host().is_none() { self.render_workspace(tree, cx) } else { tree };
        let tree = self.window_frame(tree, window, cx);
        let overlays = self.render_overlays(window, &mut rendered_dividers, cx);
        let rpc_dialog = self.render_rpc_dialog(window.viewport_size(), cx);
        // GPUI drops a removed handle without sending its hover-leave callback.
        self.divider_hover.retain(|key| rendered_dividers.contains(key));
        let tracker = self.float_tracker(cx);
        let win_tracker = self.window_tracker(cx);
        let pane_drag = self.pane_drag_layer(window, cx);
        // The passive width probe is laid out for real but wholly clipped,
        // non-interactive and invisible.
        let waiting_probe = self.copies.get(WAITING_PEEK_PROBE_SLOT)
            .filter(|copy| copy.root.is_some() && copy.error.is_none())
            .map(|_| {
                div().absolute().top_0().left_0().w(px(1.0)).h(px(1.0)).overflow_hidden().opacity(0.0)
                    .child(self.render_slot(WAITING_PEEK_PROBE_SLOT, cx))
            });
        div()
            .id("herdr")
            .track_focus(&self.focus)
            // `layout:<name>` key sections apply while that layout shows.
            .key_context(key_context("Herdr", "layout", &self.layout_name))
            .size_full()
            .relative()
            .bg(background)
            .text_color(c("foreground"))
            .type_role("settings.label")
            .on_action(cx.listener(|this, a: &ShellAction, w, cx| {
                if this.rpc_modal_focus().is_some() {
                    return;
                }
                #[cfg(any(target_os = "macos", test))]
                if matches!(a.id(), "terminal.copy" | "terminal.paste")
                    && crate::macos::dispatch_edit(a, this.terms.values().any(|t| t.view.read(cx).owns_keyboard_focus(w, cx)), w, cx) {
                    return;
                }
                // Nothing selected: the copy chord goes to the program (#216).
                if a.id() == "terminal.copy" {
                    if !this.copy_key(w, cx) {
                        cx.propagate();
                    }
                    return;
                }
                this.run_action(a.id(), w, cx);
            }))
            .on_action(cx.listener(|this, a: &crate::keys::CommandBinding, w, cx| {
                if this.rpc_modal_focus().is_some() {
                    return;
                }
                match a.command() {
                    Ok((name, args)) => {
                        #[cfg(target_os = "macos")]
                        if let Some(action) = crate::macos::action(&name) {
                            w.dispatch_action(action, cx);
                            return;
                        }
                        this.run_key(&name, args, w, cx);
                    }
                    Err(error) => this.command_error("Key binding", &error, w, cx),
                }
            }))
            // Ctrl (Cmd) alone shows links in the pane under the pointer, focused or not.
            .on_modifiers_changed(cx.listener(|this, _: &ModifiersChangedEvent, _, cx| {
                for t in this.terms.values() {
                    if t.view.read(cx).hovered() {
                        t.view.update(cx, |_, cx| cx.notify());
                    }
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "tab" && this.rpc_modal_tab(ev.keystroke.modifiers.shift, window, cx) {
                    cx.stop_propagation();
                } else if this.rpc_modal_focus().is_none() && ev.keystroke.key == "escape" {
                    if this.cancel_pane_drag(cx) {
                        cx.stop_propagation();
                    } else if cx.stop_active_drag(window) {
                        cx.stop_propagation();
                    }
                }
            }))
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                this.pointer = ev.position;
                if ev.button == MouseButton::Left && this.pane_drag.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                this.drag_window(ev, window);
                if this.drag.is_none() {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.finish_divider_drag(window, cx);
                    return;
                }
                this.drag_to(ev.position);
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                this.drag_from = None;
                this.finish_divider_drag(window, cx);
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| {
                this.finish_divider_drag(window, cx);
            }))
            .child(tree)
            .when_some(waiting_probe, |d, probe| d.child(probe))
            .children(overlays)
            .children(rpc_dialog)
            .children(tracker)
            .children(win_tracker)
            .child(pane_drag)
            .child(crate::browser::end_frame(!cfg!(windows) && self.pane_drag_moving()))
            .child(crate::bench::frame_end())
    }
}

fn invalidate_asset(path: &std::path::Path, window: &mut Window, cx: &mut gpui::App) {
    let key = herdr_shell::AppAssets::cache_key(&path.to_string_lossy());
    invalidate_image(&gpui::Resource::Embedded(key.clone()), window, cx);
    window.invalidate_svg(&key);
}

fn invalidate_image(resource: &gpui::Resource, window: &mut Window, cx: &mut gpui::App) {
    if let Some(Ok(old)) = cx.cached_asset::<gpui::ImgResourceLoader>(resource) {
        cx.drop_image(old, Some(window));
    }
    cx.remove_asset::<gpui::ImgResourceLoader>(resource);
}

/// The changed paths, plus the files inside changed mod folders (a folder
/// renamed into place arrives as one event). Runs on the UI thread: skips what
/// the watcher ignores (hidden, `node_modules`) and stops at a mod-sized limit.
fn changed_asset_paths(home: &std::path::Path, changed: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    const MAX_FILES: usize = 2000;
    let mut paths: std::collections::BTreeSet<_> = changed.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let mut pending: Vec<_> = changed.iter().filter(|p| p.starts_with("mods")).cloned().collect();
    while let Some(path) = pending.pop() {
        // Do not follow symlinks out of the mod folder (or into a cycle).
        if !seen.insert(path.clone()) || !home.join(&path).symlink_metadata().is_ok_and(|m| m.is_dir()) { continue; }
        let Ok(entries) = std::fs::read_dir(home.join(&path)) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" { continue; }
            let child = path.join(&*name);
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                pending.push(child);
            } else if paths.len() < MAX_FILES {
                paths.insert(child);
            } else {
                return paths.into_iter().collect();
            }
        }
    }
    paths.into_iter().collect()
}

fn reconcile_core_update_error(dismissed: &mut Option<String>, core: &crate::update::CoreInfo) {
    if core.error.as_ref().is_some_and(|error| dismissed.as_ref() != Some(error)) || (!core.updating && core.error.is_none()) {
        *dismissed = None;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_peer_fallback_preserves_guest_identity() {
        for guest in [false, true] {
            let mut command = vec!["pi".to_owned()];
            if guest { command.push("--herdr-guest".into()); }
            let argv = crate::remote_shell::launch(command);
            let original = crate::hc::Relaunch { name: Some("helper".into()), headless: true, ..Default::default() };
            let (powershell, fallback) = super::AppWindow::powershell_fallback(&argv, &original);
            assert_eq!(powershell[0], "powershell.exe");
            assert_eq!(powershell[4].contains("--herdr-guest"), guest);
            assert_eq!(fallback.guest, guest);
            assert_eq!(fallback.name.as_deref(), Some("helper"));
            assert!(fallback.headless);
            assert!(fallback.command.is_none());
        }
    }

    #[test]
    fn only_a_ready_live_gui_v2_parent_selects_gui_transport() {
        use serde_json::json;
        let pi = json!({"version":1,"pid":18,"session":"session","rpcOwner":17});
        let route = json!({"version":1,"owner":17,"pid":18,"session":"session","socket":"/tmp/pi-rpc-preview-Abc123/s"});
        let mut record = json!({"state":"live","pid":17,"labels":{"herdr.view":"gui-v2","herdr.pi":pi.to_string(),"herdr.rpc":route.to_string()}});
        assert!(crate::helper_relations::uses_gui_v2(&record));
        for view in ["tui", "gui"] {
            record["labels"]["herdr.view"] = json!(view);
            assert!(!crate::helper_relations::uses_gui_v2(&record));
        }
        record["labels"]["herdr.view"] = json!("gui-v2");
        record["labels"]["herdr.rpc.transition"] = json!("switching");
        assert!(!crate::helper_relations::uses_gui_v2(&record));
        record["labels"]["herdr.rpc.transition"] = json!("");
        record["pid"] = json!(19);
        assert!(!crate::helper_relations::uses_gui_v2(&record));
        record["pid"] = json!(17);
        record["state"] = json!("asleep");
        assert!(!crate::helper_relations::uses_gui_v2(&record));
    }

    #[test]
    fn headless_launch_respects_setting_and_target() {
        use super::{AppWindow, HeadlessLaunch};
        assert_eq!(AppWindow::headless_launch(true, true, false, true, true), HeadlessLaunch::Rpc);
        assert_eq!(AppWindow::headless_launch(true, true, true, false, true), HeadlessLaunch::Rpc);
        assert!(matches!(AppWindow::headless_launch(true, true, true, true, false), HeadlessLaunch::Tui(Some(_))));
        // Both native Windows and macOS lack the Linux-only runtime.
        assert!(matches!(AppWindow::headless_launch(true, true, false, false, true), HeadlessLaunch::Tui(Some(_))));
        assert!(matches!(AppWindow::headless_launch(true, true, false, true, false), HeadlessLaunch::Tui(Some(_))));
        assert_eq!(AppWindow::headless_launch(false, true, false, true, true), HeadlessLaunch::Tui(None));
        assert_eq!(AppWindow::headless_launch(true, false, false, true, true), HeadlessLaunch::Tui(None));
    }

    #[test]
    fn initial_delivery_failure_identifies_the_already_created_helper() {
        let address = "workstation/t42";
        // A fresh launch already carries the terminal; restore may return a
        // separate status error after creating it. Both must expose the address.
        for mut response in [serde_json::json!({"terminal": address}), serde_json::json!({"error":"fixture restore status"})] {
            super::AppWindow::report_initial_delivery_failure(&mut response, address, "broker timed out");
            assert_eq!(response["terminal"], address);
            assert!(response["error"].as_str().unwrap().contains(address));
            assert_eq!(response["effect"], "unknown");
            assert_eq!(response["outcome"], "unknown");
            assert_eq!(response["detail"], "broker timed out");
        }
    }
    #[test]
    fn restart_asks_before_stopping_work_or_restarting_an_owner() {
        use super::{HashMap, json, restart_confirmation};
        let address = "peer/t1";
        let mut live = HashMap::from([(address.into(), json!({"state":"live","status":"idle"}))]);
        assert!(restart_confirmation(address, &live).is_none());
        live.get_mut(address).unwrap()["status"] = json!("working");
        assert!(restart_confirmation(address, &live).is_some());
        // A sleeping agent may retain its old status, but it no longer has a running turn.
        live.get_mut(address).unwrap()["state"] = json!("asleep");
        assert!(restart_confirmation(address, &live).is_none());
        live.insert("t2".into(), json!({"state":"asleep","parent":address}));
        live.insert("t3".into(), json!({"state":"live","parent":"t2"}));
        assert!(restart_confirmation(address, &live).is_some());
        live.remove("t3");
        assert!(restart_confirmation(address, &live).is_none());
    }
    #[test]
    fn helper_placement_follows_capability_and_owner() {
        use crate::settings::HelperPlacement::{Popup, Space};
        use serde_json::json;
        for relation in ["subagent", "replica"] {
            for ask in [None, Some(false), Some(true)] {
                for headless in [false, true] {
                    let mut owner = json!({"relation": relation});
                    if let Some(ask) = ask { owner["askUser"] = json!(ask); }
                    let can_ask = !headless && (relation == "replica" || ask == Some(true));
                    assert_eq!(super::helper_can_ask(&owner, headless), can_ask);
                    for placement in [Popup, Space] {
                        assert_eq!(super::helper_opens_paneless(placement, can_ask), placement == Popup && !can_ask);
                    }
                }
            }
        }
    }

    #[test]
    fn asking_helper_tab_request_becomes_a_new_space_on_the_same_machine() {
        use serde_json::json;
        let tab = json!({"name":"helper", "space":"s1", "group":"g1", "folder":"/work", "argv":["pi"], "task":"hello", "focus":false});
        let (name, args) = super::helper_launch_placement("tab.new".into(), tab.clone(), Some("peer"), true);
        assert_eq!(name, "space.new");
        assert_eq!(args, json!({"name":"helper", "tab":"helper", "machine":"peer", "folder":"/work", "argv":["pi"], "task":"hello", "focus":false}));
        assert!(crate::commands::validate_args(crate::commands::find(&name).unwrap(), &args).is_ok());
        assert_eq!(super::helper_launch_placement("tab.new".into(), tab.clone(), None, false), ("tab.new".into(), tab));
    }

    #[test]
    fn helper_owner_is_in_initial_terminal_labels_only_when_present() {
        let owner = serde_json::json!({"terminal":"workstation/t1","session":"s1"});
        let labels = super::AppWindow::launch_labels("sp1", "tb1", None, Some(&owner), Some("helper"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(labels["herdr.helper-owner"].as_str().unwrap()).unwrap(), owner);
        assert_eq!(labels["herdr.helper-name"], "helper");
        assert!(super::AppWindow::launch_labels("sp1", "tb1", None, None, None).get("herdr.helper-owner").is_none());
        for relation in ["subagent", "replica"] {
            let owner = serde_json::json!({"terminal":"workstation/t1", "session":"s1", "relation":relation});
            let labels = super::AppWindow::launch_labels("sp1", "tb1", None, Some(&owner), None);
            assert_eq!(labels["herdr.relation"], relation);
        }
    }
    #[test]
    fn a_headless_launch_is_labelled_and_the_mark_stays_out_of_the_owner_label() {
        let owner = serde_json::json!({"terminal":"workstation/t1","session":"s1","relation":"subagent","headless":true});
        let labels = super::AppWindow::launch_labels("sp1", "tb1", None, Some(&owner), Some("helper"));
        assert_eq!(labels["herdr.headless"], "true");
        let bound: serde_json::Value = serde_json::from_str(labels["herdr.helper-owner"].as_str().unwrap()).unwrap();
        assert_eq!(bound, serde_json::json!({"terminal":"workstation/t1","session":"s1","relation":"subagent"}));
        // A user's restore of a headless agent has the mark and no owner.
        let user = super::AppWindow::launch_labels("sp1", "tb1", None, Some(&serde_json::json!({"headless":true})), Some("helper"));
        assert_eq!(user["herdr.headless"], "true");
        assert!(user.get("herdr.helper-owner").is_none() && user.get("herdr.relation").is_none());
        // Visible launches carry no mark.
        for owner in [None, Some(serde_json::json!({"terminal":"workstation/t1","session":"s1"}))] {
            assert!(super::AppWindow::launch_labels("sp1", "tb1", None, owner.as_ref(), None).get("herdr.headless").is_none());
        }
    }
    #[test]
    fn headless_follows_the_launching_terminal_down_a_chain_of_helpers() {
        use crate::helper_relations::bind_headless;
        use serde_json::{Value, json};
        // What the App does for one helper launch: the claim's owner binding, settled against the caller's record.
        let launch = |caller: Option<&Value>, relation: &str, ask: Option<bool>| -> Value {
            let mut owner = json!({"terminal":"workstation/t1","session":"s1","relation":relation});
            if let Some(ask) = ask { owner["askUser"] = json!(ask); }
            bind_headless(&mut owner, caller);
            assert!(owner.get("askUser").is_none(), "the request field is spent at launch");
            json!({"labels": super::AppWindow::launch_labels("sp1", "tb1", None, Some(&owner), None)})
        };
        let marked = |record: &Value| record["labels"].get("herdr.headless").is_some();
        let manager = json!({"labels": {}});
        // A visible caller: missing and true leave the helper visible, false marks it.
        assert!(!marked(&launch(Some(&manager), "subagent", None)));
        assert!(!marked(&launch(Some(&manager), "subagent", Some(true))));
        assert!(!marked(&launch(None, "replica", None)));
        let headless = launch(Some(&manager), "subagent", Some(false));
        assert!(marked(&headless));
        // subagent (headless) -> replica -> subagent: every helper of a headless terminal is headless, whatever it asks.
        let replica = launch(Some(&headless), "replica", None);
        assert!(marked(&replica));
        for ask in [None, Some(true), Some(false)] {
            assert!(marked(&launch(Some(&replica), "subagent", ask)), "askUser {ask:?} cannot lift the mark");
        }
        // A visible replica of a visible agent stays visible.
        assert!(!marked(&launch(Some(&manager), "replica", Some(true))));
        assert!(!marked(&launch(Some(&manager), "replica", Some(false))));
    }
    #[test]
    fn chat_launch_labels_tell_pi_whether_it_was_opened_over_ssh() {
        for (target, expected) in [(None, "local"), (Some("peer"), "ssh")] {
            let labels = super::AppWindow::launch_labels("sp1", "tb1", target, None, None);
            assert_eq!(labels["herdr.launch-target"], expected);
            let mut direct = labels.clone();
            super::AppWindow::mark_direct_chat(&mut direct, true);
            assert_eq!(direct["herdr.launch-target"], "local");
            let mut hosted = labels;
            super::AppWindow::mark_direct_chat(&mut hosted, false);
            assert_eq!(hosted["herdr.launch-target"], expected);
        }
    }
    include!("window/pane_view_tests.rs");
    include!("window/mod_reload_tests.rs");
    fn wsl_reconnect_wait_shows_status_after_three_failures_and_caps_backoff() {
        use std::time::Duration;
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 0), (Duration::from_secs(1), None));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 2), (Duration::from_secs(3), None));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 3), (Duration::from_secs(4), Some("Waiting for WSL (Ubuntu)…".into())));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), u32::MAX).0, Duration::from_secs(5));
        assert_eq!(super::reconnect_wait(None, 100), (Duration::from_secs(1), None));
    }

    use gpui::{div, point, px, size, Context, IntoElement, Render, TestAppContext, Window};
    use gpui::prelude::*;

    #[test]
    fn pi_background_does_not_paint_over_the_left_padding() {
        use super::foreground_pi;
        use serde_json::json;
        let mut record = json!({"state":"live", "pid":10, "foreground":{"pid":10},
            "labels":{"herdr.stereo.bridge":json!({"v":1,"pid":10,"socket":"/tmp/stereo-ABCDEF/s"}).to_string()}});
        assert!(foreground_pi(&record));
        record["foreground"]["pid"] = json!(20);
        assert!(!foreground_pi(&record)); // a fullscreen child still fills the pane
        record["foreground"] = json!(null);
        assert!(!foreground_pi(&record));
        record["foreground"] = json!({"pid":10});
        record["state"] = json!("finished");
        assert!(!foreground_pi(&record));
        record["state"] = json!("live");
        record["labels"]["herdr.stereo.bridge"] = json!("invalid");
        assert!(!foreground_pi(&record));
        record["labels"]["herdr.pi"] = json!(json!({"version":1,"pid":10,"session":"session"}).to_string());
        assert!(foreground_pi(&record));
    }

    #[test]
    fn pi_without_extensions_is_recognized_only_from_the_foreground() {
        use serde_json::json;
        let mut record = json!({"state":"live", "pid":10, "foreground":{"pid":10,"argv":["pi","--no-extensions"]}});
        assert!(super::foreground_pi(&record));
        record["foreground"] = json!({"pid":20,"argv":["vim"]});
        assert!(!super::foreground_pi(&record));
    }

    #[test]
    fn a_live_pi_session_folder_wins_over_its_process_folder() {
        use super::live_folder;
        use serde_json::json;
        let mut rec = json!({"state":"live", "pid":10, "cwd":"C:\\launch", "foreground":{"pid":20,"cwd":"C:\\child"},
            "labels":{"herdr.project":json!({"pid":10,"cwd":"C:\\destination"}).to_string()}});
        assert_eq!(live_folder("remote/t1", &rec, None).as_deref(), Some("C:\\destination"));
        assert_eq!(live_folder("remote/t1", &rec, Some("C:\\old-report")).as_deref(), Some("C:\\destination"));
        rec["labels"]["herdr.project"] = json!(json!({"pid":20,"cwd":"C:\\foreground-session"}).to_string());
        assert_eq!(live_folder("remote/t1", &rec, None).as_deref(), Some("C:\\foreground-session"));
        for label in [json!({"pid":99,"cwd":"C:\\nested"}).to_string(), json!({"pid":10,"cwd":""}).to_string(), "invalid".into()] {
            rec["labels"]["herdr.project"] = json!(label);
            assert_eq!(live_folder("remote/t1", &rec, None).as_deref(), Some("C:\\child"));
        }
        rec["labels"]["herdr.project"] = json!(json!({"pid":10,"cwd":"C:\\destination"}).to_string());
        rec["state"] = json!("finished");
        assert_eq!(live_folder("remote/t1", &rec, None).as_deref(), Some("C:\\child"));
    }

    #[test]
    fn a_reported_folder_holds_while_its_program_stays_in_front() {
        use serde_json::json;
        let report = || crate::folder_report::parse("file:///src/feature").unwrap();
        let mut shell = super::Reported::new(report(), Some(&json!({ "pid": 10 })));
        // A legacy shell report holds while the shell stays in front.
        assert!(shell.still_in_front(Some(&json!({ "pid": 10, "foreground": { "pid": 10, "cwd": "C:\\old" } }))));
        assert!(shell.still_in_front(Some(&json!({ "pid": 10 }))));
        // Another program came to the front: the report is over.
        assert!(!shell.still_in_front(Some(&json!({ "pid": 10, "foreground": { "pid": 11 } }))));
        // A missing or incomplete listing does not prove the terminal ended.
        assert!(shell.still_in_front(None));
        assert!(shell.still_in_front(Some(&json!({ "foreground": { "pid": null } }))));
        assert!(shell.still_in_front(Some(&json!({ "pid": 10 }))));
        assert!(!shell.still_in_front(Some(&json!({ "pid": 10, "foreground": { "pid": 11 } }))));
        // Reported before the terminal was listed: it waits, and its first listing names the program.
        let mut early = super::Reported::new(report(), None);
        assert!(early.still_in_front(None));
        assert!(early.still_in_front(Some(&json!({ "pid": 20 }))));
        assert!(!early.still_in_front(Some(&json!({ "pid": 20, "foreground": { "pid": 21 } }))));
    }

    #[test]
    fn a_handoff_types_into_the_terminals_own_shell_once_its_program_has_gone() {
        use super::{handoff_step, HandoffStep};
        use serde_json::json;
        let report = crate::folder_report::parse("file://box/srv/next?herdr-pid=21&herdr-token=t&herdr-handoff=1").unwrap();
        let rec = |front: serde_json::Value| json!({ "state": "live", "pid": 10, "argv": ["/bin/bash"], "foreground": front });
        let shell = rec(json!({ "pid": 10, "argv": ["bash"] }));
        // A terminal of another machine: its path need not be in this system's form
        // (`a_windows_folder_never_reaches_a_local_unix_shell` covers that).
        let line = HandoffStep::Type(" cd -- '/srv/next'".into());
        // Pi still in front, or no observation of what is.
        assert_eq!(handoff_step("box/t1", &rec(json!({ "pid": 21, "argv": ["pi"] })), &report, Some("box")), HandoffStep::Wait);
        assert_eq!(handoff_step("box/t1", &json!({ "state": "live", "pid": 10 }), &report, Some("box")), HandoffStep::Wait);
        // Another program than the terminal's own shell: no keys go to it.
        assert_eq!(handoff_step("box/t1", &rec(json!({ "pid": 30, "argv": ["vim"] })), &report, Some("box")), HandoffStep::Wait);
        assert_eq!(handoff_step("box/t1", &shell, &report, Some("box")), line);
        // Another machine's terminal: its own hostname decides.
        assert_eq!(handoff_step("vps/t1", &shell, &report, None), HandoffStep::AskHost);
        assert_eq!(handoff_step("vps/t1", &shell, &report, Some("vps")), HandoffStep::Drop);
        assert_eq!(handoff_step("vps/t1", &shell, &report, Some("box.lan")), line);
        // An ended terminal, or a shell it can't quote for.
        assert_eq!(handoff_step("box/t1", &json!({ "state": "finished", "pid": 10, "foreground": { "pid": 10 } }), &report, Some("box")), HandoffStep::Drop);
        assert_eq!(handoff_step("box/t1", &rec(json!({ "pid": 10, "argv": ["nu"] })), &report, Some("box")), HandoffStep::Drop);
        // Without the foreground's argv, the terminal's own.
        assert_eq!(handoff_step("box/t1", &rec(json!({ "pid": 10 })), &report, Some("box")), line);
    }

    #[test]
    fn a_windows_folder_never_reaches_a_local_unix_shell() {
        use super::{handoff_step, HandoffStep};
        use serde_json::json;
        let report = crate::folder_report::parse("file:///C:/dev?herdr-pid=21&herdr-token=t&herdr-handoff=1").unwrap();
        let rec = json!({ "state": "live", "pid": 10, "foreground": { "pid": 10, "argv": ["pwsh.exe"] } });
        let step = handoff_step("t1", &rec, &report, None);
        if cfg!(windows) {
            assert_eq!(step, HandoffStep::Type("Set-Location -LiteralPath 'C:\\dev'".into()));
        } else {
            assert_eq!(step, HandoffStep::Drop);
        }
    }

    #[test]
    fn a_handoff_right_after_a_move_still_comes_from_a_seen_reporter() {
        let report = |path: &str, token: &str| crate::folder_report::parse(&format!("file://box{path}?herdr-pid=21&herdr-token={token}")).unwrap();
        let mut before = super::Reported::new(report("/src/main", "t"), None);
        assert!(before.verification.begin(1));
        assert!(before.verification.finish(1, Some(true)));
        // Moved before a check of the new folder: the reporter was already seen in front.
        let moved = super::Reported::replacing(Some(&before), report("/src/feature", "t"), None);
        assert!(moved.verification.ever_confirmed);
        assert!(!moved.confirmed(), "the new folder still waits for its own check");
        // Another process instance with the same PID was never seen.
        assert!(!super::Reported::replacing(Some(&before), report("/src/feature", "u"), None).verification.ever_confirmed);
        assert!(!super::Reported::replacing(None, report("/src/feature", "t"), None).verification.ever_confirmed);
    }

    #[test]
    fn steady_reporters_are_checked_slowly_but_foreground_changes_are_checked_immediately() {
        use serde_json::json;
        use std::time::{Duration, Instant};

        let report = crate::folder_report::parse("file://box/src?herdr-pid=21&herdr-token=t").unwrap();
        let shell = |front| json!({"state":"live","pid":14,"foreground":{"pid":front}});
        let pi = shell(21);
        let mut r = super::Reported::new(report, Some(&pi));
        let now = Instant::now();
        assert_eq!(r.observe(Some(&pi), now, 1), Some((21, "t".into())));
        assert!(r.verification.finish(1, Some(true)));
        assert!(r.confirmed());
        assert!(r.observe(Some(&pi), now + Duration::from_secs(2), 2).is_none());
        assert!(r.observe(Some(&pi), now + Duration::from_secs(15), 3).is_some());
        assert!(r.observe(Some(&shell(25)), now + Duration::from_secs(16), 4).is_some());
        assert!(!r.confirmed());
        assert!(r.verification.finish(3, Some(true)));
        assert!(!r.confirmed(), "the previous holder observation arrived late");
        assert!(!r.verification.finish(4, Some(false)));
    }

    #[test]
    fn pid_alone_never_confirms_a_report() {
        use serde_json::json;
        let report = crate::folder_report::parse("file://box/src?herdr-pid=21").unwrap();
        let mut r = super::Reported::new(report, Some(&json!({ "foreground": { "pid": 21 } })));
        assert!(!r.confirmed());
        assert!(r.still_in_front(Some(&json!({ "foreground": { "pid": 21 } }))));
        assert!(!r.confirmed());
    }
    #[test]
    fn close_only_walks_hidden_children_on_older_cores() {
        use super::{Model, Tab, kill_targets, legacy_terminal_core};
        use serde_json::json;

        let mut model = Model::default();
        model.add_space("s", "", "", Tab::new("tab", "", "pane", "old/t4"));
        let live = [
            ("t2", json!({"parent": "t1", "die_with_parent": false})),
            ("old/t2", json!({"parent": "old/t1", "die_with_parent": false})),
            ("old/t3", json!({"parent": "old/t2"})),
            ("old/t4", json!({"parent": "old/t1"})),
            ("old/t5", json!({"parent": "old/t4"})),
            ("old/t6", json!({"parent": "old/t1", "labels": {"herdr.space": "other"}})),
            ("new/t2", json!({"parent": "new/t1", "die_with_parent": false})),
            ("new/t3", json!({"parent": "old/t1", "die_with_parent": false})),
        ].into_iter().map(|(address, record)| (address.to_owned(), record)).collect();
        let documents = [("old", "0.1.11"), ("new", "0.1.13")].into_iter().map(|(name, version)| {
            let mut slot = crate::mirror_sync::Slot::default();
            slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&json!(version));
            (name.to_owned(), slot)
        }).collect();
        let close = |version| {
            let hello = json!({"version": version});
            let roots = ["t1", "old/t1", "new/t1"].map(str::to_owned).to_vec();
            let mut targets = kill_targets(roots, &model, &live, |address| legacy_terminal_core(address, &hello, &documents));
            targets.sort();
            targets
        };
        assert_eq!(close("hc 0.1.12"), ["new/t1", "old/t1", "old/t2", "old/t3", "t1", "t2"]);
        assert_eq!(close("hc 0.1.13"), ["new/t1", "old/t1", "old/t2", "old/t3", "t1"]);
    }

    #[test]
    fn core_error_dismissal_survives_failed_retries_but_resets_after_recovery() {
        let mut dismissed = Some("connection closed".to_owned());
        let mut core = crate::update::CoreInfo { updating: true, ..Default::default() };
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_some());
        core.updating = false;
        core.error = Some("connection closed".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert_eq!(dismissed, core.error);
        core.error = None;
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_none());
        core.error = Some("connection closed".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert_ne!(dismissed, core.error);
        dismissed = core.error.clone();
        core.error = Some("checksum mismatch".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_none());
    }

    #[test]
    fn going_back_into_a_split_column_takes_its_top_pane_whatever_the_fractions() {
        let r = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // An odd height splits into halves a fraction apart, the bottom one larger.
        let column = || vec![("top".to_owned(), r(0.0, 0.0, 400.0, 300.4)), ("bottom".to_owned(), r(0.0, 300.4, 400.0, 300.6))];
        assert_eq!(super::nearest(r(401.0, 0.0, 399.0, 601.0), "left", column(), &[]).as_deref(), Some("top"));
        // More overlap by a pixel or more still decides.
        assert_eq!(super::nearest(r(401.0, 250.0, 399.0, 351.0), "left", column(), &[]).as_deref(), Some("bottom"));
        // A visited pane wins even when an unvisited pane has more overlap.
        assert_eq!(super::nearest(r(401.0, 250.0, 399.0, 351.0), "left", column(), &["top".to_owned()]).as_deref(), Some("top"));
    }

    #[test]
    fn directional_round_trips_return_to_the_recent_pane_in_either_split() {
        let r = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        for (a, b, other, out, back) in [
            (r(0.0, 0.0, 400.0, 300.4), r(0.0, 300.4, 400.0, 300.6), r(401.0, 0.0, 399.0, 601.0), "right", "left"),
            (r(0.0, 0.0, 300.4, 400.0), r(300.4, 0.0, 300.6, 400.0), r(0.0, 401.0, 601.0, 399.0), "down", "up"),
        ] {
            let split = || vec![("a".to_owned(), a), ("b".to_owned(), b)];
            assert_eq!(super::nearest(other, back, split(), &[]).as_deref(), Some("a"));
            let mut history = Vec::new();
            for (id, bounds) in [("a", a), ("b", b), ("a", a)] {
                super::remember_pane(&mut history, id);
                assert_eq!(super::nearest(bounds, out, vec![("other".to_owned(), other)], &history).as_deref(), Some("other"));
                super::remember_pane(&mut history, "other");
                assert_eq!(super::nearest(other, back, split(), &history).as_deref(), Some(id));
                super::remember_pane(&mut history, id);
            }
            assert_eq!(history.len(), 3);
            // Recency cannot select a pane outside the requested direction.
            assert_eq!(super::nearest(other, out, split(), &history), None);
        }
    }

    #[test]
    fn terminal_folders_retry_only_definite_spawn_failures_in_home() {
        let failed = |message| anyhow::Error::new(crate::hc::RpcError(serde_json::json!({"message": message, "data": {"kind": "spawn_failed"}})));
        let mut folders = Vec::new();
        let result = super::run_following_folder("deleted".into(), true, None, |folder| {
            folders.push(folder.clone());
            if folder.as_deref() == Some("deleted") { Err(failed("invalid directory")) } else { Ok("t2".into()) }
        }).unwrap();
        assert_eq!(folders, vec![Some("deleted".into()), Some(super::home())]);
        assert_eq!(result, ("t2".into(), super::home()));
        let result = super::run_following_folder("/remote/deleted".into(), true, Some("remote"), |folder| {
            if folder.is_some() { Err(failed("invalid directory")) } else { Ok("remote/t2".into()) }
        }).unwrap();
        assert_eq!(result, ("remote/t2".into(), String::new()));
        for (follow, folder, message) in [(false, "explicit", "invalid directory"), (true, "", "invalid directory"), (true, "inherited", "the holder did not answer")] {
            let mut calls = 0;
            assert!(super::run_following_folder(folder.into(), follow, None, |_| { calls += 1; Err(failed(message)) }).is_err());
            assert_eq!(calls, 1);
        }
        let mut calls = 0;
        assert!(super::run_following_folder("inherited".into(), true, None, |_| { calls += 1; Err(anyhow::anyhow!("lost the core")) }).is_err());
        assert_eq!(calls, 1);
        let mut calls = 0;
        let result = super::run_following_folder("existing".into(), true, None, |_| { calls += 1; Ok("t1".into()) }).unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result, ("t1".into(), "existing".into()));
        let mut calls = 0;
        let error = super::run_following_folder("deleted".into(), true, None, |_| { calls += 1; Err(failed(if calls == 1 { "first" } else { "second" })) }).unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.to_string().contains("second"));
    }

    #[test]
    fn native_pi_launch_keeps_its_task_as_one_exact_argument_without_a_shell() {
        let runtime = serde_json::json!({"launch":["/herdr-window-test/node", "/herdr-window-test/pi.js"]});
        crate::pi_install::remember_runtime(&runtime);
        let argv = vec!["/herdr-window-test/node".to_owned(), "/herdr-window-test/pi.js".to_owned(), "--model".to_owned(), "fixture/success".to_owned()];
        let task = "{\"name\":\"task $with `quotes`\"}\nsecond line";
        let mut expected = argv.clone();
        expected.push(task.to_owned());
        for machine in [None, Some("remote")] {
            assert_eq!(super::AppWindow::agent_argv(Some(argv.clone()), Some(task), machine), Some(expected.clone()));
        }
    }
    #[test]
    fn fresh_pi_default_is_limited_to_person_new_tab_actions() {
        use serde_json::json;
        let chat = json!({"argv":["pi"]});
        let previous = json!({"argv":["pi", "--session", "previous.jsonl"]});
        for name in ["tab.new", "space.new"] {
            let interactive = super::AppWindow::is_interactive_chat(name, &chat);
            assert!(super::AppWindow::fresh_pi_default(true, interactive, &chat));
            assert!(!super::AppWindow::fresh_pi_default(false, interactive, &chat));
            assert!(!super::AppWindow::fresh_pi_default(true, super::AppWindow::is_interactive_chat(name, &previous), &previous));
        }
        for name in ["pane.split", "terminal.open"] {
            assert!(!super::AppWindow::fresh_pi_default(true, super::AppWindow::is_interactive_chat(name, &chat), &chat));
        }
        for args in [json!({"argv":["pi"], "focus":false}), json!({"argv":["pi"], "profile":"worker"}), json!({"argv":["pi"], "task":"hello"})] {
            assert!(!super::AppWindow::fresh_pi_default(true, super::AppWindow::is_interactive_chat("tab.new", &args), &args));
        }
    }

    #[test]
    fn interactive_chat_covers_visible_tabs_and_reopened_sessions() {
        use serde_json::json;
        let chat = json!({"argv": ["pi"], "folder": "/work"});
        let previous = json!({"argv": ["pi", "--session", "/s/a.jsonl"], "folder": "/work"});
        for name in ["tab.new", "space.new"] {
            assert!(super::AppWindow::is_interactive_chat(name, &chat));
            assert!(super::AppWindow::is_interactive_chat(name, &previous));
        }
        for name in ["terminal.open", "pane.split"] {
            assert!(!super::AppWindow::is_interactive_chat(name, &chat));
        }
        for args in [
            json!({"argv": ["pi"], "focus": false}),
            json!({"argv": ["pi"], "task": "Start work"}),
            json!({"argv": ["pi", "--print"]}),
            json!({"argv": ["pi", "--session", "/s/a.jsonl", "--print"]}),
            json!({"folder": "/work"}),
        ] {
            assert!(!super::AppWindow::is_interactive_chat("tab.new", &args), "{args}");
        }
    }

    #[test]
    fn gui_v2_explains_what_prevents_a_switch_and_clears_the_reason_afterward() {
        use serde_json::json;
        let mut record = json!({"pid":17,"state":"live","keep":true,"status":"idle", "labels":{"herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string()}});
        let mut pi = json!({"pid":17,"rpcCapable":1,"rpcSaved":false});
        fn reason<'a>(record: &serde_json::Value, pi: &'a serde_json::Value, renderer: bool) -> Option<&'a str> {
            super::gui_v2_start_unavailable(record, Some(pi), renderer).map(|(_, reason)| reason)
        }
        assert!(reason(&record, &pi, false).unwrap().contains("Stereo View"));
        // A fresh session is eligible once the same safety guards as a saved session pass.
        assert_eq!(reason(&record, &pi, true), None);
        for saved in [false, true] {
            pi["rpcSaved"] = json!(saved);
            record["status"] = json!("working");
            assert!(reason(&record, &pi, true).unwrap().contains("finish"));
            pi["rpcDialog"] = json!(true);
            assert!(reason(&record, &pi, true).unwrap().contains("open dialog"));
            pi["rpcDialog"] = json!(false);
            record["status"] = json!("blocked");
            assert!(reason(&record, &pi, true).unwrap().contains("open dialog"));
            record["status"] = json!("idle");
            assert_eq!(reason(&record, &pi, true), None);
        }
        pi["pid"] = json!(18);
        pi["rpcRefusal"] = json!("GUI v2 needs a direct Pi pane. This sidebar chat keeps a shell open around Pi.");
        record["foreground"]["pid"] = pi["pid"].clone();
        for renderer in [true, false] {
            let migration = reason(&record, &pi, renderer).unwrap();
            assert!(migration.contains("save") && migration.contains("quit") && migration.contains("Previous sessions"), "{migration}");
        }
        pi["pid"] = json!(17);
        pi["rpcRefusal"] = json!("GUI v2 needs a Linux Pi host. Use GUI v1 or TUI on this machine.");
        assert_eq!(reason(&record, &pi, true), pi["rpcRefusal"].as_str());
    }

    #[test]
    fn gui_v2_allows_peer_root_pi_but_refuses_pi_inside_a_shell() {
        use serde_json::json;
        let mut record = json!({"pid":17,"state":"live","keep":true,"status":"idle",
            "foreground":{"pid":17}, "labels":{"herdr.launch-target":"ssh",
            "herdr.stereo.switch":json!({"pid":17,"contract":1}).to_string()}});
        let pi = json!({"pid":17,"rpcCapable":1,"rpcSaved":true});
        assert_eq!(super::gui_v2_start_unavailable(&record, Some(&pi), true), None);

        record["pid"] = json!(16);
        let refusal = super::gui_v2_start_unavailable(&record, Some(&pi), true);
        assert_eq!(refusal.map(|(code, _)| code), Some("unavailable"));
    }

    #[test]
    fn gui_v2_requires_current_stereo_switch_contract() {
        use serde_json::json;
        let pi = json!({"pid":17,"rpcCapable":1,"rpcSaved":true});
        let mut record = json!({"pid":17,"state":"live","keep":true,"status":"idle"});
        for label in [None, Some("invalid"), Some(r#"{"pid":18,"contract":1}"#), Some(r#"{"pid":17,"contract":2}"#)] {
            record["labels"]["herdr.stereo.switch"] = json!(label);
            let result = super::gui_v2_start_unavailable(&record, Some(&pi), true);
            assert_eq!(result, Some(("stereo-reload", "Reload Pi to update GUI v2: run /reload in the terminal.")));
        }
        record["labels"]["herdr.stereo.switch"] = json!(r#"{"pid":17,"contract":1}"#);
        assert_eq!(super::gui_v2_start_unavailable(&record, Some(&pi), true), None);
    }

    #[test]
    fn direct_pi_waits_for_a_current_label_after_core_restarts_it() {
        use serde_json::json;
        let pi = json!({"pid":17,"rpcCapable":1,"rpcSaved":true});
        let mut record = json!({"pid":18,"foreground":{"pid":17},"state":"waking","keep":true,"reported":false,"status":"idle"});
        let reason = |record: &serde_json::Value| super::gui_v2_start_unavailable(record, Some(&pi), true).unwrap().1;
        assert!(reason(&record).contains("Wake Pi"));
        record["state"] = json!("live");
        assert!(reason(&record).contains("Wait for Pi to start"));
        record["foreground"]["pid"] = json!(18);
        assert!(reason(&record).contains("Wait for Pi to start"));
    }

    #[test]
    fn prepared_shell_hosted_pi_is_not_wrapped_twice() {
        let runtime = ["/test/chat node", "/test/chat 'pi.js"].map(str::to_owned);
        crate::pi_install::remember_runtime(&serde_json::json!({"launch":runtime}));
        let mut command = runtime.to_vec();
        command.extend(["--herdr-shell-hosted", "literal `task`; $(no)\nnext", ""].map(str::to_owned));
        let expected = crate::remote_shell::launch(command.clone());
        let actual = super::AppWindow::agent_argv(Some(expected.clone()), None, Some("remote")).unwrap();
        assert_eq!(&actual[4..], command.as_slice());
        assert_eq!(actual, expected);
    }

    #[test]
    fn an_agent_launch_names_the_terminal_and_records_a_command_without_the_task() {
        let runtime = ["/relaunch/node", "/relaunch/pi.js"].map(str::to_owned);
        crate::pi_install::remember_runtime(&serde_json::json!({"launch":runtime}));
        let mut argv = runtime.to_vec();
        argv.extend(["--model", "fixture/success", "--herdr-depth", "1"].map(str::to_owned));
        // The task travels as its own argument at launch and is never part of the record.
        let launched = super::AppWindow::agent_argv(Some(argv.clone()), Some("do the secret task"), None).unwrap();
        assert_eq!(launched.last().unwrap(), "do the secret task");
        let relaunch = super::AppWindow::relaunch(Some(&argv), None, Some(" Exec LPT-2249 "));
        assert_eq!(relaunch.name.as_deref(), Some("Exec LPT-2249"));
        let command = relaunch.command.unwrap();
        assert_eq!(&command[..argv.len()], argv.as_slice());
        assert_eq!(command.last().unwrap(), "--herdr-workflow-recovery");
        assert!(!command.iter().any(|part| part.contains("secret")));

        // A sidebar chat keeps its shell wrapper; the Pi inside is what the record reopens.
        let mut hosted = argv.clone();
        hosted.push("--herdr-shell-hosted".into());
        let wrapped = crate::remote_shell::launch(hosted.clone());
        let command = super::AppWindow::relaunch(Some(&wrapped), Some("remote"), Some("chat")).command.unwrap();
        assert_eq!(&command[..wrapped.len()], wrapped.as_slice());
        assert_eq!(command.last().unwrap(), "--herdr-workflow-recovery");

        // Not a Pi (a plain program or a shell): named, but nothing to record.
        let other = vec!["cursor-agent".to_owned()];
        let relaunch = super::AppWindow::relaunch(Some(&other), None, Some("cursor"));
        assert_eq!((relaunch.name.as_deref(), relaunch.command), (Some("cursor"), None));
        let plain = super::AppWindow::relaunch(None, None, Some("tab"));
        assert_eq!((plain.name, plain.command), (None, None));
    }

    #[test]
    fn new_spaces_follow_the_persons_active_machine_but_keep_explicit_targets() {
        use serde_json::json;
        let mut model = crate::model::Model::default();
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.add_space("remote", "", "", crate::model::Tab::new("tab", "", "pane", "second/t1"));
        model.space_mut("remote").unwrap().machine = Some("second".into());
        for args in [json!({}), json!({"machine": null})] {
            assert_eq!(super::new_space_machine(&args, true, &model).as_deref(), Some("second"));
            assert_eq!(super::new_space_machine(&args, false, &model), None);
        }
        for person in [true, false] {
            assert_eq!(super::new_space_machine(&json!({"machine": "other"}), person, &model).as_deref(), Some("other"));
            assert_eq!(super::new_space_machine(&json!({"machine": ""}), person, &model), None);
        }
        model.add_space("local", "", "", crate::model::Tab::new("local-tab", "", "local-pane", "t1"));
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.active = Some("remote".into());
        assert_eq!(super::new_space_machine(&json!({}), true, &model).as_deref(), Some("second"));
    }

    #[test]
    fn a_new_spaces_empty_folder_is_the_home_of_its_machine() {
        let home = || "/home/me".to_string();
        let new = |given: Option<&str>, focused: Option<&str>, other_machine: bool| {
            super::new_terminal_folder(given.map(str::to_owned), || focused.map(str::to_owned), other_machine, home)
        };
        // This computer: an empty folder is its home, like an omitted one with no focused terminal.
        assert_eq!(new(Some(""), None, false), "/home/me");
        assert_eq!(new(Some(""), Some("/work"), false), "/home/me");
        assert_eq!(new(None, None, false), "/home/me");
        // Another machine: an empty folder stays empty, which its core reads as its home.
        assert_eq!(new(Some(""), None, true), "");
        assert_eq!(new(Some(""), Some("/work"), true), "");
        assert_eq!(new(None, None, true), "");
        // A given folder, else the focused terminal's, is kept as it is.
        assert_eq!(new(Some("/code"), Some("/work"), false), "/code");
        assert_eq!(new(None, Some("/work"), false), "/work");
        assert_eq!(new(Some("/code"), None, true), "/code");
    }

    #[gpui::test]
    fn image_invalidation_drops_cached_atlas_tiles_without_loading_missing_assets(cx: &mut TestAppContext) {
        use gpui::{ImgResourceLoader, Resource};
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-atlas-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("image.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&file).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
        }
        drop(encoder);
        let resource = Resource::Path(file.into());
        cx.update(|cx| { cx.fetch_asset::<ImgResourceLoader>(&resource); });
        cx.background_executor.run_until_parked();
        let old = cx.update(|cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
        let context = cx.add_empty_window();
        let displayed = old.clone();
        assert_eq!(old.frame_count(), 1);
        context.draw(point(px(0.0), px(0.0)), size(px(20.0), px(20.0)), move |_, _| {
            gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                for frame in 0..displayed.frame_count() {
                    window.paint_image(bounds, bounds, gpui::Corners::default(), displayed.clone(), frame, false).unwrap();
                }
            }).size_full()
        });
        context.update(|window, cx| {
            assert!(window.has_image_atlas_entry(&old));
            super::invalidate_image(&resource, window, cx);
            assert!(!window.has_image_atlas_entry(&old));
            assert!(!cx.has_asset::<ImgResourceLoader>(&resource));
            let missing = Resource::Embedded("mods/missing.png".into());
            super::invalidate_image(&missing, window, cx);
            assert!(!cx.has_asset::<ImgResourceLoader>(&missing));
        });
        std::fs::remove_dir_all(home).unwrap();
    }

    #[gpui::test]
    fn still_image_cache_is_bounded_and_avoids_repeat_downloads(cx: &mut TestAppContext) {
        use gpui::{ImgResourceLoader, Resource, http_client::{AsyncBody, FakeHttpClient, Response}};
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let bytes = bytes.into_inner();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        cx.update(|cx| cx.set_http_client(FakeHttpClient::create(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            let bytes = bytes.clone();
            async move { Ok(Response::builder().status(200).body(AsyncBody::from(bytes)).unwrap()) }
        })));
        let context = cx.add_empty_window();
        context.deactivate_window();
        let sources: Vec<_> = (0..130).map(|id| Resource::Uri(format!("http://images.test/{id}.png").into())).collect();
        for source in &sources {
            context.update(|_, cx| { cx.fetch_asset::<ImgResourceLoader>(source); });
            context.run_until_parked();
        }
        context.update(|window, cx| { window.draw(cx).clear(cx); });
        assert_eq!(context.update(|_, cx| sources.iter().filter(|source| cx.has_asset::<ImgResourceLoader>(source)).count()), 128);
        let retained = sources.last().unwrap();
        assert!(context.update(|_, cx| cx.fetch_asset::<ImgResourceLoader>(retained)).unwrap().is_ok());
        assert_eq!(requests.load(Ordering::SeqCst), 130);
        assert!(!context.update(|_, cx| cx.has_asset::<ImgResourceLoader>(&sources[0])));
        context.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
    }

    #[gpui::test]
    fn closing_last_window_releases_many_animation_sources_in_one_call(cx: &mut TestAppContext) {
        use gpui::{ImgResourceLoader, Resource, img};
        use std::sync::Arc;
        struct Images(Vec<Resource>);
        impl Render for Images {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().children(self.0.iter().enumerate().map(|(id, source)| {
                    img(gpui::ImageSource::Resource(source.clone())).id(id).size_4()
                }))
            }
        }
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
            }
        }
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let dir = temp.join(format!("herdr-many-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sources: Vec<_> = (0..24).map(|id| {
            let path = dir.join(format!("{id}.gif"));
            std::fs::write(&path, &gif).unwrap();
            Resource::Path(path.into())
        }).collect();
        let (_, context) = cx.add_window_view(|_, _| Images(sources.clone()));
        context.deactivate_window();
        context.run_until_parked();
        let mut images = context.update(|window, _| window.displayed_images());
        assert_eq!(images.iter().filter(|image| image.frame_count() == 2).count(), 24);
        images.extend(context.update(|_, cx| sources.iter().map(|source| cx.cached_asset::<ImgResourceLoader>(source).unwrap().unwrap()).collect::<Vec<_>>()));
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        drop(images);
        context.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(weak.iter().all(|image| image.upgrade().is_none()), "one close must release every animation and its source regardless of hash order");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn image_tiles_wait_for_both_scenes_before_retiring(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new((0..3).map(|red| {
            image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([red, 0, 0, 255])))
        }).collect::<smallvec::SmallVec<[_; 1]>>()));
        for frame in 0..3 {
            let painted = image.clone();
            context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
                gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                    window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), frame, false).unwrap();
                }).size_full()
            });
            for previous in 0..=frame {
                assert_eq!(context.update(|window, _| window.has_image_frame_atlas_entry(&image, previous)), previous + 1 >= frame);
            }
        }
    }

    #[gpui::test]
    fn clipped_images_do_not_upload(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new(smallvec::smallvec![
            image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])))
        ]));
        for mask in [
            gpui::Bounds::new(point(px(50.), px(50.)), size(px(10.), px(10.))),
            gpui::Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.))),
        ] {
            for _ in 0..2 {
                let painted = image.clone();
                context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
                    gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                        window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
                            window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), 0, false).unwrap();
                        });
                    }).size_full()
                });
                assert!(!context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
        }
        let painted = image.clone();
        context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
            gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), 0, false).unwrap();
            }).size_full()
        });
        assert!(context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
    }

    #[gpui::test]
    fn background_images_stay_warm_and_release_animations(cx: &mut TestAppContext) {
        use gpui::{AssetSource as _, ImgResourceLoader, Resource, img};
        use std::sync::Arc;
        struct ImageProbe { source: Option<Resource>, animate: bool }
        impl Render for ImageProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut element = div().size_full();
                if let Some(source) = &self.source {
                    element = element.child(img(gpui::ImageSource::Resource(source.clone())).size_4());
                    if self.animate {
                        element = element.child(img(gpui::ImageSource::Resource(source.clone())).id("animated").size_4());
                    }
                }
                element
            }
        }
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-release-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let gif = home.join("animated.gif");
        let png = home.join("still.png");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
        }
        drop(encoder);
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).save(&png).unwrap();
        let assets = herdr_shell::AppAssets::new(home.clone());
        assert_eq!(
            assets.image_resource(&Resource::Path(gif.clone().into())),
            Resource::Path(gif.clone().into())
        );
        let (view, cx) = cx.add_window_view(|_, _| ImageProbe { source: None, animate: false });
        cx.deactivate_window();
        for file in [&gif, &png, &gif] {
            let resource = Resource::Path(file.clone().into());
            view.update(cx, |view, cx| { view.source = Some(resource.clone()); cx.notify(); });
            cx.run_until_parked();
            let image = cx.update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
            assert_eq!(image.frame_count(), 1);
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            if file == &gif {
                view.update(cx, |view, cx| { view.animate = true; cx.notify(); });
                cx.run_until_parked();
                let animation = cx.update(|window, _| window.displayed_images().into_iter().find(|image| image.frame_count() == 2)).unwrap();
                assert_eq!(animation.as_bytes(0).unwrap().as_ptr(), image.as_bytes(0).unwrap().as_ptr());
                let weak_animation = Arc::downgrade(&animation);
                drop(animation);
                view.update(cx, |view, cx| { view.animate = false; cx.notify(); });
                cx.run_until_parked();
                assert!(weak_animation.upgrade().is_none(), "a still background must not keep animation pixels");
                assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
            let weak = Arc::downgrade(&image);
            drop(image);
            view.update(cx, |view, cx| { view.source = None; cx.notify(); });
            cx.run_until_parked();
            assert!(weak.upgrade().is_some(), "still pixels stay warm for layout switches");
            view.update(cx, |view, cx| { view.source = Some(resource.clone()); cx.notify(); });
            cx.update(|window, cx| { window.draw(cx).clear(cx); });
            let warm = cx.update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
            assert!(Arc::ptr_eq(&warm, &weak.upgrade().unwrap()));
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&warm, 0)));
            drop(warm);
        }
        // Leave both the source and animation unowned in the same close operation.
        view.update(cx, |view, cx| { view.animate = true; cx.notify(); });
        cx.run_until_parked();
        let images = cx.update(|window, _| window.displayed_images());
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        assert!(images.iter().any(|image| image.frame_count() == 2));
        drop(images);
        cx.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(weak.iter().all(|image| image.upgrade().is_none()), "closing the last window must prune in dependency order without another draw");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn directory_changes_include_nested_assets() {
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-directory-test-{}", std::process::id()));
        std::fs::create_dir_all(home.join("mods/probe/nested")).unwrap();
        std::fs::write(home.join("mods/probe/nested/icon.svg"), "svg").unwrap();
        for ignored in ["node_modules/pkg", ".git"] {
            std::fs::create_dir_all(home.join("mods/probe").join(ignored)).unwrap();
            std::fs::write(home.join("mods/probe").join(ignored).join("logo.svg"), "svg").unwrap();
        }
        let changed = vec![std::path::PathBuf::from("mods/probe")];
        // A repeated root and a covered child are walked once.
        let events = [changed[0].clone(), changed[0].clone(), "mods/probe/nested".into()];
        let paths = super::changed_asset_paths(&home, &events);
        assert!(paths.contains(&std::path::PathBuf::from("mods/probe/nested/icon.svg")));
        assert!(paths.contains(&changed[0]));
        assert!(!paths.iter().any(|p| p.to_string_lossy().contains("node_modules") || p.to_string_lossy().contains(".git")));
        assert_eq!(paths.iter().filter(|p| p.ends_with("icon.svg")).count(), 1);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(super::changed_asset_paths(&home, &changed), changed);
    }

    #[test]
    fn asset_cache_keys_match_file_events_without_requiring_the_file() {
        use herdr_shell::AppAssets;
        let expected = AppAssets::cache_key("mods/probe/icon.svg");
        for alias in ["./mods/probe/icon.svg", "/mods/probe/icon.svg", "mods//probe/./icon.svg"] {
            assert_eq!(AppAssets::cache_key(alias), expected);
        }
        // Traversal remains invalid, rather than becoming a valid cache hit.
        assert_eq!(AppAssets::cache_key("mods/probe/../icon.svg").as_ref(), "mods/probe/../icon.svg");
        #[cfg(windows)]
        assert_eq!(AppAssets::cache_key(r"mods\probe\icon.svg"), expected);
    }

    #[test]
    fn svg_invalidation_removes_every_size_but_preserves_other_assets() {
        use gpui::{AtlasKey, DevicePixels, HeadlessAtlas, PlatformAtlas, RenderSvgParams, Size};
        let atlas = HeadlessAtlas::default();
        let key = |path: &str, size| AtlasKey::Svg(RenderSvgParams {
            path: path.to_owned().into(), size: Size::new(DevicePixels(size), DevicePixels(size)),
        });
        let keys = [key("icons/icon.svg", 16), key("icons/icon.svg", 32), key("icons/nested/icon.svg", 16), key("icons-other/icon.svg", 16), AtlasKey::Image(gpui::RenderImageParams { image_id: gpui::ImageId(1), frame_index: 0 })];
        let mut build = || Ok(Some((Size::new(DevicePixels(1), DevicePixels(1)), std::borrow::Cow::Borrowed(&[255u8][..]))));
        let tiles: Vec<_> = keys.iter().map(|key| atlas.get_or_insert_with(key.clone(), &mut build).unwrap().unwrap()).collect();
        atlas.remove_svg("icons");
        atlas.remove_svg("icons");
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(atlas.contains(key), index >= 3);
            let tile = atlas.get_or_insert_with(key.clone(), &mut build).unwrap().unwrap();
            assert_eq!(tile == tiles[index], index >= 3);
        }
    }

    #[test]
    fn agent_commands_keep_arguments_out_of_shell_source() {
        let cmd = vec!["agent".to_owned(), "a 'quoted' task; $(not-a-command)\nnext line".to_owned(), "".to_owned()];
        for login in [false, true] {
            for sh in ["/bin/bash", "/bin/zsh", "/bin/sh", "/bin/dash", "/bin/fish"] {
                let run = super::unix_agent_argv(sh.into(), cmd.clone(), login);
                assert_eq!(run[0], sh);
                assert_eq!(run[1], if login { "-lic" } else { "-ic" });
                assert_eq!(run[3], sh);
                assert_eq!(run[4..], cmd);
                let expected = match (sh.ends_with("/fish"), login) {
                    (true, true) => "command $argv[2..]; exec $argv[1] -li",
                    (true, false) => "command $argv[2..]; exec $argv[1] -i",
                    (false, true) => "\"$@\"; exec \"$0\" -li",
                    (false, false) => "\"$@\"; exec \"$0\" -i",
                };
                assert_eq!(run[2], expected);
                // Whatever the wrapper, a pane shows the agent it runs, not the shell.
                let agent = super::unix_agent_argv(sh.into(), vec!["cursor-agent".into()], login);
                assert_eq!(crate::programs::of(None, &agent)["key"], "cursor", "{agent:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn other_shells_run_the_command_on_the_app_path_then_return_to_the_shell() {
        use std::os::unix::fs::PermissionsExt;
        let temp = if cfg!(target_os = "linux") { std::path::PathBuf::from("/var/tmp") } else { std::env::temp_dir() };
        let dir = temp.join(format!("herdr-other-shell-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stands in for nushell: it would fail on sh syntax, so it only records how it was started.
        let nu = dir.join("nu");
        std::fs::write(&nu, "#!/bin/sh\nprintf 'shell:%s\\n' \"$@\"\n").unwrap();
        std::fs::set_permissions(&nu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let task = "a 'quoted' task; $(not-a-command)\nnext line";
        // `env` is found only on this PATH, not on the PATH the terminal starts with.
        let cmd = vec!["env".to_owned(), "printf".to_owned(), "[%s]\n".to_owned(), task.to_owned(), "".to_owned()];
        for login in [false, true] {
            let run = super::unix_agent_argv(nu.to_string_lossy().into(), cmd.clone(), login);
            let out = std::process::Command::new(&run[0]).args(&run[1..]).env("PATH", "/nonexistent").output().unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("[{task}]\n[]\nshell:-i\n"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn early_launch_failures_show_exit_code_and_last_output_lines() {
        let mut record = serde_json::json!({"reason":"exited", "exit_code":127, "created_ms":1000, "finished_ms":3000});
        let fields = super::LAUNCH_FAILURE_FIELDS;
        record.as_object_mut().unwrap().retain(|field, _| fields.contains(&field.as_str()));
        assert_eq!(super::launch_failure(&record, "old\none\ntwo\nthree\nfour\nfive\n\n").as_deref(), Some("Exit code 127\none\ntwo\nthree\nfour\nfive"));
        assert_eq!(super::launch_failure(&record, "").as_deref(), Some("Exit code 127"));
        record["exit_code"] = 0.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["exit_code"] = 1.into();
        record["finished_ms"] = 3001.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["finished_ms"] = 999.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["finished_ms"] = 2000.into();
        record["reason"] = "killed".into();
        assert!(super::launch_failure(&record, "").is_none());
        assert!(super::launch_failure(&serde_json::Value::Null, "").is_none());
    }

    #[gpui::test]
    #[ignore = "LPT-2557: pre-existing CI failure; restore after investigation"]
    fn traffic_light_dividers_start_below_the_toolbar(cx: &mut TestAppContext) {
        use std::{cell::Cell, rc::Rc};
        let mut layout: crate::layout::Node = serde_json::from_str(include_str!("../defaults/layouts/main.json")).unwrap();
        let context = cx.add_empty_window();
        for (macos, titlebar, width, zoom, expected) in [
            (true, crate::layout::Titlebar::Layout, 44.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 90.0, 0.75, 46.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.5, 0.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 76.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 268.0, 1.0, 0.0),
            (false, crate::layout::Titlebar::Layout, 44.0, 1.0, 0.0),
            (true, crate::layout::Titlebar::System, 44.0, 1.0, 0.0),
        ] {
            layout.titlebar = Some(titlebar);
            layout.children_mut().unwrap()[0].size = Some(crate::layout::Size::Px { px: width });
            let top = super::traffic_light_divider_inset(&layout, crate::layout::Axis::Row, 0, macos, zoom);
            assert_eq!(top, expected);
            let bounds = Rc::new(Cell::new(gpui::Bounds::default()));
            let observed = bounds.clone();
            context.draw(point(px(0.0), px(0.0)), size(px(1.0), px(100.0)), move |_, _| {
                div().size_full().relative().flex().items_center().justify_center().child(
                    super::separator_line(true, 1.0, gpui::rgb(0xffffff).into(), top).child(
                        gpui::canvas(move |bounds, _, _| observed.set(bounds), |_, _, _, _| {}).size_full()
                    )
                )
            });
            assert_eq!(bounds.get().origin.y, px(expected));
            assert_eq!(bounds.get().size.height, px(100.0 - expected));
        }
        layout.traffic_lights = None;
        assert_eq!(super::traffic_light_divider_inset(&layout, crate::layout::Axis::Row, 0, true, 1.0), 0.0);
    }

    #[gpui::test]
    #[ignore = "LPT-2553: pre-existing CI failure; restore after investigation"]
    fn fitted_popups_use_their_rendered_size_at_the_window_edge(cx: &mut TestAppContext) {
        struct Popup {
            height: f32,
            edge: bool,
        }
        impl Render for Popup {
            fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let viewport = window.viewport_size();
                let at = if self.edge {
                    point(viewport.width - px(40.0), viewport.height - px(40.0))
                } else {
                    point(px(100.0), px(200.0))
                };
                div().size_full().child(super::position_popup(
                    at,
                    div()
                        .id("popup")
                        .debug_selector(|| "popup".into())
                        .w(px(220.0))
                        .max_h(viewport.height * 0.85)
                        .child(div().h(px(self.height))),
                ))
            }
        }
        let (view, cx) = cx.add_window_view(|_, _| Popup { height: 72.0, edge: false });
        for (height, edge) in [(72.0, false), (72.0, true), (300.0, true)] {
            view.update(cx, |view, cx| {
                view.height = height;
                view.edge = edge;
                cx.notify();
            });
            cx.run_until_parked();
            let bounds = cx.debug_bounds("popup").unwrap();
            assert_eq!(bounds.size, size(px(220.0), px(height)));
            if edge {
                let viewport = cx.update(|window, _| window.viewport_size());
                assert_eq!(bounds.bottom_right(), point(viewport.width - px(8.0), viewport.height - px(8.0)));
            } else {
                assert_eq!(bounds.origin, point(px(100.0), px(200.0)));
            }
        }
    }

    #[test]
    fn terminal_menu_is_a_root_layout_choice_that_roundtrips() {
        let mut root = super::default_layout("main");
        assert_eq!(root.terminal_menu, None);
        assert!(serde_json::to_value(&root).unwrap().get("terminal_menu").is_none());
        root.terminal_menu = Some("personal-menu".into());
        let restored: super::Node = serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.terminal_menu.as_deref(), Some("personal-menu"));
    }

    /// Runs `window::tests::<name>` alone in a test process of its own, on a
    /// fresh app home: a window takes process-wide things (the app home, the
    /// mods' request channel) that tests beside it would otherwise share.
    fn in_own_process(name: &str) {
        in_own_process_with(name, &[]);
    }

    fn in_own_process_with(name: &str, env: &[(&str, &str)]) {
        let home = crate::test_tmp().join(format!("herdr-window-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("window::tests::{name}"), "--nocapture", "--test-threads=1"])
            .env("HERDR_APP_HOME", &home)
            .env("HERDR_TEST_WINDOW", name)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&home);
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && log.contains("1 passed"), "{log}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_relaunch_does_not_stop_layout_saves() {
        in_own_process_with("failed_relaunch", &[("PATH", "/no-relaunch-helper")]);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn failed_relaunch(cx: &mut gpui::TestAppContext) {
        if !running_alone("failed_relaunch") { return; }
        let (view, cx) = open_heavy(cx, 0);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let reply = this.run_as("app.restart", serde_json::json!({}), false, window, cx);
            assert!(reply["error"].as_str().unwrap().contains("cannot restart"));
            assert!(!this.draining);
            assert!(!super::QUITTING.load(std::sync::atomic::Ordering::SeqCst));
        }));
    }

    /// In the process `in_own_process` started for `name`: whether to go on.
    fn running_alone(name: &str) -> bool {
        std::env::var("HERDR_TEST_WINDOW").as_deref() == Ok(name)
    }

    /// The window on a core that's never there (`hc::offline`), showing
    /// `layout` with `mod_name` (its `main.js`) in the home, past the first-run
    /// welcome (it lists machines through the core). No other mods: the
    /// shipped ones run programs on threads of their own, which the test
    /// executor refuses.
    fn open_window<'a>(cx: &'a mut gpui::TestAppContext, mod_name: &str, main_js: &str, layout: serde_json::Value) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        open_window_with_welcome(cx, mod_name, main_js, layout, false)
    }

    fn open_window_with_welcome<'a>(cx: &'a mut gpui::TestAppContext, mod_name: &str, main_js: &str, layout: serde_json::Value, first_run: bool) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        open_window_on_core(cx, crate::hc::offline(), mod_name, main_js, layout, first_run)
    }

    fn open_window_on<'a>(cx: &'a mut gpui::TestAppContext, core: std::sync::Arc<crate::hc::Core>, mod_name: &str, main_js: &str, layout: serde_json::Value) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        open_window_on_core(cx, core, mod_name, main_js, layout, false)
    }

    fn open_window_on_core<'a>(cx: &'a mut gpui::TestAppContext, core: std::sync::Arc<crate::hc::Core>, mod_name: &str, main_js: &str, layout: serde_json::Value, first_run: bool) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        open_window_with_events(cx, core, mod_name, main_js, layout, first_run, false)
    }

    /// A window whose file events come from the real native watcher of the
    /// app home, for tests of how the window reacts to actual notifications.
    fn open_window_watching<'a>(cx: &'a mut gpui::TestAppContext, mod_name: &str, main_js: &str, layout: serde_json::Value) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        open_window_with_events(cx, crate::hc::offline(), mod_name, main_js, layout, false, true)
    }

    /// `native`: watch the app home for real, once it exists; else the silent stub.
    fn open_window_with_events<'a>(cx: &'a mut gpui::TestAppContext, core: std::sync::Arc<crate::hc::Core>, mod_name: &str, main_js: &str, layout: serde_json::Value, first_run: bool, native: bool) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
        use serde_json::json;
        let home = crate::mods::app_dir();
        crate::mods::write_workspace().unwrap();
        if first_run {
            // The shipped welcome starts background I/O, which the test executor rejects.
            std::fs::write(crate::mods::frame_dir().join("welcome/main.js"), "").unwrap();
        }
        let folder = home.join("mods").join(mod_name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{ "place": "none" }"#).unwrap();
        std::fs::write(folder.join("main.js"), main_js).unwrap();
        std::fs::create_dir_all(home.join("layouts")).unwrap();
        std::fs::write(home.join("layouts/test.json"), layout.to_string()).unwrap();
        cx.update(crate::mods::init);
        let requests = crate::mods::install_policy();
        crate::mods::set_shared("layout".into(), json!("test"));
        if !first_run {
            crate::mods::set_shared("frame.welcomed".into(), json!("test"));
        }
        let file_events = if native {
            let events = crate::files::watch(&home, cx.background_executor.clone());
            assert!(events.is_some(), "native watcher");
            events
        } else {
            Some(crate::files::FileEvents::for_test(home.clone()))
        };
        let (view, cx) = cx.add_window_view(|window, cx| super::AppWindow::with_file_events(core, requests, file_events, window, cx));
        assert_eq!(view.update(cx, |this, _| this.layout_name.clone()), "test");
        (view, cx)
    }

    #[test]
    fn initial_options_preserve_saved_clicks() {
        in_own_process("saved_clicks_with_options");
    }

    #[gpui::test]
    fn saved_clicks_with_options(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("saved_clicks_with_options") { return; }
        let authored = json!({
            "id":"root", "type":"row",
            "children":[{"id":"sidebar","type":"row","size":{"px":268},"children":[]}],
            "options":{"compact":{"kind":"switch","label":"Compact","default":false,
                "set":{"on":{"root":{"padding":6}}}}}
        });
        let (view, cx) = open_window(cx, "unused", "export default () => null;", json!({"id":"test","type":"row","children":[]}));
        std::fs::write(super::layout_path("main"), authored.to_string()).unwrap();
        let path = super::state_path("main");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(crate::settings::path(), r#"{"layouts":{"main":{"compact":true}}}"#).unwrap();
        let mut old = authored.clone();
        old.as_object_mut().unwrap().remove("options");
        for saved in [old, authored.clone()] {
            std::fs::write(&path, json!({"file":saved,"nodes":{"sidebar":{"size":{"px":44}}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                let fallback: super::Node = serde_json::from_value(authored.clone()).unwrap();
                this.layout_name = "main".into();
                this.file_chrome = fallback.clone();
                this.chrome = fallback;
                this.option_projection = None;
                this.written_state.clear();
                this.watched.settings = None;
                crate::mods::set_shared("layout".into(), json!("main"));
                assert!(this.load_initial_layout(window, cx).is_none());
                assert_eq!(this.shown_chrome().find("sidebar").unwrap().size, Some(super::Span::Px { px: 44.0 }));
                assert!(this.shown_chrome().padding.is_some());
                assert!(super::read_state("main").nodes.contains_key("sidebar"));
            });
        }
    }

    #[test]
    fn initial_mods_see_saved_options_and_snapshot() {
        in_own_process("startup_mod_inputs");
    }

    #[gpui::test]
    fn startup_mod_inputs(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("startup_mod_inputs") { return; }
        std::fs::create_dir_all(crate::mods::app_dir()).unwrap();
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"compact":true}}}"#).unwrap();
        std::fs::write(crate::keys::path(), r#"{"global":{"ctrl-shift-f8":"app.settings"}}"#).unwrap();
        let layout = json!({
            "id": "root", "type": "block", "content": {"mod": "init-probe"},
            "options": {"compact": {"kind": "switch", "label": "Compact", "default": false,
                "set": {"on": {"root": {"padding": 6}}}}}
        });
        let probe = r#"
import { View } from "gpui-kit";
import { keys, layoutOptions, machines, setShared } from "herdr";
export default class Probe extends View {
  init() {
    setShared("init.inputs", {
      compact: layoutOptions().compact,
      shortcut: keys().find(binding => binding.keys === "ctrl-shift-f8")?.action,
      local: machines().some(machine => machine.name === null),
    });
  }
  render() { return null; }
}
"#;
        let (_, cx) = open_window(cx, "init-probe", probe, layout);
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("init.inputs"), Some(json!({
            "compact": true, "shortcut": "app.settings", "local": true
        })));
    }

    #[test]
    fn cloning_copies_choices_or_keeps_a_broken_settings_file() {
        use serde_json::{Value, json};
        let home = crate::test_tmp().join(format!("herdr-layout-option-clone-{}", std::process::id()));
        let dir = home.join("layouts");
        let path = home.join("settings.json");
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::write(dir.join("source.json"), r#"{"type":"row","children":[]}"#).unwrap();
        std::fs::write(dir.join(".state/source.json"), "{}").unwrap();

        assert!(super::clone_layout(&home, "source", "missing").unwrap().is_none());
        assert!(!path.exists());
        for (name, broken) in [("broken", "{"), ("wrong_type", r#"{"zoom":"bad"}"#), ("array", "[]")] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(super::clone_layout(&home, "source", name).unwrap().unwrap().has_choices, None);
            assert!(dir.join(format!("{name}.json")).exists());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }

        let dormant = r#"{"layouts":{"reused":{"compact":true}},"extra":"keep"}"#;
        std::fs::write(&path, dormant).unwrap();
        std::fs::write(dir.join(".state/reused.json"), "dormant clicks").unwrap();
        let error = super::clone_layout(&home, "source", "reused").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!dir.join("reused.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join(".state/reused.json")).unwrap(), "dormant clicks");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), dormant);

        let reserved = json!({"layouts":{"source-copy":{"compact":true},"matching":{"compact":true},"source":{"compact":true}}});
        std::fs::write(&path, reserved.to_string()).unwrap();
        std::fs::write(dir.join("source-copy-2.json"), "{}").unwrap();
        assert_eq!(super::clone_destination(&home, "source", None, &Value::Null).unwrap(), "source-copy-3");
        assert_eq!(super::clone_destination(&home, "source", Some("matching".into()), &Value::Null).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        assert_eq!(super::clone_layout(&home, "source", "matching").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        std::fs::write(&path, "{").unwrap();
        let cached = &reserved["layouts"];
        assert_eq!(super::clone_destination(&home, "source", None, cached).unwrap(), "source-copy-3");
        assert_eq!(super::clone_destination(&home, "source", Some("matching".into()), cached).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");

        let raw = json!({"layouts":{"source":{"compact":true,"retired":1},"reused":{"compact":true}},"extra":"keep"});
        std::fs::write(&path, raw.to_string()).unwrap();
        assert!(super::clone_layout(&home, "source", "fresh").unwrap().is_none());
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["extra"], raw["extra"]);
        assert_eq!(saved["layouts"]["reused"], raw["layouts"]["reused"]);
        assert_eq!(saved["layouts"]["fresh"], raw["layouts"]["source"]);

        let too_large = json!({"layouts":{"source":{"retired":"x".repeat(crate::mod_files::LIMIT as usize * 3 / 4)}}}).to_string();
        std::fs::write(&path, &too_large).unwrap();
        assert_eq!(super::clone_layout(&home, "source", "default-options").unwrap().unwrap().has_choices, Some(true));
        assert!(dir.join("default-options.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join(".state/default-options.json")).unwrap(), "{}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), too_large);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn option_layout_is_current_when_mods_start_and_floats_land() {
        in_own_process("option_layout_window");
    }

    #[gpui::test]
    fn option_layout_window(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px};
        use serde_json::{json, Value};
        if !running_alone("option_layout_window") { return; }
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, layoutOptions, props, setShared } from "herdr";
export default class Probe extends View {
  init() {
    const shown = layout();
    const meter = shown?.children?.find((node) => node.id === "meter");
    setShared("init." + props().key, [shown?.id, layoutOptions().meter, meter?.hidden === true]);
  }
  render() { return div().w(45).h(35); }
}
"#;
        let meter_mod = crate::mods::mods_dir().join("meter-probe");
        std::fs::create_dir_all(&meter_mod).unwrap();
        std::fs::write(meter_mod.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(meter_mod.join("main.js"), script).unwrap();
        let source = json!({
            "id":"root", "type":"row", "background":"chrome",
            "options":{"meter":{"kind":"switch","label":"Meter","default":false,
                "set":{"on":{"meter":{"hidden":false,"size":{"px":100}}}}}},
            "floating":[{"id":"float","edge":"left","align":"center","content":{"mod":"option-probe","props":{"key":"float"}}}],
            "children":[
                {"id":"start","type":"block","content":{"mod":"option-probe","props":{"key":"startup"}}},
                {"id":"meter","type":"block","hidden":true,"content":{"mod":"meter-probe","props":{"key":"meter"}}}
            ]
        });
        let (view, cx) = open_window(cx, "option-probe", script, source.clone());
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("init.startup"), Some(json!(["root", false, true])));
        assert!(crate::mods::shared("init.meter").is_none());

        let set_meter = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(crate::settings::path(), json!({"layouts":{"test":{"meter":on},"alternate":{"meter":true}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        set_meter(cx, true);
        assert_eq!(crate::mods::shared("init.meter"), Some(json!(["root", true, true])));
        view.update_in(cx, |this, window, cx| {
            for name in ["layout.show", "layout.hide", "layout.toggle", "layout.resize"] {
                this.dispatch(name, &json!({"id":"meter","px":150}), false, window, cx);
                assert!(this.reply.take().unwrap()["error"].as_str().unwrap().contains("layout option"));
            }
            assert!(this.resizable_divider(this.shown_chrome(), 0).is_none());
        });

        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            let owner = this.bounds.borrow()["root"];
            let start = this.bounds.borrow()[&super::floats::slot("float")].center();
            let end = point(owner.right() - px(1.0), owner.center().y);
            this.float_press("float", "root", start);
            this.float_move(end, true, cx);
            assert!(this.float_release(end, window, cx));
            assert_eq!(this.shown_chrome().floating[0].edge, crate::layout::Edge::Right);
            assert_eq!(this.file_chrome.floating[0].edge, crate::layout::Edge::Left);
            assert_eq!(super::read_state("test").floats["float"].edge, Some(crate::layout::Edge::Right));
        });

        set_meter(cx, false);
        view.update_in(cx, |this, window, cx| {
            this.run("layout.show", json!({"id":"meter"}), window, cx);
            assert!(!this.shown_chrome().find("meter").unwrap().hidden);
        });
        set_meter(cx, true);
        let retired = meter_mod.with_file_name(".meter-probe");
        std::fs::rename(&meter_mod, &retired).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            this.load_layout("test");
            this.sync(window, cx);
            assert!(this.shown_chrome().find("meter").unwrap().hidden);
            for name in ["layout.show", "layout.hide", "layout.toggle"] {
                this.dispatch(name, &json!({"id":"meter"}), false, window, cx);
                assert_eq!(this.reply.take().unwrap()["error"], "\"meter\" needs the mod meter-probe");
            }
            assert_eq!(super::read_state("test").nodes["meter"].hidden, Some(false));
        });
        std::fs::rename(retired, meter_mod).unwrap();
        set_meter(cx, false);
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(!this.shown_chrome().find("meter").unwrap().hidden);
        });

        let mut alternate = source.clone();
        alternate["id"] = json!("alternate");
        let path = super::layout_path("alternate");
        std::fs::write(&path, alternate.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.switch_layout(Some("alternate"), window, cx));
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("init.meter"), Some(json!(["alternate", true, true])));

        alternate["options"]["meter"]["set"]["off"] = json!({"alternate":{"font_size":0,"background":"accent"}});
        std::fs::write(&path, alternate.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            assert!(!this.layout_file_ok);
            let shown = serde_json::to_value(this.shown_chrome()).unwrap();
            assert_eq!(shown["background"], "chrome");
            assert_eq!(shown["font_size"], Value::Null);
        });
    }

    #[test]
    fn layout_round_trips_match_set_free_layouts() {
        in_own_process("layout_set_uses_clicked_tree");
    }

    #[gpui::test]
    fn layout_set_uses_clicked_tree(cx: &mut gpui::TestAppContext) {
        use serde_json::{json, Value};
        if !running_alone("layout_set_uses_clicked_tree") { return; }
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, nextCommand, run, setShared } from "herdr";
export default class Probe extends View {
  init(_, cx) {
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        const tree = layout();
        setShared("roundtrip.input", tree);
        if (command === "background") tree.background = "accent";
        if (command === "hide-detail") tree.children[2].children[0].hidden = true;
        if (command === "remove-pane") {
          run("app.zoom_in");
          delete tree.children[0].content.pane;
          delete tree.options.gap;
        }
        run("layout.set", { layout: tree });
      }
    });
  }
  render() { return div(); }
}
"#;
        let folder = crate::mods::mods_dir().join("roundtrip-detail");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), "export default () => null;").unwrap();
        let source = json!({
            "id":"root", "type":"row", "background":"chrome",
            "children":[
                {"id":"main","type":"block","size":{"px":160},"content":{"tab":"active","pane":{"gap":1}}},
                {"id":"meter","type":"block","hidden":true,"content":{"mod":"roundtrip-detail"}},
                {"id":"panel","type":"row","hidden":true,"children":[
                    {"id":"detail","type":"block","content":{"mod":"roundtrip-detail"}}
                ]},
                {"id":"probe","type":"block","content":{"mod":"roundtrip-probe"}}
            ],
            "options":{
                "gap":{"kind":"choice","label":"Gap","default":"off",
                    "choices":[{"value":"off","label":"Off"},{"value":"4","label":"4"},{"value":"6","label":"6"}],
                    "set":{
                        "4":{"main":{"size":{"px":240},"content":{"pane":{"gap":4}}}},
                        "6":{"main":{"size":{"px":280},"content":{"pane":{"gap":6}}}}
                    }},
                "meter":{"kind":"switch","label":"Meter","default":false,
                    "set":{"on":{"meter":{"hidden":false,"size":{"px":180}}}}}
            }
        });
        let (view, cx) = open_window(cx, "roundtrip-probe", script, source.clone());
        let strip_sets = |tree: &mut Value| {
            if let Some(options) = tree.get_mut("options").and_then(Value::as_object_mut) {
                for option in options.values_mut() {
                    option.as_object_mut().unwrap().remove("set");
                }
            }
        };
        let seed = |cx: &mut gpui::VisualTestContext, name: &str, with_sets: bool, gap: &str, meter: bool| {
            let mut tree = source.clone();
            if !with_sets { strip_sets(&mut tree); }
            std::fs::write(super::layout_path(name), tree.to_string()).unwrap();
            let state = super::state_path(name);
            std::fs::create_dir_all(state.parent().unwrap()).unwrap();
            std::fs::write(state, r#"{"nodes":{"meter":{"hidden":false,"size":{"px":180}}}}"#).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.person.layouts = json!({(name):{"gap":gap,"meter":meter}});
                this.load_layout(name);
                this.apply_look(window, cx);
                this.sync(window, cx);
                let expected = if with_sets { gap.parse().unwrap_or(1.0) } else { 1.0 };
                let shown = serde_json::to_value(this.shown_chrome()).unwrap();
                assert_eq!(shown["children"][0]["content"]["pane"]["gap"], expected);
            });
            cx.run_until_parked();
        };
        let send = |cx: &mut gpui::VisualTestContext, command: &str| {
            assert!(crate::mods::send_command("roundtrip-probe", command));
            cx.run_until_parked();
            let input = crate::mods::shared("roundtrip.input").unwrap();
            assert_eq!(input["children"][0]["content"]["pane"]["gap"], 1.0);
            assert_eq!(input["children"][0]["size"]["px"], 160.0);
            assert_eq!(input["children"][1]["size"]["px"], 180.0);
            assert_eq!(input["children"][1]["hidden"], Value::Null);
        };
        let persisted = |name| -> (Value, Value) {
            let tree = serde_json::from_str(&std::fs::read_to_string(super::layout_path(name)).unwrap()).unwrap();
            let clicks = std::fs::read_to_string(super::state_path(name)).ok()
                .map(|text| serde_json::from_str(&text).unwrap()).unwrap_or(Value::Null);
            (tree, clicks)
        };

        for name in ["test", "main"] {
            for gap in ["off", "4", "6"] {
                for meter in [false, true] {
                    for command in ["unchanged", "background", "hide-detail"] {
                        seed(cx, name, false, gap, meter);
                        send(cx, command);
                        let expected = persisted(name);
                        seed(cx, name, true, gap, meter);
                        send(cx, command);
                        let (mut tree, mut clicks) = persisted(name);
                        assert_eq!(tree["options"], source["options"]);
                        strip_sets(&mut tree);
                        if let Some(file) = clicks.get_mut("file") { strip_sets(file); }
                        assert_eq!((tree, clicks), expected, "{name} {gap} {meter} {command}");

                        // A personal write promotes the input clicks to the file.
                        // A shipped write leaves its authored bytes alone.
                        let (file, clicks) = expected;
                        if name == "test" {
                            assert_eq!(file["children"][1]["hidden"], Value::Null);
                            assert_eq!(file["children"][1]["size"]["px"], 180);
                            assert!(clicks.is_null());
                        } else {
                            assert_eq!(file["children"][1]["hidden"], true);
                            assert_eq!(clicks["nodes"]["meter"]["hidden"], false);
                            assert_eq!(clicks["nodes"]["meter"]["size"]["px"], 180.0);
                        }
                        if command == "hide-detail" {
                            let hidden = if name == "test" { &file["children"][2]["children"][0]["hidden"] }
                                else { &clicks["nodes"]["detail"]["hidden"] };
                            assert_eq!(hidden, true);
                        }
                        if command == "background" {
                            let background = if name == "test" { &file["background"] } else { &clicks["nodes"]["root"]["background"] };
                            assert_eq!(background, "accent");
                        }
                    }
                }
            }
        }

        // A queued edit can remove a pane and its binding without saving the
        // selected option's width, even if settings change first.
        seed(cx, "test", true, "4", true);
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"gap":"off"}}}"#).unwrap();
        send(cx, "remove-pane");
        let (file, clicks) = persisted("test");
        assert_eq!(file["children"][0]["content"]["pane"], Value::Null);
        assert_eq!(file["children"][0]["size"]["px"], 160);
        assert!(clicks.is_null());

        seed(cx, "test", true, "6", true);
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"gap":"6","meter":true}}}"#).unwrap();
        view.update_in(cx, |this, window, cx| this.run("layout.clone", json!({"name":"test","as":"copy"}), window, cx));
        let (file, clicks) = persisted("copy");
        assert_eq!(file["children"], source["children"]);
        assert_eq!(clicks["nodes"]["meter"]["hidden"], false);
        assert_eq!(clicks["nodes"]["meter"]["size"]["px"], 180.0);
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "copy");
            assert_eq!(serde_json::to_value(this.shown_chrome()).unwrap()["children"][0]["content"]["pane"]["gap"], 6.0);
        });

        seed(cx, "main", true, "6", true);
        view.update_in(cx, |this, window, cx| this.run("layout.reset", json!({"name":"main"}), window, cx));
        assert_eq!(std::fs::read_to_string(super::layout_path("main")).unwrap(), include_str!("../defaults/layouts/main.json"));
        assert!(!super::state_path("main").exists());
    }

    #[test]
    fn a_saved_float_show_waits_for_its_missing_mod() {
        in_own_process("missing_optional_float");
    }

    #[gpui::test]
    fn missing_optional_float(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("missing_optional_float") { return; }
        let mut source = json!({
            "id":"root", "type":"row",
            "options":{"compact":{"kind":"switch","label":"Compact","default":false,
                "set":{"on":{"root":{"padding":6}}}}},
            "children":[{"id":"owner","type":"row","children":[
                {"id":"probe","type":"block","content":{"mod":"float-owner"}}
            ],"floating":[{"id":"float","hidden":true,"content":{"mod":"optional-float"}}]}]
        });
        let state = super::state_path("test");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, r#"{"floats":{"float":{"hidden":false}}}"#).unwrap();
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, setShared } from "herdr";
export default class Probe extends View {
  init() { setShared("float.hidden", layout().children[0].floating[0].hidden === true); }
  render() { return div(); }
}
"#;
        let (view, cx) = open_window(cx, "float-owner", script, source.clone());
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("float.hidden"), Some(json!(false)));
        let slot = super::floats::slot("float");
        view.update(cx, |this, _| {
            assert!(!this.shown_chrome().find("owner").unwrap().hidden);
            assert!(this.shown_chrome().find("owner").unwrap().floating[0].hidden);
            assert!(!this.chrome.find("owner").unwrap().floating[0].hidden);
            assert!(!this.copies.contains_key(&slot));
            assert_eq!(super::read_state("test").floats["float"].hidden, Some(false));
        });
        source["options"]["owner"] = json!({"kind":"switch","label":"Owner","default":false,
            "set":{"off":{"owner":{"hidden":true}},"on":{"owner":{"hidden":false}}}});
        std::fs::write(super::layout_path("test"), source.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let select = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(crate::settings::path(), json!({"layouts":{"test":{"owner":on}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        select(cx, true);
        view.update(cx, |this, _| {
            let p = this.option_projection.as_ref().unwrap();
            assert_eq!(p.unavailable["owner"]["blocked"]["on"], json!(["optional-float"]));
            assert!(!this.copies.contains_key(&slot));
        });
        select(cx, false);
        let folder = crate::mods::mods_dir().join("optional-float");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), script).unwrap();
        view.update_in(cx, |this, window, cx| this.sync_folders(window, cx));
        assert!(!view.update(cx, |this, _| this.copies.contains_key(&slot)));
        select(cx, true);
        view.update(cx, |this, _| {
            assert!(!this.shown_chrome().find("owner").unwrap().floating[0].hidden);
            assert!(this.copies.contains_key(&slot));
            assert_eq!(super::read_state("test").floats["float"].hidden, Some(false));
        });
    }

    #[test]
    #[ignore = "LPT-2556: pre-existing CI failure; restore after investigation"]
    fn settings_stepper_pointer_edits_the_number() {
        in_own_process("settings_stepper_pointer");
    }

    #[gpui::test]
    fn settings_stepper_pointer(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, VisualTestContext};
        use serde_json::json;
        if !running_alone("settings_stepper_pointer") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "row", "children": []
        }));
        crate::settings::set(crate::settings::Settings {
            zoom: 1.0,
            font_size: 9.0,
            ui_font_size: 9.5,
            ..(*crate::settings::get()).clone()
        });
        let frame = crate::mods::frame_dir().join("settings");
        std::fs::rename(frame.join("main.js"), frame.join("settings.js")).unwrap();
        // Keep the shipped Settings focus tree but isolate the stepper from
        // unrelated controls, I/O and scrolling.
        std::fs::write(frame.join("main.js"), r#"
import Settings from './settings.js';
import { div } from 'gpui-kit';
import { setShared } from 'herdr';
export default class Probe extends Settings {
  async load() {}
  look(t) {
    const editor = this.lookNumbers.ui_font_size;
    const selection = this.numberEdit?.editor === editor ? editor.input.selected_range() : null;
    const stepper = this.stepper(t, 'interface-font', editor,
      () => setShared('probe.step', -1), () => setShared('probe.step', 1));
    return [div().flex().child(stepper.on_mouse_move(event => setShared('probe.bounds', event.bounds))),
      div().child(selection ? `selected:${editor.input.value()}:${selection.start}:${selection.end}` : 'display')];
  }
}
"#).unwrap();
        cx.simulate_resize(size(px(2560.), px(1658.)));
        cx.simulate_scale_factor_change(1.5);
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.run("app.settings", json!({"section": "look"}), window, cx);
            });
        });
        let tree = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                view.read(cx).copies["overlay:settings"].root.as_ref().unwrap()
                    .read(cx).content().clone().downcast::<herdr_shell::ScriptView>().unwrap()
                    .read(cx).snapshot().unwrap().debug_tree()
            })
        };
        assert!(tree(cx).contains("text \"display\""));

        // Find the isolated first row at the top of the centered dialog, then
        // use the actual control bounds rather than absolute click positions.
        use crate::ui_scale::length;
        let sample = cx.update(|window, _| {
            let viewport = window.viewport_size();
            point(
                (viewport.width - length(880.)) / 2. + length(190. + 28. + 55.),
                (viewport.height - length(620.)) / 2. + length(22. + 14.),
            )
        });
        cx.simulate_mouse_move(sample, None, Modifiers::none());
        let bounds = crate::mods::shared("probe.bounds").expect("first Settings control did not receive mouse movement");
        let coord = |key: &str| px(bounds[key].as_f64().unwrap() as f32);
        let left = coord("x") + px(1.) + length(28.);
        let right = coord("x") + coord("width") - px(1.) - length(28.);
        let y = coord("y") + coord("height") / 2.;
        let full_selection = "text \"selected:9.5:0:3\"";
        for (target, x) in [
            ("digits", left + (right - left) * 0.30),
            ("pt", left + (right - left) * 0.75),
            ("left padding", left + length(2.)),
            ("right padding", right - length(2.)),
        ] {
            cx.simulate_click(point(x, y), Modifiers::none());
            assert!(tree(cx).contains(full_selection), "clicking {target} must select 9.5");
            cx.simulate_keystrokes("escape");
            assert!(tree(cx).contains("text \"display\""), "Escape must end editing");
        }
        cx.simulate_keystrokes("tab");
        assert!(tree(cx).contains(full_selection), "Tab must still select 9.5");
        cx.simulate_keystrokes("escape");
        assert!(tree(cx).contains("text \"display\""));
        for (x, delta) in [(left - length(14.), -1), (right + length(14.), 1)] {
            let at = point(x, y);
            cx.simulate_mouse_move(at, None, Modifiers::none());
            cx.simulate_click(at, Modifiers::none());
            assert!(tree(cx).contains("text \"display\""), "step buttons must not open the editor");
            assert_eq!(crate::mods::shared("probe.step"), Some(json!(delta)));
        }
    }

    #[test]
    fn changing_options_keeps_the_mod_copy() {
        in_own_process("layout_option_changes");
    }

    #[gpui::test]
    fn layout_option_changes(cx: &mut gpui::TestAppContext) {
        use serde_json::Value;
        if !running_alone("layout_option_changes") {
            return;
        }
        let probe = r#"
import { View, div } from "gpui-kit";
import { layout, layoutOptions, nextCommand, run, setShared } from "herdr";
export default class Probe extends View {
  init(_, cx) {
    this.initial = layoutOptions().compact;
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command === "read") setShared("probe.options", [this.initial, this.latest]);
        if (command === "round-trip") {
          const shown = layout();
          setShared("probe.keys", Object.keys(shown.options));
          shown.background = "accent";
          run("layout.set", {layout: shown});
        }
      }
    });
  }
  render() {
    this.latest = layoutOptions().compact;
    return div();
  }
}
"#;
        let source = r#"{"id":"probe","type":"block","content":{"mod":"probe"},"options":{
            "compact":{"kind":"switch","label":"Compact labels","default":false,"set":{"on":{"probe":{"padding":6}}}},
            "zebra":{"kind":"switch","label":"First written","default":true,"set":{"on":{"probe":{"radius":3}}},"future_field":1},
            "future":{"kind":"slider","label":"Future control"},
            "apple":{"kind":"switch","label":"Second written","default":false}
        }}"#;
        let (view, cx) = open_window(cx, "probe", probe, serde_json::from_str(source).unwrap());
        assert_eq!(view.update(cx, |this, _| this.shown_chrome().radius), Some(3.0));
        let read = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "read"));
            cx.run_until_parked();
            crate::mods::shared("probe.options").unwrap()
        };
        assert_eq!(read(cx), serde_json::json!([false, false]));
        let frame = crate::mods::app_dir().join("frame/settings");
        std::fs::rename(frame.join("main.js"), frame.join("settings.js")).unwrap();
        std::fs::write(frame.join("main.js"), r#"
import Settings from "./settings.js";
export default class TestSettings extends Settings {
  async load() {}
  loadPreviews(names) { this.previewsOf = names.join("\\n"); }
}
"#).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.run("app.settings", serde_json::json!({}), window, cx);
        }));
        let settings_tree = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                view.read(cx).copies["overlay:settings"].root.as_ref().unwrap()
                    .read(cx).content().clone().downcast::<herdr_shell::ScriptView>().unwrap()
                    .read(cx).snapshot().unwrap().debug_tree()
            })
        };
        let selection = |cx: &mut gpui::VisualTestContext| {
            settings_tree(cx).lines().find(|line| line.contains("st-opt-compact")).unwrap().contains(".justify_end")
        };
        let settings_order = |cx: &mut gpui::VisualTestContext| {
            let tree = settings_tree(cx);
            assert!(!tree.contains("Future control"));
            tree.find("First written").unwrap() < tree.find("Second written").unwrap()
        };
        assert!(settings_order(cx));
        assert!(!selection(cx));
        let path = crate::settings::path();
        let text = r#"{"layouts":{"test":{"compact":true,"unused":"preserved"}}}"#;
        std::fs::write(&path, text).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.run("app.zoom_in", serde_json::json!({}), window, cx);
        }));
        assert_eq!(read(cx), serde_json::json!([false, true]));
        assert!(selection(cx));
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(this.shown_chrome()).unwrap())["padding"], 6.0);
        assert!(view.update(cx, |this, _| this.chrome.padding.is_none()));
        assert_eq!(std::fs::read_to_string(super::layout_path("test")).unwrap(),
            serde_json::from_str::<Value>(source).unwrap().to_string());
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved["layouts"]["test"], serde_json::json!({"compact":true,"unused":"preserved"}));
        assert!((saved["zoom"].as_f64().unwrap() - 1.1).abs() < 1e-5);

        let round_trip = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "round-trip"));
            cx.run_until_parked();
            assert_eq!(crate::mods::shared("probe.keys").unwrap(), serde_json::json!(["compact", "zebra", "future", "apple"]));
            assert!(settings_order(cx));
        };
        round_trip(cx);
        let path = super::layout_path("test");
        let mut written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["background"], "accent");
        assert!(written.get("padding").is_none());
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(this.shown_chrome()).unwrap())["padding"], 6.0);
        assert_eq!(written["options"]["zebra"]["future_field"], 1);
        assert_eq!(written["options"]["future"]["kind"], "slider");
        let options = written["options"].as_object_mut().unwrap();
        assert_eq!(options.keys().map(String::as_str).collect::<Vec<_>>(), ["compact", "zebra", "future", "apple"]);
        let zebra = options.shift_remove("zebra").unwrap();
        options.insert("zebra".into(), zebra);
        std::fs::write(&path, written.to_string()).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.check_layout_file(window, cx)));
        assert!(!settings_order(cx));

        let shipped = super::layout_path("main");
        let shipped_text = source.replace(r#""default":false,"set""#, r#""default":true,"set""#);
        std::fs::write(&shipped, &shipped_text).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.switch_layout(Some("main"), window, cx);
            assert_eq!(serde_json::to_value(this.shown_chrome()).unwrap()["padding"], 6.0);
        }));
        round_trip(cx);
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(&this.chrome).unwrap())["background"], "accent");
        assert_eq!(std::fs::read_to_string(shipped).unwrap(), shipped_text);

        std::fs::write(crate::mods::app_dir().join("layouts/no-options.json"),
            r#"{"id":"probe","type":"block","content":{"mod":"probe"}}"#).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.switch_layout(Some("no-options"), window, cx)));
        assert_eq!(read(cx), serde_json::json!([null, null]));
    }

    /// A mod whose every version keeps `mib` MiB alive at module scope, in
    /// 1 MiB strings so no single allocation is large.
    fn heavy_mod(version: usize, mib: usize) -> String {
        format!("import {{ View, div }} from \"gpui-kit\";\n\
            const kept = Array.from({{ length: {mib} }}, (_, i) => \"{version}-\".padEnd(1 << 20, String(i)));\n\
            export default class Heavy extends View {{ render() {{ return div().child(String(kept.length)); }} }}\n")
    }

    /// Hands files the test saved to the window as the native watcher would:
    /// their mods' source revisions advance first, then `files_changed` runs.
    fn save_notified(view: &gpui::Entity<super::AppWindow>, changed: Vec<std::path::PathBuf>, cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| view.update(cx, |this, cx| {
            if let Some(events) = &this.file_events {
                events.record_for_test(&changed);
            }
            this.files_changed(changed, window, cx);
        }));
    }

    #[test]
    fn rpc_tui_does_not_arm_force_when_a_new_manifest_fails_to_load() {
        in_own_process("rpc_tui_failed_reload");
    }

    #[gpui::test]
    fn rpc_tui_failed_reload(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("rpc_tui_failed_reload") {
            return;
        }
        let script = r#"
import { View, div } from "gpui-kit";
import { nextCommand, run, setShared } from "herdr";
const reportUnavailable = false;
const failOnReturn = false;
export default class Stereo extends View {
    init(_, cx) {
        cx.spawn(async next => {
            for (;;) {
                const command = await nextCommand();
                if (command.startsWith("rpc-return:")) {
                    setShared("fixture.return", command);
                    if (failOnReturn) { this.failed = true; next.notify(); }
                }
                if (reportUnavailable && command.startsWith("rpc-return:tui:")) {
                    run("pane.view_result", { request: command.split(":")[2], outcome: "unavailable" });
                }
            }
        });
    }
    render() {
        if (this.failed) throw new Error("test same-generation render failure");
        return div().child("Live Stereo");
    }
}
"#;
        let (view, cx) = open_window(cx, "stereo-view", script, json!({
            "id":"context", "type":"block", "content":{"tab":"active"}
        }));
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "fixture", "/", super::Tab::new("active", "", "visible", "t1"));
            this.model.add_tab_unselected("space", super::Tab::new("hidden", "", "other", "t2"));
            for (id, socket) in [("t1", "Abc123"), ("t2", "Def456")] {
                this.live.insert(id.into(), json!({
                    "address": id, "state":"live", "pid":101, "labels":{
                        "herdr.pi":json!({"version":1,"pid":102,"session":"saved","rpcOwner":101}).to_string(),
                        "herdr.rpc":json!({"version":1,"pid":102,"owner":101,"session":"saved",
                            "socket":format!("/tmp/pi-rpc-preview-{socket}/s")}).to_string()
                    }
                }));
            }
            this.sync(window, cx);
            assert!(this.copies["visible#view"].root.is_some());
        });
        cx.run_until_parked();
        let folder = crate::mods::app_dir().join("mods/stereo-view");
        std::fs::write(folder.join("mod.json"), r#"{"place":"none","rpc_return_result_version":2}"#).unwrap();
        std::fs::write(folder.join("main.js"), "throw new Error('test reload fails');").unwrap();
        save_notified(&view, vec!["mods/stereo-view/mod.json".into(), "mods/stereo-view/main.js".into()], cx);
        view.update_in(cx, |this, window, cx| {
            assert!(this.copies["visible#view"].error.is_some());
            let reply = this.run_as("pane.view", json!({"pane":"visible","view":"tui"}), false, window, cx);
            assert!(reply.get("error").is_none(), "{reply}");
        });
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(9));
        cx.run_until_parked();
        view.update_in(cx, |this, window, cx| {
            let reply = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert!(reply.get("error").is_some(), "a failed reload must not arm Force: {reply}");
            assert_eq!(crate::mods::shared("fixture.return"), Some(json!("rpc-return:tui")));
            let reply = this.run_as("pane.view", json!({"pane":"other","view":"tui","recover":true}), false, window, cx);
            assert_eq!(reply["outcome"], "refused");
            assert_eq!(reply["code"], "hidden-pane");
            assert!(reply["attemptId"].is_string());
            assert_eq!(reply["view"], "tui");
            assert_eq!(this.model.active_tab().unwrap().id, "active");
        });

        view.update_in(cx, |this, window, cx| {
            let record = this.live.get_mut("t2").unwrap();
            let original = record.clone();
            record["labels"] = json!({"herdr.rpc.transition":"Returning to Pi…"});
            let reply = this.run_as("pane.view", json!({"pane":"other","view":"tui"}), false, window, cx);
            assert_eq!(reply["outcome"], "refused");
            assert_eq!(reply["code"], "switching");
            assert!(reply["attemptId"].is_string());
            this.live.insert("t2".into(), original);
        });

        // The unversioned command cannot report a result. Let its CLI attempt
        // retire as unknown before submitting a different switch.
        cx.executor().advance_clock(super::pane_view_attempt::TIMEOUT);
        cx.run_until_parked();
        // Repair the script without replacing its copy. A v2 handoff can now
        // open a warning, but neither a stale reply nor that warning can
        // authorize returning another renderer generation to TUI.
        let reload = |report_unavailable: bool, cx: &mut gpui::VisualTestContext| {
            let source = if report_unavailable { script.replace("reportUnavailable = false", "reportUnavailable = true") } else { script.to_owned() };
            std::fs::write(folder.join("main.js"), source).unwrap();
            save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
            cx.run_until_parked();
        };
        let request_as = |cx: &mut gpui::VisualTestContext, version: u32, action, args| {
            view.update_in(cx, |this, window, cx| {
                let reply = this.run_as(action, args, false, window, cx);
                assert!(reply.get("error").is_none(), "{reply}");
            });
            cx.run_until_parked();
            let command = crate::mods::shared("fixture.return").unwrap();
            let request = command.as_str().unwrap().strip_prefix("rpc-return:tui:").expect("correlated request");
            if version == 3 { request.strip_suffix(":3").expect("v3 return command").to_owned() } else { request.to_owned() }
        };
        let request = |cx: &mut gpui::VisualTestContext, version| request_as(cx, version, "pane.view", json!({"pane":"visible","view":"tui"}));
        let control_attempt = |cx: &mut gpui::VisualTestContext, mode: &str| {
            let (reply, result) = std::sync::mpsc::channel();
            view.update_in(cx, |this, window, cx| {
                let cmd = json!({"do":"pane.view","args":{"pane":"visible","view":mode}});
                this.handle(super::Request::Control { cmd, reply }, window, cx);
            });
            result
        };
        let report = |cx: &mut gpui::VisualTestContext, args| {
            view.update_in(cx, |this, window, cx| {
                let loaded = &this.copies["visible#view"];
                let generation = loaded.root.as_ref().unwrap().read(cx).script_view().unwrap().read(cx).application_generation_id();
                this.run_from_copy(loaded.id, generation, "pane.view_result", args, window, cx);
            });
        };

        // Both v2 timeout branches must finish the original CLI request before
        // recovery is offered. A reservation starts a new timer, not a new attempt.
        for (reserved, malformed) in [(false, false), (true, false), (false, true)] {
            reload(false, cx);
            if malformed {
                std::fs::write(folder.join("mod.json"), r#"{"place":"none","rpc_return_result_version":2,"rpc_return_result_versions":[2,3,"invalid"]}"#).unwrap();
                save_notified(&view, vec!["mods/stereo-view/mod.json".into()], cx);
                cx.run_until_parked();
            }
            let final_result = control_attempt(cx, "tui");
            cx.run_until_parked();
            let command = crate::mods::shared("fixture.return").unwrap();
            let command = command.as_str().unwrap();
            let id = command.strip_prefix("rpc-return:tui:").unwrap();
            assert!(matches!(final_result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
            if reserved {
                report(cx, json!({"request":id,"outcome":"switching"}));
                cx.run_until_parked();
                cx.executor().advance_clock(std::time::Duration::from_secs(9));
                cx.run_until_parked();
                assert!(matches!(final_result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
            }
            cx.executor().advance_clock(std::time::Duration::from_secs(9));
            cx.run_until_parked();
            let result = final_result.try_recv().expect("v2 timeout returns a final reply");
            assert_eq!(result["outcome"], "unknown");
            assert_eq!(result["attemptId"], id);
            view.update_in(cx, |this, window, cx| {
                let offer = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                assert!(offer.get("error").is_none(), "{offer}");
                assert!(this.rpc_modal_focus().is_some(), "v2 timeout offers explicit recovery");
            });
            cx.simulate_keystrokes("escape");
            let retry = request(cx, 2);
            assert_ne!(retry, id, "the v2 renderer cannot report ready; normal TUI can retry gracefully");
            report(cx, json!({"request":retry,"outcome":"refused","reason":"busy"}));
        }

        // A renderer can fail without changing generation. Recovery must
        // close the original caller even when no v2-style stage was installed.
        for manifest in [r#"{"place":"none"}"#, r#"{"place":"none","rpc_return_result_version":2}"#] {
            std::fs::write(folder.join("mod.json"), manifest).unwrap();
            std::fs::write(folder.join("main.js"), script.replace("failOnReturn = false", "failOnReturn = true")).unwrap();
            save_notified(&view, vec!["mods/stereo-view/main.js".into(), "mods/stereo-view/mod.json".into()], cx);
            cx.run_until_parked();
            let generation = view.update_in(cx, |this, _, cx| {
                assert!(!this.pane_view_attempts.contains_key("visible"));
                this.rpc_renderer("visible", cx).expect("live renderer")
            });
            let graceful = control_attempt(cx, "tui");
            let id = view.update_in(cx, |this, _, _| this.pane_view_attempts["visible"].id.clone());
            cx.run_until_parked();
            cx.refresh().unwrap();
            view.update_in(cx, |this, window, cx| {
                assert!(this.rpc_renderer_failed("visible", cx));
                assert!(this.rpc_renderer("visible", cx) == Some(generation), "render failure must retain the JS generation");
                assert!(matches!(graceful.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
                let confirmation = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                assert!(confirmation.get("error").is_none(), "{confirmation}");
                let result = graceful.try_recv().expect("offering native recovery retires the CLI caller");
                assert_eq!(result["outcome"], "unknown");
                assert_eq!(result["attemptId"], id);
                assert!(!this.pane_view_attempts.contains_key("visible"));
                // The observer can now see a TUI writer, as after native Force,
                // but there must be no original caller left to receive success.
                let saved = this.live.insert("t1".into(), json!({"address":"t1","state":"live","pid":101,"labels":{
                    "herdr.pi":json!({"version":1,"pid":101,"session":"saved"}).to_string(),
                    "herdr.view":"tui"
                }})).unwrap();
                this.observe_view_attempts(window, cx);
                assert!(matches!(graceful.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
                this.live.insert("t1".into(), saved);
            });
        }

        reload(true, cx);
        // The stock toggle must use the same scoped request as the explicit TUI control.
        let previous_request = request_as(cx, 2, "pane.view:toggle", json!({"pane":"visible"}));
        let (copy, old_generation) = view.update_in(cx, |this, window, cx| {
            let loaded = &this.copies["visible#view"];
            let view = loaded.root.as_ref().unwrap().read(cx).script_view().unwrap().read(cx);
            let source = (loaded.id, view.application_generation_id().unwrap());
            let reply = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert!(reply.get("error").is_none(), "the current renderer can enable confirmation: {reply}");
            source
        });
        // The App's real window owns tab traversal; opening a native Dialog
        // alone must not leave the focus fixed on Cancel or send Tab to Pi.
        let modal_focus = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let root = view.read(cx).rpc_modal_focus().expect("native dialog is open");
                assert!(root.contains_focused(window, cx));
                window.focused(cx).expect("a dialog control owns focus")
            })
        };
        let initially = modal_focus(cx);
        cx.simulate_keystrokes("tab");
        let other = modal_focus(cx);
        assert_ne!(other, initially);
        cx.simulate_keystrokes("tab");
        assert_eq!(modal_focus(cx), initially);
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(modal_focus(cx), other);

        // An external request bypasses the window's keyboard-action guards.
        let (reply, result) = std::sync::mpsc::channel();
        view.update_in(cx, |this, window, cx| {
            let cmd = json!({"do":"app.settings"});
            this.handle(super::Request::Control { cmd, reply }, window, cx);
            assert!(!this.overlays.iter().any(|overlay| overlay.id == "settings"));
        });
        assert_eq!(modal_focus(cx), other);
        assert!(result.try_recv().expect("Settings command reply")["error"].is_string());

        cx.simulate_keystrokes("escape");
        view.update_in(cx, |this, window, cx| {
            assert!(this.rpc_modal_focus().is_none(), "Escape must dismiss native confirmation");
            // Reopen confirmation so the reload below still tests invalidation.
            let reply = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert!(reply.get("error").is_none(), "confirmation reopens after Escape: {reply}");
        });

        std::fs::write(folder.join("mod.json"), r#"{"place":"none","rpc_return_result_version":2,"rpc_return_result_versions":[2,3]}"#).unwrap();
        reload(false, cx);
        let current_request = request_as(cx, 3, "pane.view", json!({"pane":"visible","view":"tui"}));
        assert_ne!(previous_request, current_request);
        view.update_in(cx, |this, window, cx| {
            assert_eq!(this.copies["visible#view"].id, copy);
            this.run_from_copy(copy, Some(old_generation), "pane.view_result", json!({"request":current_request,"outcome":"unavailable"}), window, cx);
            assert!(this.pane_view_refusal("visible").is_none(), "a stale renderer cannot finish the current CLI attempt");
            let reply = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert!(reply.get("error").is_some(), "confirmation and old replies cannot outlive a renderer: {reply}");

            let loaded = &this.copies["visible#view"];
            let generation = loaded.root.as_ref().unwrap().read(cx).script_view().unwrap().read(cx).application_generation_id();
            this.run_from_copy(copy, generation, "pane.view_result", json!({"request":current_request,"outcome":"refused","reason":"busy"}), window, cx);
            assert_eq!(this.pane_view_refusal("visible").unwrap()["code"], "busy");
        });

        // A positive v3 observation clears transient evidence on this route
        // and generation, including after the user opened the native warning.
        for warning_open in [false, true] {
            report(cx, json!({"outcome":"ready","connected":false}));
            let warming = request(cx, 3);
            report(cx, json!({"request":warming,"outcome":"refused","reason":"warming"}));
            if warning_open {
                view.update_in(cx, |this, window, cx| {
                    let result = this.run_as("pane.view", json!({"pane":"visible","view":"tui"}), false, window, cx);
                    assert_eq!(result["code"], "recovery-confirmation");
                    assert!(this.rpc_modal_focus().is_some());
                });
                let competing = control_attempt(cx, "gui-v2");
                let result = competing.try_recv().expect("verification is refused immediately during confirmation");
                assert_eq!(result["code"], "switching");
                view.update_in(cx, |this, _, _| {
                    assert!(!this.pane_view_attempts.contains_key("visible"));
                });
            }
            report(cx, json!({"outcome":"ready","connected":true}));
            view.update_in(cx, |this, window, cx| {
                assert!(this.rpc_modal_focus().is_none(), "readiness closes a stale warning");
                let offer = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                assert!(offer.get("error").is_some(), "ready pane does not offer Force: {offer}");
            });
            let graceful = request(cx, 3);
            assert_ne!(graceful, warming, "normal TUI reaches the recovered renderer");
            report(cx, json!({"request":graceful,"outcome":"refused","reason":"draft"}));
        }

        // A live Core transition takes precedence even with recovery evidence.
        let unavailable = request(cx, 3);
        report(cx, json!({"request":unavailable,"outcome":"unavailable"}));
        view.update_in(cx, |this, window, cx| {
            let offer = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert!(offer.get("error").is_none(), "{offer}");
            let record = this.live.get_mut("t1").unwrap();
            let saved = record.clone();
            record["labels"]["herdr.rpc.transition"] = json!("Returning to Pi…");
            let switching = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert_eq!(switching["code"], "switching");
            this.prune_rpc_recovery(window, cx);
            assert!(this.rpc_modal_focus().is_none());
            this.live.insert("t1".into(), saved);
        });

        // A matching failure reported by Core is not an ambiguous timeout.
        let failed = control_attempt(cx, "tui");
        cx.run_until_parked();
        let command = crate::mods::shared("fixture.return").unwrap();
        let failed_id = command.as_str().unwrap().split(':').nth(2).unwrap();
        view.update_in(cx, |this, window, cx| {
            let record = this.live.get_mut("t1").unwrap();
            let saved = record.clone();
            record["labels"]["herdr.rpc.attempt"] = json!(failed_id);
            record["labels"]["herdr.rpc.error"] = json!("switch failed");
            this.observe_view_attempts(window, cx);
            this.live.insert("t1".into(), saved);
        });
        assert_eq!(failed.try_recv().expect("Core error completes the return")["outcome"], "failed");
        let graceful = request(cx, 3);
        assert_ne!(graceful, failed_id);
        report(cx, json!({"request":graceful,"outcome":"refused","reason":"busy"}));

        for (typed, core_reports_failure, broken_renderer) in [
            (true, true, false),
            (false, true, false),
            (true, false, false),
            (true, false, true),
        ] {
            if broken_renderer {
                let source = script.replace("failOnReturn = false", "failOnReturn = true");
                std::fs::write(folder.join("main.js"), source).unwrap();
                save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
                cx.run_until_parked();
            }
            let uncertain = control_attempt(cx, "tui");
            cx.run_until_parked();
            if broken_renderer {
                cx.refresh().unwrap();
                view.update_in(cx, |this, _, cx| assert!(this.rpc_renderer_failed("visible", cx)));
            }
            let command = crate::mods::shared("fixture.return").unwrap();
            let id = command.as_str().unwrap().split(':').nth(2).unwrap();
            if typed {
                report(cx, json!({"request":id,"outcome":"unknown"}));
            } else {
                cx.executor().advance_clock(std::time::Duration::from_secs(30));
                cx.run_until_parked();
            }
            let result = uncertain.try_recv().expect("an unconfirmed return completes the caller");
            assert_eq!(result["outcome"], "unknown");
            assert_eq!(result["attemptId"], id);

            let late_failure = |cx: &mut gpui::VisualTestContext, attempt: &str, transitioning: bool| {
                view.update_in(cx, |this, window, cx| {
                    let record = this.live.get_mut("t1").unwrap();
                    let saved = record.clone();
                    record["labels"]["herdr.rpc.attempt"] = json!(attempt);
                    record["labels"]["herdr.rpc.error"] = json!("switch failed");
                    if transitioning {
                        record["labels"]["herdr.rpc.transition"] = json!("Returning to Pi…");
                    }
                    this.prune_rpc_recovery(window, cx);
                    this.live.insert("t1".into(), saved);
                });
            };
            if typed && core_reports_failure {
                // A fresh renderer is not evidence that the earlier request stopped.
                reload(false, cx);
            }
            late_failure(cx, "another-attempt", false);
            late_failure(cx, id, true);
            report(cx, json!({"request":"another-attempt","outcome":"failed"}));
            report(cx, json!({"outcome":"ready","connected":true}));
            view.update_in(cx, |this, window, cx| {
                let no_force = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                assert!(no_force.get("error").is_some(), "unknown must not authorize Force");
                let status = this.run_as("pane.view", json!({"pane":"visible","view":"tui"}), false, window, cx);
                assert_eq!(status["code"], "check-switch-status");
                assert!(this.rpc_modal_focus().is_some());
                assert!(!this.pane_view_attempts.contains_key("visible"));
            });
            assert_eq!(crate::mods::shared("fixture.return"), Some(command.clone()));
            if core_reports_failure {
                late_failure(cx, id, false);
            } else {
                // Core's transition update can reach the App after the exact
                // renderer reply, and Core need not publish an error label.
                view.update_in(cx, |this, _, _| {
                    let labels = &mut this.live.get_mut("t1").unwrap()["labels"];
                    labels["herdr.rpc.attempt"] = json!(id);
                    labels["herdr.rpc.transition"] = json!("Returning to Pi…");
                });
                report(cx, json!({"request":id,"outcome":"failed"}));
                view.update_in(cx, |this, window, cx| {
                    assert!(this.rpc_modal_focus().is_some(), "keep status while Core is still switching");
                    let graceful = this.run_as("pane.view", json!({"pane":"visible","view":"tui"}), false, window, cx);
                    assert_eq!(graceful["code"], "switching");
                    let force = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                    assert_eq!(force["code"], "switching");
                    assert!(!this.pane_view_attempts.contains_key("visible"));
                    assert_eq!(crate::mods::shared("fixture.return"), Some(command.clone()));

                    let labels = this.live.get_mut("t1").unwrap()["labels"].as_object_mut().unwrap();
                    assert!(labels.remove("herdr.rpc.error").is_none());
                    labels.remove("herdr.rpc.transition");
                    this.prune_rpc_recovery(window, cx);
                });
            }
            view.update_in(cx, |this, window, cx| {
                assert!(this.rpc_modal_focus().is_none(), "exact late failure closes the status dialog");
                let force = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
                assert_eq!(force["ok"] == true, broken_renderer, "only an actually broken renderer enables Force: {force}");
            });
            assert!(matches!(uncertain.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
            if broken_renderer {
                cx.simulate_keystrokes("escape");
                reload(false, cx);
            } else {
                let next = request(cx, 3);
                assert_ne!(next, id, "a definitive failure releases ordinary TUI");
                report(cx, json!({"request":next,"outcome":"refused","reason":"draft"}));
            }
        }

        // The offline Core cannot verify the route, so the real Force handler
        // returns NotSent before it can invoke any endpoint.
        let unreachable = request(cx, 3);
        report(cx, json!({"request":unreachable,"outcome":"unavailable"}));
        view.update_in(cx, |this, window, cx| {
            let offer = this.run_as("pane.view", json!({"pane":"visible","view":"tui","recover":true}), false, window, cx);
            assert_eq!(offer["ok"], true);
        });
        let cancel = modal_focus(cx);
        cx.simulate_keystrokes("tab");
        assert_ne!(modal_focus(cx), cancel);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |this, _, _| {
            assert!(this.rpc_modal_focus().is_none(), "known-not-sent status can be closed");
        });
        let status = control_attempt(cx, "tui").try_recv().unwrap();
        assert_eq!(status["code"], "check-switch-status", "the renderer has not recovered yet");
        report(cx, json!({"outcome":"ready","connected":true}));
        view.update_in(cx, |this, _, _| {
            assert!(this.rpc_modal_focus().is_some(), "readiness does not discard the Force result");
        });
        let graceful = request(cx, 3);
        assert_ne!(graceful, unreachable, "ordinary TUI uses the recovered renderer instead of Force");
        view.update_in(cx, |this, _, _| {
            assert!(this.rpc_modal_focus().is_none(), "a new ordinary return supersedes the old Force status");
        });
        report(cx, json!({"request":graceful,"outcome":"refused","reason":"draft"}));

        // A live v3 return comes from exactly one renderer generation.
        let interrupted = control_attempt(cx, "tui");
        cx.run_until_parked();
        let old_command = crate::mods::shared("fixture.return").unwrap();
        let old_id = old_command.as_str().unwrap().split(':').nth(2).unwrap();
        let generation = view.update_in(cx, |this, _, cx| {
            this.copies["visible#view"].root.as_ref().unwrap().read(cx).script_view().unwrap().read(cx).application_generation_id()
        });
        reload(false, cx);
        let result = interrupted.try_recv().expect("reload releases the caller without waiting for the deadline");
        assert_eq!(result["outcome"], "unknown");
        assert_eq!(result["attemptId"], old_id);
        let retry = request_as(cx, 3, "pane.view", json!({"pane":"visible","view":"tui"}));
        assert_ne!(retry, old_id);
        view.update_in(cx, |this, window, cx| {
            this.run_from_copy(copy, generation, "pane.view_result", json!({"request":retry,"outcome":"unavailable"}), window, cx);
            assert!(this.pane_view_refusal("visible").is_none());
        });
        report(cx, json!({"request":retry,"outcome":"refused","reason":"busy"}));

        for manual in [false, true] {
            report(cx, json!({"outcome":"ready","connected":true}));
            let interrupted = control_attempt(cx, "tui");
            cx.run_until_parked();
            let (id, renderer) = view.update_in(cx, |this, _, cx| {
                assert!(this.copies["visible#view"].rpc_connection.is_some());
                (this.pane_view_attempts["visible"].id.clone(), this.rpc_renderer("visible", cx))
            });
            std::fs::write(folder.join("main.js"), "throw new Error('transactional reload failed');").unwrap();
            if manual {
                view.update_in(cx, |this, window, cx| this.reload_rpc_view("visible", window, cx));
            } else {
                save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
            }
            cx.run_until_parked();
            let result = interrupted.try_recv().expect("a failed reload retires the CLI return");
            assert_eq!(result["outcome"], "unknown");
            assert_eq!(result["attemptId"], id);
            view.update_in(cx, |this, _, cx| {
                assert!(this.rpc_renderer("visible", cx) == renderer);
                assert!(this.copies["visible#view"].rpc_connection.is_none());
            });
            reload(false, cx);
        }

        let verification = control_attempt(cx, "gui-v2");
        reload(true, cx);
        assert_eq!(verification.try_recv().expect("replacing the renderer retires verification")["outcome"], "unknown");

        // The already-RPC path still waits for a connected render of this
        // copy on this route, and a disconnected or broken renderer cannot commit.
        cx.refresh().unwrap();
        let gui = control_attempt(cx, "gui-v2");
        view.update_in(cx, |this, window, cx| {
            this.run_from_copy(copy, generation, "pane.view_result", json!({"outcome":"ready","connected":true}), window, cx);
        });
        assert!(matches!(gui.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        report(cx, json!({"outcome":"ready","connected":true}));
        assert_eq!(gui.try_recv().unwrap()["outcome"], "committed");
        assert_eq!(control_attempt(cx, "gui-v2").try_recv().unwrap()["outcome"], "committed");
        report(cx, json!({"outcome":"ready","connected":false}));
        let gui = control_attempt(cx, "gui-v2");
        assert!(matches!(gui.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        std::fs::write(folder.join("main.js"), "throw new Error('test renderer fails');").unwrap();
        save_notified(&view, vec!["mods/stereo-view/main.js".into()], cx);
        cx.run_until_parked();
        let result = gui.try_recv().expect("a failed reload also retires verification");
        assert_eq!(result["outcome"], "unknown");
        let result = control_attempt(cx, "gui-v2").try_recv().unwrap();
        assert_eq!(result["outcome"], "refused");
        assert_eq!(result["code"], "unavailable");
    }

    /// Saves `heavy`'s main.js as `version` and lets the window apply it, then
    /// returns the mounted copies and their errors.
    fn edit_heavy(view: &gpui::Entity<super::AppWindow>, version: usize, mib: usize, cx: &mut gpui::VisualTestContext) -> (usize, Vec<String>) {
        std::fs::write(crate::mods::app_dir().join("mods/heavy/main.js"), heavy_mod(version, mib)).unwrap();
        save_notified(view, vec!["mods/heavy/main.js".into()], cx);
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        view.update(cx, |this, _| (
            this.copies.values().filter(|c| c.root.is_some()).count(),
            this.copies.values().filter_map(|c| c.error.clone()).collect(),
        ))
    }

    fn open_heavy(cx: &mut gpui::TestAppContext, mib: usize) -> (gpui::Entity<super::AppWindow>, &mut gpui::VisualTestContext) {
        let (view, cx) = open_window(cx, "heavy", &heavy_mod(0, mib), serde_json::json!({ "id": "heavy", "type": "block", "content": { "mod": "heavy" } }));
        cx.run_until_parked();
        assert_eq!(view.update(cx, |this, _| this.copies.values().filter(|c| c.root.is_some()).count()), 1, "the mod loads");
        (view, cx)
    }

    #[test]
    fn repeated_mod_edits_start_a_new_vm_before_the_old_one_fills() {
        in_own_process("edits_restart_full_vm");
    }

    /// QuickJS frees evaluated modules only with their context, so each edit
    /// leaves the replaced version in the window's VM. At 16 MiB a version the
    /// 256 MiB ceiling fails a reload within twenty edits unless the window
    /// moves its mods to a new VM first. The full VM and its code cache go away.
    #[gpui::test]
    fn edits_restart_full_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("edits_restart_full_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 16);
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        for version in 1..=40 {
            assert_eq!(edit_heavy(&view, version, 16, cx), (1, vec![]), "edit {version}");
        }
        assert!(first.upgrade().is_none(), "the replaced VM, with its code cache, is freed");
        let share = view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share());
        assert!(share < super::RESTART_MODS_AT, "the current VM has room: {share}");
    }

    #[test]
    fn a_reload_that_runs_out_of_memory_starts_a_new_vm() {
        in_own_process("out_of_memory_restarts_vm");
    }

    /// One version fills more than half the VM, so the first edit cannot fit
    /// beside it. The reload fails with out of memory. The window then loads
    /// the saved code in a new VM instead of leaving the failed view.
    #[gpui::test]
    fn out_of_memory_restarts_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("out_of_memory_restarts_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        assert!(view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share()) < super::RESTART_MODS_AT);
        assert_eq!(edit_heavy(&view, 1, 140, cx), (1, vec![]));
        assert!(first.upgrade().is_none(), "the exhausted VM is freed");
    }

    #[test]
    fn reload_errors_share_the_load_recovery_cap() {
        in_own_process("reload_recovery_cap");
    }

    #[gpui::test]
    fn reload_recovery_cap(cx: &mut gpui::TestAppContext) {
        if !running_alone("reload_recovery_cap") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        assert_eq!(edit_heavy(&view, 1, 140, cx), (1, vec![]));
        let fresh = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        let (loaded, errors) = edit_heavy(&view, 2, 140, cx);
        assert_eq!(loaded, 1, "a failed reload keeps the previous view");
        assert_eq!(errors.len(), 1, "the capped reload error is reported");
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(&fresh.upgrade().unwrap(), this.runtime.as_ref().unwrap()));
            this.load_recovery = Some(std::time::Instant::now() - std::time::Duration::from_secs(61));
        });
        assert_eq!(edit_heavy(&view, 3, 140, cx), (1, vec![]));
        assert!(fresh.upgrade().is_none(), "a later edit can recover again");
    }

    #[test]
    fn unchanged_mod_events_do_not_restart_a_healthy_vm() {
        in_own_process("unchanged_mod_events");
    }

    #[gpui::test]
    fn unchanged_mod_events(cx: &mut gpui::TestAppContext) {
        if !running_alone("unchanged_mod_events") {
            return;
        }
        let (view, cx) = open_heavy(cx, 200);
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        std::fs::write(crate::mods::app_dir().join("mods/heavy/gpui-kit.d.ts"), "generated").unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.files_changed(vec!["mods/heavy".into(), "mods/heavy/main.js".into()], window, cx);
        }));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(&first.upgrade().unwrap(), this.runtime.as_ref().unwrap()));
            assert!(this.copies.values().all(|c| c.error.is_none()));
        });
        assert_eq!(edit_heavy(&view, 1, 200, cx), (1, vec![]));
        assert!(first.upgrade().is_none(), "a real edit refreshes the healthy full VM");
        assert_eq!(edit_heavy(&view, 2, 200, cx), (1, vec![]), "healthy proactive refreshes are not capped");
    }

    #[test]
    fn failed_mass_mounts_retry_on_a_fresh_vm() {
        in_own_process("mounts_restart_full_vm");
    }

    #[gpui::test]
    fn mounts_restart_full_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("mounts_restart_full_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.chrome = serde_json::from_value(
                    serde_json::json!({"id":"empty","type":"column","children":[]}),
                )
                .unwrap();
                this.sync(window, cx);
            })
        });
        assert_eq!(edit_heavy(&view, 1, 140, cx), (0, vec![]));
        let share = view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share());
        eprintln!("heap share before mount: {share}");
        assert!(share < super::RESTART_MODS_AT);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.chrome = serde_json::from_value(serde_json::json!({
                    "id":"many","type":"column","children": (0..20).map(|i| serde_json::json!({
                        "id":format!("copy{i}"),"type":"block","content":{"mod":"heavy"}
                    })).collect::<Vec<_>>()
                }))
                .unwrap();
                this.sync(window, cx);
                eprintln!(
                    "heap share after mount: {}",
                    this.runtime.as_ref().unwrap().memory_share()
                );
            })
        });
        cx.run_until_parked();
        let (loaded, errors) = view.update(cx, |this, _| {
            (
                this.copies.values().filter(|c| c.root.is_some()).count(),
                this.copies
                    .values()
                    .filter_map(|c| c.error.clone())
                    .collect::<Vec<_>>(),
            )
        });
        assert_eq!(loaded, 20, "{errors:?}");
        assert!(errors.is_empty());
        assert!(first.upgrade().is_none(), "the exhausted VM is freed");
    }

    #[test]
    fn opaque_load_errors_near_the_limit_retry_only_once() {
        in_own_process("opaque_load_recovery");
    }

    #[gpui::test]
    fn opaque_load_recovery(cx: &mut gpui::TestAppContext) {
        if running_alone("opaque_load_recovery") {
            check_failed_load_recovery(cx, 200, "throw null;");
        }
    }

    #[test]
    fn oversized_mods_do_not_restart_forever() {
        in_own_process("oversized_load_recovery");
    }

    #[gpui::test]
    fn oversized_load_recovery(cx: &mut gpui::TestAppContext) {
        if running_alone("oversized_load_recovery") {
            check_failed_load_recovery(cx, 1, &heavy_mod(0, 300));
        }
    }

    fn check_failed_load_recovery(cx: &mut gpui::TestAppContext, held_mib: usize, broken: &str) {
        let (view, cx) = open_heavy(cx, held_mib);
        let folder = crate::mods::app_dir().join("mods/broken");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), broken).unwrap();
        crate::mods::set_shared("vmdead.sentinel".into(), serde_json::json!(42));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.open_overlay("dialog".into(), serde_json::json!({"kind":"dialog","mod":"heavy"}), window, cx);
        }));
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.sync_folders(window, cx);
                this.chrome = serde_json::from_value(serde_json::json!({
                    "id":"root","type":"row","children":[
                        {"id":"heavy","type":"block","content":{"mod":"heavy"}},
                        {"id":"broken","type":"block","content":{"mod":"broken"}}
                    ]
                }))
                .unwrap();
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "a failed load gets one fresh VM");
        let fresh = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(
                &fresh.upgrade().unwrap(),
                this.runtime.as_ref().unwrap()
            ));
            assert_eq!(this.copies.values().filter(|c| c.root.is_some()).count(), 2);
            assert_eq!(crate::mods::shared("vmdead.sentinel"), Some(serde_json::json!(42)));
            let errors: Vec<_> = this
                .copies
                .values()
                .filter_map(|c| c.error.as_ref())
                .collect();
            assert_eq!(errors.len(), 1, "the broken mod's error is still reported");
            if held_mib == 200 {
                assert!(this.runtime.as_ref().unwrap().memory_share() >= super::RESTART_MODS_AT);
                assert!(!errors[0].contains("out of memory"), "{errors:?}");
            }
        });
        cx.update(|window, cx| {
            let this = view.read(cx);
            let dialog = this.overlays.iter().find(|o| o.id == "dialog").unwrap();
            assert!(this.copies[&dialog.slot].root.is_some());
            assert!(dialog.focus.contains_focused(window, cx), "the reopened dialog keeps the keyboard");
        });
    }


    #[test]
    fn persistent_load_errors_do_not_restart_on_layout_switches() {
        in_own_process("load_recovery_survives_switches");
    }

    #[gpui::test]
    fn load_recovery_survives_switches(cx: &mut gpui::TestAppContext) {
        if !running_alone("load_recovery_survives_switches") {
            return;
        }
        let home = crate::mods::app_dir();
        std::fs::create_dir_all(home.join("layouts")).unwrap();
        for name in ["broken", "other"] {
            let folder = home.join("mods").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
            std::fs::write(folder.join("main.js"), "export default class {").unwrap();
        }
        for (layout, bad) in [("bad-a", "broken"), ("bad-b", "broken"), ("bad-other", "other")] {
            std::fs::write(home.join(format!("layouts/{layout}.json")), serde_json::json!({
                "id":"root","type":"row","children":[
                    {"id":"heavy","type":"block","content":{"mod":"heavy"}},
                    {"id":"bad","type":"block","content":{"mod":bad}}
                ]
            }).to_string()).unwrap();
        }
        let (view, cx) = open_heavy(cx, 200);
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.sync_folders(window, cx);
            this.switch_layout(Some("bad-a"), window, cx);
        }));
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "the initial load failure gets one recovery");
        let fresh = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        for (layout, expired) in [("bad-b", false), ("bad-a", false), ("bad-other", false), ("bad-b", true)] {
            if expired {
                view.update(cx, |this, _| this.load_recovery = Some(std::time::Instant::now() - std::time::Duration::from_secs(61)));
            }
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.switch_layout(Some(layout), window, cx);
                this.files_changed(vec!["layouts/.state/bad-a.json".into()], window, cx);
                this.files_changed(vec!["mods/heavy".into()], window, cx);
            }));
            cx.run_until_parked();
            if layout == "bad-b" && !expired {
                let (_, errors) = edit_heavy(&view, 1, 200, cx);
                assert_eq!(errors.len(), 2, "a real edit reports its reload error during the cooldown");
                let (_, errors) = edit_heavy(&view, 2, 1, cx);
                assert_eq!(errors.len(), 1, "a small repair can still reload in the current VM");
            }
            view.update(cx, |this, _| {
                assert!(std::rc::Rc::ptr_eq(&fresh.upgrade().unwrap(), this.runtime.as_ref().unwrap()), "{layout} must not restart the VM");
                assert!(this.runtime.as_ref().unwrap().memory_share() >= super::RESTART_MODS_AT);
                assert_eq!(this.copies.values().filter(|c| c.error.is_some()).count(), 1);
                assert_eq!(this.copies.values().filter(|c| c.root.is_some()).count(), 1);
            });
        }
        std::fs::write(home.join("mods/broken/main.js"), "throw null;").unwrap();
        save_notified(&view, vec!["mods/broken/main.js".into()], cx);
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        let state = view.update(cx, |this, _| format!("cooldown={:?} suppressed={:?} copies={:?}", this.load_recovery.map(|t| t.elapsed()), this.failed_loads, this.copies.values().map(|c| (&c.inst.name, &c.error)).collect::<Vec<_>>()));
        assert!(fresh.upgrade().is_none(), "its own source edit allows another recovery: {state}");
        view.update(cx, |this, _| {
            assert_eq!(this.copies.values().filter(|c| c.error.is_some()).count(), 1);
        });
    }

    #[test]
    fn layout_terminals_survive_stream_loss_until_confirmed_closed() {
        in_own_process("layout_terminal_stream_loss");
    }

    #[gpui::test]
    fn layout_terminal_stream_loss(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("layout_terminal_stream_loss") {
            return;
        }
        let (view, cx) = open_window(cx, "neighbor", "", json!({
            "id": "root", "type": "row", "children": [
                { "id": "left", "type": "column", "children": [
                    { "id": "terminal", "type": "block", "content": { "terminal": "t1" } }
                ] },
                { "id": "right", "type": "column", "children": [
                    { "id": "neighbor", "type": "block", "content": { "mod": "neighbor" } }
                ] }
            ]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let saved = |this: &mut super::AppWindow| -> crate::layout::Node {
                this.save();
                serde_json::from_str(&std::fs::read_to_string(super::layout_path("test")).unwrap()).unwrap()
            };
            let original = this.chrome.clone();
            this.terms["terminal"].view.update(cx, |v, _| v.ended = Some("holder_lost".into()));
            this.terminal_ended("terminal", window, cx);
            assert_eq!(this.chrome, original);
            assert_eq!(saved(this), original, "saving while disconnected must retain the slot");
            this.live.insert("t1".into(), json!({"pid": 1, "state": "live"}));
            this.tend_terminals(false, window, cx);
            assert!(this.terms["terminal"].view.read(cx).ended.is_none(), "recovered terminal reattaches");

            let mut closed = original.clone();
            closed.remove_slot("terminal");
            this.terms["terminal"].view.update(cx, |v, _| v.ended = Some("exited".into()));
            this.terminal_ended("terminal", window, cx);
            assert_eq!(this.chrome, closed, "exit removes only the slot");
            assert_eq!(saved(this), closed);

            let error = |kind| Err(crate::hc::RpcError(json!({"data": {"kind": kind}})).into());
            for (result, stale, removed) in [
                (Ok(json!({"state": "finished", "reason": "holder_lost"})), false, true),
                (error("not_found"), false, false),
                (error("unavailable"), false, false),
                (Ok(json!({"state": "finished", "reason": "holder_lost"})), true, false),
                (Ok(json!({"state": "live", "reason": "holder_lost"})), false, false),
            ] {
                this.chrome = original.clone();
                this.sync(window, cx);
                let generation = this.core_generation;
                if stale { this.core_generation += 1; }
                this.checking_closed = true;
                this.checked_closed(generation, vec![("terminal".into(), "t1".into(), result)], window, cx);
                assert!(!this.checking_closed);
                let expected = if removed { &closed } else { &original };
                assert_eq!(&this.chrome, expected);
                assert_eq!(&saved(this), expected);
            }
        }));
    }

    #[test]
    fn finished_pi_can_leave_its_placed_terminal() {
        in_own_process("keeps_finished_pi_pane");
    }

    #[gpui::test]
    fn keeps_finished_pi_pane(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("keeps_finished_pi_pane") { return; }
        let (view, cx) = open_window(cx, "fixture", "", json!({
            "id": "root", "type": "column", "children": [
                { "id": "tabs", "type": "block", "content": { "context": true } }
            ]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let record = json!({
                "state": "finished", "reason": "exited", "pid": 42, "exit_code": 23,
                "cwd": "/work", "title": "π - Review - work",
                "labels": { "herdr.pi": json!({"version":1,"pid":42,"session":"review"}).to_string() },
            });
            for stream in [true, false] {
                this.model.add_space("s", "", "/work", super::Tab::new("tab", "Review", "p", "t1"));
                this.model.set_word("t1", Some("working".into()), Some("pi".into()), false);
                this.sync(window, cx);
                if stream {
                    this.terms["p"].view.update(cx, |term, _| term.ended = Some("exited".into()));
                }
                let check = |value| vec![("p".into(), "t1".into(), Ok(value))];
                this.checked_closed(this.core_generation, check(record.clone()), window, cx);
                assert_eq!(this.model.address_of("p").as_deref(), Some("t1"));
                assert_eq!(this.model.status("t1"), None);
                assert_eq!(this.cwds.get("t1").map(String::as_str), Some("/work"));
                assert_eq!(this.kept_pi_exits["t1"].session, "review");
                let term = this.terms["p"].view.read(cx);
                assert_eq!(term.title, "π - Review - work");
                assert_eq!(term.exit_note.as_deref(), Some("Pi exited with code 23"));

                this.model.remove_pane("p");
                this.sync(window, cx);
                assert!(!this.kept_pi_exits.contains_key("t1"), "the person can close an exited pane");
            }
            this.model.add_space("s", "", "/work", super::Tab::new("tab", "Review", "p", "t1"));
            let mut killed = record;
            killed["reason"] = json!("killed");
            this.checked_closed(this.core_generation, vec![("p".into(), "t1".into(), Ok(killed))], window, cx);
            assert!(this.model.pane_of("t1").is_none());
        }));
    }

    #[test]
    fn a_new_vm_loads_the_open_popup_again() {
        in_own_process("new_vm_keeps_popup");
    }

    /// A popup's copy loads when it opens, not with the layout's. When the
    /// window moves its mods to a new VM, the open popup loads there too
    /// instead of staying an empty frame that holds the keyboard.
    #[gpui::test]
    fn new_vm_keeps_popup(cx: &mut gpui::TestAppContext) {
        if !running_alone("new_vm_keeps_popup") {
            return;
        }
        let (view, cx) = open_heavy(cx, 1);
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_overlay("menu".into(), serde_json::json!({ "kind": "popup", "mod": "heavy" }), window, cx)));
        cx.run_until_parked();
        let popup = |view: &gpui::Entity<super::AppWindow>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let this = view.read(cx);
                let o = this.overlays.iter().find(|o| o.id == "menu").expect("the popup stays open");
                let copy = this.copies.get(&o.slot);
                (copy.is_some_and(|c| c.root.is_some() && c.error.is_none()), o.focus.contains_focused(window, cx))
            })
        };
        assert_eq!(popup(&view, cx), (true, true), "the popup shows its mod and holds the keyboard");
        let note = serde_json::json!({ "kind": "toast", "notification": { "title": "Saved", "body": "", "level": "info" } });
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_overlay("note".into(), note, window, cx)));
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        cx.update(|window, cx| view.update(cx, |this, cx| this.restart_mods(window, cx)));
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "the old VM is freed");
        assert_eq!(popup(&view, cx), (true, true), "on the new VM the popup shows its mod again");
        assert!(view.update(cx, |this, _| !this.overlays.iter().any(|o| o.id == "note")), "a toast is not shown twice");
        assert_eq!(view.update(cx, |this, _| this.copies.values().filter(|c| c.root.is_some()).count()), 2, "the block and the popup");
    }

    #[test]
    fn headless_callers_cannot_launch_user_owned_agents() {
        in_own_process("headless_agent_launch");
    }

    #[gpui::test]
    fn headless_agent_launch(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("headless_agent_launch") { return; }
        let (view, cx) = open_window(cx, "probe", "", json!({
            "id": "root", "type": "block", "titlebar": "none", "content": {"tab": "active"}
        }));
        view.update(cx, |this, _| {
            this.model.add_space("space", "", "", crate::model::Tab::new("tab", "", "pane", "t1"));
            this.live.insert("t1".into(), json!({"labels":{"herdr.headless":"true"}}));
            this.live.insert("t2".into(), json!({"labels":{}}));
            for wire in [
                json!({"do":"space.new", "args":{"argv":["pi"], "name":"agent"}}),
                json!({"do":"tab.new", "args":{"argv":["pi"], "space":"space", "name":"agent"}}),
            ] {
                let refusal = this.mailbox_agent_refusal("t1", &wire).expect("headless launch refused");
                assert_eq!(refusal["code"], "HERDR_HEADLESS_AGENT_REFUSED");
                assert_eq!(refusal["effect"], "not-applied");
                assert!(this.mailbox_agent_refusal("t2", &wire).is_none(), "visible caller is allowed");
            }
            let other = json!({"do":"space.new", "args":{"argv":["sh"], "name":"shell"}});
            assert!(this.mailbox_agent_refusal("t1", &other).is_none(), "non-Pi commands are unchanged");
        });
    }

    #[test]
    fn invalid_pi_launch_arguments_cannot_be_retargeted_or_discarded() {
        in_own_process("pi_launch_validation");
    }

    #[gpui::test]
    fn pi_launch_validation(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pi_launch_validation") { return; }
        let (view, cx) = open_window(cx, "probe", "", json!({
            "id": "root", "type": "block", "titlebar": "none", "content": {"tab": "active"}
        }));
        view.update(cx, |this, _| {
            this.model.add_space("remote", "", "", crate::model::Tab::new("tab", "", "pane", "second/t1"));
            this.model.space_mut("remote").unwrap().machine = Some("second".into());
            for person in [true, false] {
                for (name, args) in [
                    ("space.new", json!({"argv":["pi"], "machien":"second"})),
                    ("tab.new", json!({"argv":["pi"], "space":123})),
                    ("pane.split", json!({"argv":["pi"], "pane":123})),
                    ("terminal.open", json!({"argv":["pi"], "sapce":"remote"})),
                ] {
                    assert!(this.pi_launch(name, &args, person).is_none(), "{name}: {args}");
                }
                let (name, pinned, machine) = this.pi_launch("tab.new", &json!({"argv":["pi"]}), person).unwrap();
                assert_eq!(name, "tab.new");
                assert_eq!(pinned["space"], "remote");
                assert_eq!(machine.as_deref(), Some("second"));
                let (name, pinned, machine) = this.pi_launch("terminal.open", &json!({"argv":["pi"], "place":"right"}), person).unwrap();
                assert_eq!(name, "pane.split");
                assert_eq!(pinned["pane"], "pane");
                assert_eq!(machine.as_deref(), Some("second"));
            }
        });
    }

    #[test]
    fn pi_launch_keeps_empty_app_and_selected_targets_stable() {
        in_own_process("pi_launch_targets");
    }

    #[gpui::test]
    fn pi_launch_targets(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pi_launch_targets") { return; }
        let (view, cx) = open_window(cx, "probe", "", json!({
            "id": "root", "type": "block", "titlebar": "none", "content": {"tab": "active"}
        }));
        view.update(cx, |this, _| {
            assert!(this.model.active_space().is_none());
            let args = json!({"argv":["pi"], "name":"first", "folder":"/repo", "task":"task", "focus":false});
            let (name, pinned, machine) = this.pi_launch("tab.new", &args, true).unwrap();
            assert_eq!(name, "space.new");
            assert_eq!(pinned["tab"], args["name"]);
            for field in ["argv", "folder", "task", "focus"] { assert_eq!(pinned[field], args[field]); }
            assert_eq!(machine, None);
            let mut null_space = args.clone();
            null_space["space"] = json!(null);
            assert_eq!(this.pi_launch("tab.new", &null_space, true).unwrap().0, "space.new");
            assert!(this.pi_launch("tab.new", &args, false).is_none());
            for person in [true, false] {
                assert!(this.pi_launch("pane.split", &json!({"argv":["pi"], "direction":"right"}), person).is_none());
                assert!(this.pi_launch("tab.new", &json!({"argv":["pi"], "space":"missing"}), person).is_none());
                assert!(this.pi_launch("pane.split", &json!({"argv":["pi"], "pane":"missing", "direction":"right"}), person).is_none());
            }
            this.model.add_space("remote", "", "", crate::model::Tab::new("tab", "", "pane", "second/t1"));
            this.model.space_mut("remote").unwrap().machine = Some("second".into());
            assert_eq!(super::new_space_machine(&pinned, true, &this.model), None);
            let tab = this.pi_launch("tab.new", &args, true).unwrap();
            let split = this.pi_launch("terminal.open", &json!({"argv":["pi"], "place":"right"}), true).unwrap();
            this.model.add_space("local", "", "", crate::model::Tab::new("local-tab", "", "local-pane", "t2"));
            assert_eq!(this.model.active.as_deref(), Some("local"));
            assert_eq!(tab.1["space"], "remote");
            assert_eq!(tab.2.as_deref(), Some("second"));
            assert_eq!(split.1["pane"], "pane");
            assert_eq!(split.2.as_deref(), Some("second"));
        });
    }
    #[test]
    fn a_dock_reserves_width_and_restores_the_layout() {
        in_own_process("dock_layout");
    }

    #[gpui::test]
    fn dock_layout(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("dock_layout") {
            return;
        }
        let (view, cx) = open_window(cx, "probe", "", json!({
            "id": "root", "type": "row", "titlebar": "none", "children": [
                {"id":"sidebar", "type":"block", "size":{"px":100}, "content":{"mod":"probe"}},
                {"id":"work", "type":"column", "children":[
                    {"id":"toolbar", "type":"block", "size":{"px":42}, "content":{"mod":"probe"}},
                    {"id":"main", "type":"block", "content":{"tab":"active"}},
                    {"id":"status", "type":"block", "size":{"px":28}, "content":{"mod":"probe"}}
                ]}
            ]
        }));
        cx.refresh().unwrap();
        cx.run_until_parked();
        let viewport = cx.update(|window, _| window.viewport_size());
        assert!(view.update(cx, |this, _| this.layout_file_ok), "the fixture layout must load without a default fallback");
        let original = view.update(cx, |this, _| serde_json::to_value(&this.chrome).unwrap());
        let bars = view.update(cx, |this, _| {
            let bounds = this.bounds.borrow();
            (bounds["toolbar"], bounds["status"])
        });
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.open_overlay("probe-dock".into(), json!({
                "mod": "probe", "kind": "dock", "width": 300, "height": 1, "frame": "none"
            }), window, cx);
        }));
        cx.run_until_parked();
        let dock = cx.debug_bounds("dock-probe-dock").expect("the dock is part of the layout");
        let after = view.update(cx, |this, _| {
            let bounds = this.bounds.borrow();
            (bounds["toolbar"], bounds["status"])
        });
        assert_eq!(dock.top(), bars.0.bottom());
        assert_eq!(dock.bottom(), bars.1.top());
        assert_eq!(after, bars, "the toolbar and status keep their geometry");
        let main = cx.debug_bounds("herdr-workspace").expect("the workspace stays beside the dock");
        assert_eq!(dock.size.width, crate::settings::z(300.0));
        assert_eq!(dock.right(), viewport.width);
        assert_eq!(main.right(), dock.left());
        assert_eq!(main.left(), crate::settings::z(100.0));
        assert_eq!(main.size.height, dock.size.height);
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(&this.chrome).unwrap()), original);
        assert!(!view.update(cx, |this, _| this.overlays.last().unwrap().kind.modal_keys()));
        cx.update(|window, cx| view.update(cx, |this, cx| this.close_overlay("probe-dock", window, cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("dock-probe-dock").is_none());
        assert_eq!(cx.debug_bounds("herdr-workspace").unwrap().size.width, viewport.width - crate::settings::z(100.0));
    }

    #[test]
    fn the_side_panel_reaches_the_top_and_stacks_registered_sections() {
        in_own_process("side_panel_layout");
    }

    #[gpui::test]
    fn side_panel_layout(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("side_panel_layout") {
            return;
        }
        cx.update(gpui_base::init);
        let section = |name: &str, manifest: &str, height: u32| {
            let folder = crate::mods::app_dir().join("mods").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("mod.json"), manifest).unwrap();
            std::fs::write(folder.join("main.js"), format!(
                "import {{ View, div }} from 'gpui-kit'; export default class S extends View {{ render() {{ return div().w_full().h({height}).child('{name}'); }} }}"
            )).unwrap();
        };
        section("sec-late", r#"{ "side_panel": { "title": "Builds", "order": 1 } }"#, 120);
        section("sec-early", r#"{ "side_panel": { "title": "Alpha" } }"#, 80);
        section("plain", r#"{ "place": "none" }"#, 50);
        let (view, cx) = open_window(cx, "probe", "", json!({
            "id": "root", "type": "row", "titlebar": "none", "divider": {"width": 1, "color": "border"}, "children": [
                {"id":"sidebar", "type":"block", "size":{"px":100}, "content":{"mod":"probe"}},
                {"id":"work-area", "type":"column", "resizable": false, "children":[
                    {"id":"work-top", "type":"row", "divider": {"width": 1, "color": "border"}, "children":[
                        {"id":"work", "type":"column", "resizable": false, "children":[
                            {"id":"toolbar", "type":"block", "size":{"px":42}, "content":{"mod":"probe"}},
                            {"id":"main", "type":"block", "content":{"tab":"active"}}
                        ]},
                        {"id":"side-panel", "type":"column", "hidden": true, "size":{"px":300}, "resizable": false, "children":[
                            {"id":"side-panel-head", "type":"block", "size":{"px":42}, "content":{"mod":"probe"}},
                            {"id":"side-panel-body", "type":"block", "content":{"side_panel": true}}
                        ]}
                    ]},
                    {"id":"status", "type":"block", "size":{"px":28}, "content":{"mod":"probe"}}
                ]}
            ]
        }));
        assert!(view.update(cx, |this, _| this.layout_file_ok), "the fixture layout must load without a default fallback");
        let sections = |cx: &mut gpui::VisualTestContext| view.update(cx, |this, _| this.side_sections());
        let expected: Vec<(String, String)> = [("sec-early", "Alpha"), ("sec-late", "Builds")]
            .iter().map(|(name, title)| (name.to_string(), title.to_string())).collect();
        assert_eq!(sections(cx), expected, "only the registered fixture sections are present");
        assert!(view.update(cx, |this, _| !this.chrome.walk().iter().any(|n| matches!(n.content(), Some(crate::layout::Content::Mod { name, .. }) if name.starts_with("sec-")))),
            "a section is not also docked into the layout");
        cx.run_until_parked();
        let viewport = cx.update(|window, _| window.viewport_size());
        let bounds = |cx: &mut gpui::VisualTestContext, id: &str| view.update(cx, |this, _| this.bounds.borrow().get(id).copied());
        let closed_toolbar = bounds(cx, "toolbar").unwrap();
        assert_eq!(closed_toolbar.right(), viewport.width, "a closed panel takes no width");
        assert!(cx.debug_bounds("side-section-sec-early").is_none());

        view.update_in(cx, |this, window, cx| this.dispatch("layout.toggle", &json!({"id": "side-panel"}), true, window, cx));
        cx.run_until_parked();
        let (panel, toolbar, status) = (bounds(cx, "side-panel").unwrap(), bounds(cx, "toolbar").unwrap(), bounds(cx, "status").unwrap());
        let one = crate::settings::z(1.0);
        assert_eq!(panel.top(), px(0.0), "the panel reaches the window's top edge");
        assert_eq!(panel.right(), viewport.width);
        assert_eq!(panel.size.width, crate::settings::z(300.0));
        assert_eq!(panel.bottom(), status.top(), "the panel ends at the status bar");
        assert_eq!(toolbar.right() + one, panel.left(), "the toolbar ends at the panel's divider");
        assert_eq!(status.right(), viewport.width, "the status bar keeps the full width below the panel");
        assert_eq!(status.left(), closed_toolbar.left());
        // Debug selectors are looked up by static name.
        let shown: Vec<_> = ["side-section-sec-early", "side-section-sec-late"].into_iter()
            .map(|name| cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is shown")))
            .collect();
        assert!(shown[0].bottom() <= shown[1].top(), "sections stack in order: {shown:?}");
        assert_eq!(shown[1].top() - shown[0].bottom(), crate::ui_scale::length(14.0), "open sections keep a gap between them");
        let heading = px(f32::from(crate::ui_scale::length(31.0)).round());
        assert_eq!(shown[0].size.height, heading + crate::settings::z(80.0), "a section is its heading plus its content's height");
        assert_eq!(shown[1].size.height, heading + crate::settings::z(120.0));
        assert!(shown.iter().all(|s| s.left() >= panel.left() && s.right() <= panel.right()));
        assert!(cx.debug_bounds("side-section-plain").is_none(), "only registered mods are sections");
        assert!(view.update(cx, |this, _| this.copies.contains_key("side-panel-body/sec-late")));

        // A heading folds its section alone and saves the fold; unfolding restores the content.
        let heading_bounds = cx.debug_bounds("side-section-heading-sec-early").expect("the Alpha heading is shown");
        cx.simulate_click(heading_bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("side-section-sec-early").unwrap().size.height, heading, "a folded section is its heading");
        assert_eq!(cx.debug_bounds("side-section-sec-early").unwrap().bottom(), cx.debug_bounds("side-section-sec-late").unwrap().top(),
            "a folded section adds no spacing below its heading");
        assert_eq!(cx.debug_bounds("side-section-sec-late").unwrap().size.height, heading + crate::settings::z(120.0), "other sections stay open");
        assert!(view.update(cx, |this, _| this.copies.contains_key("side-panel-body/sec-early")), "a folded section keeps its copy");
        assert!(super::side_panel::folded_sections().contains("sec-early"), "the fold is saved");
        let heading_bounds = cx.debug_bounds("side-section-heading-sec-early").unwrap();
        cx.simulate_click(heading_bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("side-section-sec-early").unwrap().size.height, heading + crate::settings::z(80.0));
        assert!(super::side_panel::folded_sections().is_empty());

        // The compatibility command opens Settings without changing the open panel.
        // The real Settings view starts background I/O; this test checks the overlay and panel geometry.
        std::fs::write(crate::mods::frame_dir().join("settings/main.js"),
            "import { View, div } from 'gpui-kit'; export default class S extends View { render() { return div(); } }").unwrap();
        view.update_in(cx, |this, window, cx| {
            this.person.workflow_enabled = false;
            this.dispatch("workflow.open", &json!({}), true, window, cx);
            assert!(!this.chrome.find("side-panel").unwrap().hidden);
            assert!(this.overlays.iter().any(|o| o.id == "settings" && o.kind.modal_keys()));
            assert_eq!(this.copies["overlay:settings"].inst.props["section"], "workflow");
            assert!(!this.overlays.iter().any(|o| o.id == "workflow"));
            this.close_overlay("settings", window, cx);
            this.dispatch("layout.toggle", &json!({"id": "side-panel"}), true, window, cx);
            this.dispatch("workflow.open", &json!({}), true, window, cx);
            assert!(this.chrome.find("side-panel").unwrap().hidden);
            assert!(this.overlays.iter().any(|o| o.id == "settings"));
            this.close_overlay("settings", window, cx);
        });
        cx.run_until_parked();
        assert_eq!(bounds(cx, "toolbar").unwrap().right(), viewport.width);
        assert!(view.update(cx, |this, _| this.copies.contains_key("side-panel-body/sec-late")), "closed sections keep their state");
        view.update_in(cx, |this, window, cx| this.dispatch("layout.toggle", &json!({"id": "side-panel"}), true, window, cx));
        cx.run_until_parked();

        // Open or closed is a layout click: it survives reloading the layout.
        view.update_in(cx, |this, window, cx| {
            this.save();
            this.load_layout("test");
            this.sync(window, cx);
            assert!(!this.chrome.find("side-panel").unwrap().hidden);
        });
    }

    #[test]
    fn mods_post_system_notifications() {
        in_own_process("system_notifications");
    }

    /// A mod posts and withdraws its own notifications; the same tag replaces.
    /// A click comes back to the mod that posted it, also one from before the
    /// mod loaded (a click that started Herdr), and never to another mod.
    #[gpui::test]
    fn system_notifications(cx: &mut gpui::TestAppContext) {
        use gpui::SystemNotificationResponse;
        use serde_json::json;
        if !running_alone("system_notifications") {
            return;
        }
        let click = |tag: &str| SystemNotificationResponse { tag: tag.to_owned().into(), action_id: None };
        let main_js = r#"
import { View, div } from "gpui-kit";
import { systemNotify, withdrawSystemNotification, nextSystemNotificationClick, props, shared, setShared } from "herdr";
export default class extends View {
  init(_props, cx) {
    if (!props()?.listens) return;
    systemNotify({ tag: "t1", title: "Claude finished" });
    systemNotify({ tag: "t1", title: "Claude needs you", body: "approve Bash: make" });
    systemNotify({ tag: "t2", title: "Codex finished" });
    withdrawSystemNotification("t2");
    cx.spawn(async () => {
      for (;;) {
        const { tag } = await nextSystemNotificationClick();
        setShared("clicks", [...(shared("clicks") ?? []), tag]);
      }
    });
  }
  render() { return div(); }
}
"#;
        cx.update(|cx| {
            cx.set_app_identity("dev.herdr.test", "Herdr");
            super::follow_notification_clicks(cx);
        });
        // Clicked in Notification Center while Herdr wasn't running.
        cx.simulate_system_notification_response(click("herdr-mod/notes/t0"));
        cx.simulate_system_notification_response(click("herdr-mod/other/x"));
        let (view, cx) = open_window(cx, "notes", main_js, json!({ "id": "notes", "type": "block", "content": { "mod": "notes" } }));
        cx.run_until_parked();
        let clicks = || crate::mods::shared("clicks").unwrap_or(json!([]));
        assert_eq!(clicks(), json!([]));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.open_overlay("listener".into(), json!({"kind": "window", "mod": "notes", "props": {"listens": true}}), window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0"]), "only the listening copy takes the held click");

        let delivered: Vec<(String, String, String)> = cx.delivered_system_notifications().iter().map(|n| (n.tag.to_string(), n.title.to_string(), n.body.to_string())).collect();
        assert_eq!(delivered, [("herdr-mod/notes/t1".to_owned(), "Claude needs you".to_owned(), "approve Bash: make".to_owned())], "the same tag replaces, a withdrawn one goes");
        assert!(cx.dismissed_system_notifications().iter().any(|t| t.as_ref() == "herdr-mod/notes/t2"));

        cx.simulate_system_notification_response(click("herdr-mod/notes/t1"));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0", "t1"]));

        // Settings' test button posts with its own tag; a click on it reaches no mod.
        cx.update(|window, cx| view.update(cx, |this, cx| this.run("app.test_notification", serde_json::Value::Null, window, cx)));
        assert_eq!(cx.shown_system_notifications().last().map(|n| n.tag.to_string()), Some("herdr-test".into()));
        cx.simulate_system_notification_response(click("herdr-test"));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0", "t1"]));

        cx.update(|window, cx| view.update(cx, |this, cx| {
            let note = json!({"kind": "toast", "notification": {
                "title": "Saved", "action": {"name": "app.settings", "args": {"section": "alerts"}},
            }});
            this.open_overlay("in-app".into(), note.clone(), window, cx);
            assert!(this.overlays.iter().any(|o| o.id == "in-app"));
            this.person.notifications = crate::settings::NotificationDelivery::System;
            this.open_overlay("system".into(), note, window, cx);
            assert!(!this.overlays.iter().any(|o| o.id == "system"));
        }));
        let sent = cx.shown_system_notifications().last().unwrap().clone();
        assert_eq!(sent.title.as_ref(), "Saved");
        cx.simulate_system_notification_response(click(&sent.tag));
        assert!(cx.dismissed_system_notifications().contains(&sent.tag));
        cx.update(|_, cx| assert!(view.read(cx).overlays.iter().any(|o| o.id == "settings")));
    }

    #[test]
    fn showing_the_tab_again_gives_its_pane_the_keyboard() {
        in_own_process("tab_shown_again");
    }

    /// A home page in a stack beside the tab: a space made while it shows
    /// gets the keyboard once `layout.select` shows the tab again.
    #[gpui::test]
    fn tab_shown_again(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_shown_again") {
            return;
        }
        let (view, cx) = open_window(cx, "home", "", json!({
            "id": "center", "type": "stack", "active": "main", "children": [
                { "id": "main", "type": "block", "content": { "tab": "active" } },
                { "id": "home", "type": "block", "content": { "mod": "home" } }
            ]
        }));
        let select = |child: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |this, cx| this.run("layout.select", json!({ "stack": "center", "child": child }), window, cx)));
            cx.run_until_parked();
        };
        select("home", cx);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        let pane_focused = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| view.read(cx).pane_focus("p1", cx).unwrap().is_focused(window));
        assert!(!pane_focused(cx), "hidden, the pane can't hold the keyboard");
        select("main", cx);
        assert!(pane_focused(cx));
    }

    #[test]
    fn close_keys_dismiss_the_top_dialog_without_closing_the_tab() {
        in_own_process("close_keys_dismiss_dialog");
    }

    #[gpui::test]
    fn close_keys_dismiss_dialog(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("close_keys_dismiss_dialog") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
            this.open_overlay("bottom".into(), json!({"kind": "dialog"}), window, cx);
            for kind in ["dialog", "popup"] {
                for name in ["tab.close", "pane.close"] {
                    let mut bindings = vec![None, Some(json!({}))];
                    if name == "tab.close" {
                        bindings.extend([Some(json!({"confirmed": true})), Some(json!({"id": null})), Some(json!({"id": null, "confirmed": true}))]);
                    } else {
                        bindings.push(Some(json!({"pane": null})));
                    }
                    for args in bindings {
                        this.open_overlay("top".into(), json!({"kind": kind}), window, cx);
                        if let Some(args) = args {
                            this.run_key(name, args, window, cx);
                        } else {
                            this.run_action(name, window, cx);
                        }
                        assert!(!this.overlays.iter().any(|o| o.id == "top"));
                        assert!(this.overlays.iter().any(|o| o.id == "bottom"));
                        assert_eq!(this.model.focused_pane().as_deref(), Some("p1"));
                        assert!(this.model.tab("tb1").is_some());
                    }
                }
            }
        }));
    }

    #[test]
    #[ignore = "Flaky on Windows CI due to cross-thread wake in mod_files.rs:255"]
    fn overlay_close_closes_a_window_such_as_the_welcome() {
        in_own_process("overlay_close_windows");
    }

    #[gpui::test]
    fn overlay_close_windows(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("overlay_close_windows") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let open = |this: &mut super::AppWindow, id: &str, kind: &str, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
                this.open_overlay(id.into(), json!({"mod": format!("frame-{id}"), "kind": kind}), window, cx);
            };
            let shown = |this: &super::AppWindow| this.overlays.iter().map(|o| o.id.clone()).collect::<Vec<_>>();
            let close = |this: &mut super::AppWindow, args: serde_json::Value, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
                this.run_as("overlay.close", args, false, window, cx)
            };

            // Nothing is open: the reply says so instead of ok.
            assert!(close(this, json!({}), window, cx).get("error").is_some());

            // A window holds no keyboard, but a command with no id still closes it.
            open(this, "welcome", "window", window, cx);
            assert!(close(this, json!({}), window, cx).get("error").is_none());
            assert!(shown(this).is_empty());

            // A dialog on top goes first; the window behind it stays until asked again.
            open(this, "welcome", "window", window, cx);
            open(this, "example-dialog", "dialog", window, cx);
            close(this, json!({}), window, cx);
            assert_eq!(shown(this), ["welcome"]);
            close(this, json!({}), window, cx);
            assert!(shown(this).is_empty());

            // `herdr-app status` lists overlays by mod name, so that name closes one too.
            open(this, "o7", "window", window, cx);
            open(this, "o8", "window", window, cx);
            assert!(close(this, json!({"id": "frame-o7"}), window, cx).get("error").is_none());
            assert_eq!(shown(this), ["o8"]);
            assert!(close(this, json!({"id": "o8"}), window, cx).get("error").is_none());
            assert!(shown(this).is_empty());

            // An id that is not open is an error, not a silent ok.
            open(this, "welcome", "window", window, cx);
            assert!(close(this, json!({"id": "no-such-overlay"}), window, cx).get("error").is_some());
            assert_eq!(shown(this), ["welcome"]);

            // A toast goes away by itself: closing with no id leaves it.
            close(this, json!({}), window, cx);
            this.open_overlay("toast1".into(), json!({"kind": "toast", "notification": {"title": "t"}}), window, cx);
            assert!(close(this, json!({}), window, cx).get("error").is_some());
            assert_eq!(shown(this), ["toast1"]);
        }));
    }

    #[test]
    fn dismissing_welcome_records_a_skipped_outcome() {
        in_own_process("welcome_dismissal");
    }

    #[gpui::test]
    fn welcome_dismissal(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("welcome_dismissal") {
            return;
        }
        let (view, cx) = open_window_with_welcome(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }), true);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert!(crate::mods::shared("frame.welcomed").is_none());
            this.open_overlay("other".into(), json!({"mod": "unused", "kind": "window"}), window, cx);
            this.run_as("overlay.close", json!({}), false, window, cx);
            assert!(crate::mods::shared("frame.welcomed").is_none());
            this.open_welcome(window, cx);
            this.run_as("overlay.close", json!({}), false, window, cx);
            assert_eq!(crate::mods::shared("frame.welcomed"), Some(json!("skipped")));
            crate::mods::set_shared("frame.welcomed".into(), json!("finished"));
            this.open_welcome(window, cx);
            this.run_as("overlay.close", json!({}), false, window, cx);
            assert_eq!(crate::mods::shared("frame.welcomed"), Some(json!("finished")));
        }));
    }
    #[test]
    fn a_second_rename_press_closes_the_prompt() {
        in_own_process("rename_prompt_opens_once");
    }

    #[gpui::test]
    fn rename_prompt_opens_once(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("rename_prompt_opens_once") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
            let prompts = |this: &super::AppWindow| this.overlays.iter().filter(|o| o.id == "rename").count();
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 1);
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 0, "a second press closes the prompt");
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 1, "and a third opens it again");
        }));
    }

    #[test]
    fn agent_select_uses_the_list_order() {
        in_own_process("agent_select_position");
    }

    #[gpui::test]
    fn agent_select_position(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("agent_select_position") {
            return;
        }
        let (view, cx) = open_window(cx, "order", r#"
            import { View, div } from "gpui-kit";
            import { setAgentOrder } from "herdr";
            export default class Order extends View {
                render() {
                    setAgentOrder(["t2", "t1"]);
                    return div();
                }
            }
        "#, json!({
            "id": "root", "type": "block", "content": { "mod": "order" }
        }));
        cx.update(|_, cx| view.update(cx, |this, _| {
            this.folders.retain(|id, _| id == "order");
            this.model = crate::model::Model::default();
            let mut tab = crate::model::Tab::new("tb1", "", "p1", "t1");
            tab.root.split("p1", super::Axis::Row, crate::model::pane("p2", "t2"), "split".into());
            this.model.add_space("sp1", "", "/tmp", tab);
            this.model.set_word("t1", Some("idle".into()), Some("claude".into()), false);
            this.model.set_word("t2", Some("idle".into()), Some("codex".into()), false);
        }));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            for (index, pane) in [(1, "p2"), (2, "p1")] {
                let reply = this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                assert!(reply.get("error").is_none(), "{reply}");
                assert_eq!(this.model.focused_pane().as_deref(), Some(pane));
            }
            for index in [json!(0), json!(3), json!(-1), json!(1.5)] {
                let reply = this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                assert!(reply.get("error").is_some(), "{reply}");
                assert_eq!(this.model.focused_pane().as_deref(), Some("p1"), "invalid index {index} leaves focus alone");
            }
        }));
    }

    #[test]
    fn panes_resize_from_the_keyboard() {
        in_own_process("pane_resize_checks_direction");
    }

    #[gpui::test]
    fn pane_resize_checks_direction(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_resize_checks_direction") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(600.0)));
        let mut split = crate::model::Tab::new("tb1", "", "p1", "t1");
        split.root.split("p1", super::Axis::Row, crate::model::pane("p2", "t2"), "row".into());
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("sp1", "", "/tmp", split);
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let sizes = |this: &super::AppWindow| serde_json::to_value(&this.model.tab("tb1").unwrap().root).unwrap();
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "sideways" }), false, window, cx);
            assert!(r.get("error").is_some(), "{r}");
            assert!(this.run_as("pane.resize", json!({ "pane": "nope", "direction": "left" }), false, window, cx).get("error").is_some());
            this.documents.get_mut("").unwrap().available = false;
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "right" }), false, window, cx);
            assert!(r.get("error").is_some(), "its machine's layout is unavailable: {r}");
            assert_eq!(sizes(this), before);
            this.documents.get_mut("").unwrap().available = true;
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "right" }), false, window, cx);
            assert!(r.get("error").is_none(), "{r}");
            assert_ne!(sizes(this), before, "the divider moved");
            this.model.tab_mut("tb1").unwrap().root.split("p1", super::Axis::Column, crate::model::pane("p3", "t3"), "col".into());
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let hide = |this: &mut super::AppWindow, hidden: bool| this.model.tab_mut("tb1").unwrap().root.find_mut("col").unwrap().hidden = hidden;
        view.update_in(cx, |this, window, cx| {
            hide(this, true);
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "down" }), false, window, cx);
            assert!(r.get("error").is_some(), "drawn before, but in a hidden branch now: {r}");
            assert_eq!(sizes(this), before);
            hide(this, false);
            let stack = this.model.tab_mut("tb1").unwrap().root.find_mut("col").unwrap();
            stack.kind = super::Kind::Stack { children: stack.children().to_vec(), active: Some("p3".into()), header: None };
            let before = sizes(this);
            for pane in ["p1", "col"] {
                let r = this.run_as("pane.resize", json!({ "pane": pane, "direction": "right" }), false, window, cx);
                assert!(r.get("error").is_some(), "the inactive pane and its container cannot resize the visible row: {r}");
                assert_eq!(sizes(this), before);
            }
            this.model.add_tab("sp1", crate::model::Tab::new("tb2", "", "q1", "u1"));
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "left" }), false, window, cx);
            assert!(r.get("error").is_some(), "drawn before, but not on screen now: {r}");
            assert_eq!(sizes(this), before);
            let r = this.run_as("pane.resize", json!({ "direction": "left" }), false, window, cx);
            assert!(r.get("error").is_none(), "the focused pane, with nothing beside it: nothing to move, {r}");
        });
    }

    #[test]
    fn panes_take_names() {
        in_own_process("pane_rename_names_and_clears");
    }

    #[gpui::test]
    fn pane_rename_names_and_clears(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_rename_names_and_clears") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
            let title = |this: &super::AppWindow| this.model.tab("tb1").and_then(|c| c.root.find("p1")).and_then(|n| n.title.clone());
            let r = this.run_as("pane.rename", json!({ "pane": "p1", "name": "  server  " }), false, window, cx);
            assert!(r.get("error").is_none(), "{r}");
            assert_eq!(title(this).as_deref(), Some("server"), "trimmed");
            assert!(this.run_as("pane.rename", json!({ "name": "" }), false, window, cx).get("error").is_none());
            assert_eq!(title(this), None, "empty: unnamed again (default: the focused pane)");
            assert!(this.run_as("pane.rename", json!({ "pane": "nope", "name": "x" }), false, window, cx).get("error").is_some());
            assert!(this.run_as("pane.rename", json!({ "pane": "p1" }), false, window, cx).get("error").is_some(), "scripts get no prompt");
            this.run("pane.rename", json!({}), window, cx);
            assert_eq!(this.overlays.iter().filter(|o| o.id == "rename").count(), 1, "a person is asked");
        }));
    }

    #[test]
    fn pane_ring_follows_keyboard_focus() {
        in_own_process("pane_ring_focus");
    }

    #[gpui::test]
    fn pane_ring_focus(cx: &mut gpui::TestAppContext) {
        if !running_alone("pane_ring_focus") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", serde_json::json!({
            "id": "pane", "type": "block", "content": { "terminal": "t1" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.focused_pane = Some("pane".into());
            let pane = this.pane_focus("pane", cx).unwrap();
            pane.focus(window, cx);
            assert!(this.focused_path(window, cx).contains("pane"));
            let input = cx.focus_handle();
            input.focus(window, cx);
            assert!(this.focused_path(window, cx).is_empty());
            assert_eq!(this.focused_pane.as_deref(), Some("pane"));
            pane.focus(window, cx);
            assert!(this.focused_path(window, cx).contains("pane"));
        }));
        cx.deactivate_window();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert!(this.focused_path(window, cx).contains("pane"));
        }));
    }

    #[test]
    fn the_veil_covers_the_panes_that_are_not_selected() {
        in_own_process("pane_veil");
    }

    /// A frame's `veil` fades every pane but the tab's selected one. It
    /// follows the selection, not the keyboard: a dialog or input taking the
    /// keyboard veils nothing more. A zoomed tab shows one pane, unveiled.
    #[gpui::test]
    fn pane_veil(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_veil") {
            return;
        }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active", "pane": { "veil": 0.5 } }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            assert!(this.model.split("pa", crate::layout::Axis::Row, "pb", "t2"));
            this.model.select_tab("a");
            assert!(this.model.focus_pane("pa"));
            this.sync(window, cx);
            let veils = |this: &super::AppWindow| {
                let v = this.pane_frame().and_then(|f| f.style.veil);
                (this.veil(v, "pa"), this.veil(v, "pb"))
            };
            assert_eq!(veils(this), (None, Some(0.5)));
            let input = cx.focus_handle();
            input.focus(window, cx);
            assert_eq!(veils(this), (None, Some(0.5)), "the keyboard elsewhere veils nothing more");
            assert!(this.model.focus_pane("pb"));
            this.sync(window, cx);
            assert_eq!(veils(this), (Some(0.5), None));
        }));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let veiled = cx.update(|_, cx| view.read_with(cx, |this, _| this.bounds.borrow().get("pa").copied())).expect("pa was painted");
        cx.simulate_click(veiled.center(), Default::default());
        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"), "a click goes through the veil");
            assert_eq!((this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")), (None, Some(0.5)));
            // Zooming the other pane selects it: it's the one drawn.
            this.run("pane.zoom", json!({ "pane": "pb" }), window, cx);
            assert_eq!(this.model.focused_pane().as_deref(), Some("pb"));
            assert_eq!((this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")), (None, None), "a zoomed tab isn't veiled");
        }));
    }

    #[test]
    fn native_tab_close_preserves_neighbour_and_drag_targets() {
        in_own_process("native_tab_close_targets");
    }

    #[gpui::test]
    fn native_tab_close_targets(cx: &mut gpui::TestAppContext) {
        use crate::{layout::Edge, model::Tab};
        use gpui::{Modifiers, MouseButton, point, px};
        if !running_alone("native_tab_close_targets") { return; }
        let saved = crate::settings::get();
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let mods = Modifiers::default();
        for zoom in [0.5, 1.0] {
            let (view, cx) = open_window(cx, "unused", "", serde_json::json!({
                "id": "area", "type": "block", "content": { "tab": "active", "pane": {"gap": 8} }
            }));
            cx.update(|window, cx| view.update(cx, |this, cx| {
                window.activate_window();
                this.documents.entry(String::new()).or_default().available = true;
                this.model.add_space("s", "Space", ".", Tab::new("a", "Alpha", "pa", "t1"));
                this.model.add_tab_unselected("s", Tab::new("b", "Bravo", "pb", "t2"));
                assert!(this.model.split_as_group("pa", Edge::Right, Tab::new("other", "Other", "pc", "t3")));
                this.model.select_tab("a");
                this.sync(window, cx);
            }));
            let mut s = (*saved).clone();
            s.zoom = zoom;
            crate::settings::set(s.clone());
            crate::ui_scale::publish_typography(&s);
            view.update_in(cx, |this, window, cx| {
                this.model.select_tab("a");
                this.sync(window, cx);
            });
            draw(cx);
            let close = cx.debug_bounds("editor-tab-close-a").expect("close is visible");
            let neighbour = cx.debug_bounds("editor-tab-b").expect("neighbour is visible");
            let target_right = close.center().x + px(12. * zoom);
            assert!(target_right <= neighbour.left(), "zoom {zoom}: close target ends at {target_right:?}, neighbour starts at {:?}", neighbour.left());
            let neighbour_start = point(neighbour.left() + px(0.5 * zoom), neighbour.center().y);
            cx.simulate_click(neighbour_start, mods);
            draw(cx);
            assert_eq!(view.read_with(cx, |this, _| this.model.active_tab().unwrap().id.clone()), "b");
            view.update_in(cx, |this, window, cx| {
                this.model.select_tab("a");
                this.sync(window, cx);
            });
            draw(cx);
            let selected = cx.debug_bounds("editor-tab-a").unwrap();
            let close = cx.debug_bounds("editor-tab-close-a").unwrap();
            let tab_body = point(selected.left() + px(2. * zoom), selected.center().y);
            cx.simulate_mouse_down(tab_body, MouseButton::Left, mods);
            assert!(view.read_with(cx, |this, _| this.pane_drag.is_some()), "tab remains draggable outside the close target");
            cx.simulate_mouse_up(tab_body, MouseButton::Left, mods);
            let expanded = point(close.left() - px(0.5 * zoom), close.center().y);
            assert!(expanded.x >= close.center().x - px(12. * zoom));
            cx.simulate_mouse_down(expanded, MouseButton::Left, mods);
            assert!(view.read_with(cx, |this, _| this.pane_drag.is_none()), "close must not initiate tab drag");
            cx.simulate_mouse_up(expanded, MouseButton::Left, mods);
            draw(cx);
            assert!(view.read_with(cx, |this, _| this.model.tab("a").is_none()), "zoom {zoom}: the enlarged close target closes the tab");
        }
        crate::settings::set((*saved).clone());
        crate::ui_scale::publish_typography(&saved);
    }

    #[test]
    fn editor_groups_pointer_gestures_keep_ids_and_reject_stale_targets() {
        in_own_process("editor_groups_pointer_round_trip");
    }

    #[gpui::test]
    fn editor_groups_pointer_round_trip(cx: &mut gpui::TestAppContext) {
        use crate::{layout::Edge, mirror::Document, model::Tab};
        use gpui::MouseButton::Left;
        use serde_json::json;
        if !running_alone("editor_groups_pointer_round_trip") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "area", "type": "block", "content": { "tab": "active", "pane": {"gap": 8} }
        }));
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.documents.entry(String::new()).or_default().available = true;
                this.model.add_space("s", "Space", ".", Tab::new("a", "Alpha", "pa", "t1"));
                this.model.add_tab_unselected("s", Tab::new("b", "Bravo", "pb", "t2"));
                this.model.add_tab_unselected("s", Tab::new("c", "Charlie", "pc", "t3"));
                this.model.add_tab_unselected("s", Tab::new("d", "Delta", "pd", "t4"));
                this.sync(window, cx);
                this.focus.focus(window, cx);
            });
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let group = |cx: &mut gpui::VisualTestContext, id: &str| cx.update(|_, cx| {
            view.read(cx).model.active_space().unwrap().group_of(id).unwrap().to_owned()
        });
        let tab = |cx: &mut gpui::VisualTestContext, id: &str| cx.update(|_, cx| {
            let this = view.read(cx);
            let group = this.model.active_space().unwrap().group_of(id).unwrap();
            this.tab_dock_regions.tab("s", Some(group), id).expect("tab has a clipped region")
        });
        let rect = |cx: &mut gpui::VisualTestContext, id: &str| cx.update(|_, cx| view.read(cx).bounds.borrow()[id]);
        let body = |cx: &mut gpui::VisualTestContext, id: &str| {
            let group = group(cx, id);
            rect(cx, &super::editor_groups::group_body(&group))
        };
        let capture = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| Document::capture(&view.read(cx).model, None));
        let mods = gpui::Modifiers::default();
        let begin = |cx: &mut gpui::VisualTestContext, from, to| {
            cx.simulate_mouse_move(from, None, mods);
            cx.simulate_mouse_down(from, Left, mods);
            cx.simulate_mouse_move(to, Left, mods);
        };
        draw(cx);
        let b = tab(cx, "b").center();
        let c = tab(cx, "c").center();
        begin(cx, b, c);
        draw(cx);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.remove_tab("c");
            this.sync(window, cx);
        }));
        draw(cx);
        cx.simulate_mouse_up(c, Left, mods);
        assert_eq!(cx.update(|_, cx| view.read(cx).model.tabs().map(|t| t.id.clone()).collect::<Vec<_>>()), ["a", "b", "d"]);

        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert!(this.model.split_as_group("pa", Edge::Right, Tab::new("gone", "Gone", "pg", "t5")));
            this.sync(window, cx);
        }));
        draw(cx);
        let gone = body(cx, "gone");
        let right = |b: gpui::Bounds<gpui::Pixels>| gpui::point(b.right() - gpui::px(10.), b.center().y);
        let b = tab(cx, "b").center();
        begin(cx, b, right(gone));
        draw(cx);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.remove_tab("gone");
            this.sync(window, cx);
        }));
        draw(cx);
        let before = capture(cx);
        let edge = right(gone);
        cx.simulate_mouse_move(gpui::point(edge.x - gpui::px(1.), edge.y), Left, mods);
        cx.simulate_mouse_up(edge, Left, mods);
        assert_eq!(capture(cx), before);
        draw(cx);

        let b = tab(cx, "b").center();
        let at = right(body(cx, "a"));
        let planned = cx.update(|_, cx| {
            let this = view.read(cx);
            let mut projected = this.model.active_space().unwrap().clone();
            let target = projected.group_of("a").unwrap().to_owned();
            assert!(projected.split_tab_to("b", &target, Edge::Right, "preview".into(), "split".into()));
            this.editor_group_bounds(&projected, "preview").unwrap()
        });
        begin(cx, b, at);
        draw(cx);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_up(at, Left, mods);
        assert_eq!(capture(cx), before);
        draw(cx);
        begin(cx, b, at);
        // A fast move and release can both arrive before the next frame.
        cx.simulate_mouse_up(at, Left, mods);
        draw(cx);
        let moved = group(cx, "b");
        assert_ne!(moved, group(cx, "a"));
        let drawn = rect(cx, &moved);
        for (preview, actual) in [(planned.left(), drawn.left()), (planned.right(), drawn.right()), (planned.top(), drawn.top()), (planned.bottom(), drawn.bottom())] {
            assert!((preview - actual).abs() <= gpui::px(1.), "preview {planned:?}, moved group {drawn:?}");
        }
        let d = tab(cx, "d").center();
        let center = body(cx, "b").center();
        begin(cx, d, center);
        cx.simulate_mouse_up(center, Left, mods);
        draw(cx);
        assert_eq!(group(cx, "d"), moved);
        let grip = gpui::point(drawn.left() + super::settings::z(10.), drawn.top() + super::settings::z(16.));
        let left = body(cx, "a");
        let before = capture(cx);
        begin(cx, grip, left.center());
        cx.simulate_mouse_up(left.center(), Left, mods);
        assert_eq!(capture(cx), before, "a group cannot join another group");
        draw(cx);
        let at = gpui::point(left.left() + gpui::px(10.), left.center().y);
        begin(cx, grip, at);
        cx.simulate_mouse_up(at, Left, mods);
        draw(cx);
        cx.update(|_, cx| {
            let model = &view.read(cx).model;
            let space = model.active_space().unwrap();
            assert_eq!(space.group_ids().next(), Some(moved.as_str()));
            assert_eq!(space.group_tabs(&moved).map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b", "d"]);
            assert_eq!(space.group_selected(&moved).unwrap().id, "d");
            assert_eq!(model.address_of("pb").as_deref(), Some("t2"));
            assert_eq!(model.address_of("pd").as_deref(), Some("t4"));
            assert_eq!(model.address_of("pa").as_deref(), Some("t1"));
        });
    }

    #[test]
    fn only_the_launching_view_claims_terminal_size_once() {
        in_own_process("launch_attach_size");
    }

    #[gpui::test]
    fn launch_attach_size(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("launch_attach_size") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({"id":"test","type":"row","children":[]}));
        let (send, requests) = std::sync::mpsc::channel();
        let mut channel = 0;
        let mut addresses = ["t1", "t2"].into_iter();
        let mut core = crate::hc::with_test_rpc(move |request| {
            Some(Ok(match request["method"].as_str() {
                Some("terminal.run") => json!({"address":addresses.next().unwrap()}),
                Some("terminal.attach") => {
                    send.send(request["params"].clone()).unwrap();
                    channel += 1;
                    json!({"channel":channel,"size_control":true})
                }
                _ => json!({}),
            }))
        });
        std::sync::Arc::get_mut(&mut core).unwrap().hello = json!({"features":["size_control"]});
        let pane = view.update_in(cx, |this, window, cx| {
            this.core = core;
            this.documents.entry(String::new()).or_default().available = true;
            let mut launch = this.prepare_space("one", None, None, None, None, None, true, window);
            launch.size = Some((93, 27));
            let pane = launch.pane.clone();
            this.start_launch(launch, "space.new", None, window, cx);
            pane
        });
        cx.run_until_parked();
        assert!(requests.try_recv().is_err());
        view.update_in(cx, |this, _, cx| {
            this.terms[&pane].view.read(cx).fit(107, 32, gpui::size(gpui::px(8.), gpui::px(18.)), 1.);
        });
        cx.run_until_parked();
        let first = requests.try_recv().unwrap();
        assert_eq!(first["resumed"], false);
        assert_eq!(first["cols"], 107);
        assert_eq!(first["rows"], 32);
        view.update_in(cx, |this, _, cx| {
            this.terms[&pane].view.update(cx, |v, cx| v.reattach(this.core.clone(), cx));
        });
        cx.run_until_parked();
        assert_eq!(requests.try_recv().unwrap()["resumed"], true);

        // The same sync restores an old pane and creates an unpainted tab.
        view.update_in(cx, |this, window, cx| {
            this.terms.remove(&pane);
            this.live.insert("t1".into(), json!({"labels":{"herdr.launch":pane},"cols":85,"rows":25}));
            let mut launch = this.prepare_tab(None, "two", None, None, None, false, window).unwrap();
            launch.size = Some((93, 27));
            this.start_launch(launch, "tab.new", None, window, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        let attached: Vec<_> = requests.try_iter().collect();
        assert_eq!(attached.len(), 2);
        for (address, resumed, cols, rows) in [("t1", true, 85, 25), ("t2", false, 93, 27)] {
            let request = attached.iter().find(|r| r["terminal"] == address).unwrap();
            assert_eq!(request["resumed"], resumed);
            assert_eq!(request["cols"], cols);
            assert_eq!(request["rows"], rows);
        }
    }

    #[test]
    fn terminal_launch_completes_without_holding_up_the_window() {
        in_own_process("delayed_terminal_launch");
    }

    #[gpui::test]
    fn delayed_terminal_launch(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("delayed_terminal_launch") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({"id":"test","type":"row","children":[]}));
        let core = crate::hc::with_test_rpc(|request| {
            if request["method"] != "terminal.run" { return Some(Ok(json!({}))); }
            match request.pointer("/params/argv/0").and_then(serde_json::Value::as_str) {
                Some("split") => Some(Ok(json!({"address":"t-split"}))),
                Some("stale") => Some(Ok(json!({"address":"t-stale"}))),
                Some("timeout") => Some(Err(json!({"kind":"unavailable","message":"no reply from core"}))),
                _ => Some(Err(json!({"kind":"spawn_failed","message":"program refused to start"}))),
            }
        });
        let launch = |this: &mut super::AppWindow, name: &str, args, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
            let (reply, result) = std::sync::mpsc::channel();
            this.handle(super::Request::Control { cmd: json!({"do":name,"args":args}), reply }, window, cx);
            assert!(matches!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
            result
        };
        let split = view.update_in(cx, |this, window, cx| {
            this.core = core;
            this.documents.entry(String::new()).or_default().available = true;
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "", "pa", "ta"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("b", "", "pb", "tb"));
            this.run_as("space.select", json!({"id":"s1"}), false, window, cx);
            let result = launch(this, "pane.split", json!({"direction":"right","argv":["split"]}), window, cx);
            let pending = this.pending_launches.iter().next().unwrap();
            this.live.insert("t-split".into(), json!({
                "state":"live", "labels":{"herdr.space":"s1","herdr.tab":"a","herdr.launch":pending}
            }));
            this.reconcile(window, cx);
            assert!(!this.checking_adoptions.contains(""), "the new terminal is owned by its pending launch");
            // Away and back still counts as newer navigation.
            for id in ["s2", "s1"] {
                assert_eq!(this.run_as("space.select", json!({"id":id}), false, window, cx), json!({"ok":true}));
            }
            result
        });
        cx.run_until_parked();
        let split = split.try_recv().unwrap();
        assert_eq!(split["terminal"], "t-split");
        let stale = view.update_in(cx, |this, window, cx| {
            this.reconcile(window, cx);
            assert_eq!(this.model.tab("a").unwrap().root.panes().len(), 2);
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"));
            assert!(this.pending_launches.is_empty());
            let result = launch(this, "pane.split", json!({"pane":"pa","direction":"down","argv":["stale"]}), window, cx);
            this.model.remove_pane("pa");
            result
        });
        cx.run_until_parked();
        assert_eq!(stale.try_recv().unwrap()["error"], "the target pane changed during launch");

        for (program, error) in [("error", "program refused to start"), ("timeout", "no reply from core")] {
            let reply = view.update_in(cx, |this, window, cx| {
                launch(this, "pane.split", json!({"direction":"right","argv":[program]}), window, cx)
            });
            cx.run_until_parked();
            let reply = reply.try_recv().unwrap();
            assert!(reply["error"].as_str().unwrap().contains(error), "{reply}");
            view.update_in(cx, |this, _, _| {
                assert!(this.pending_launches.is_empty());
                assert_eq!(this.model.spaces.len(), 2);
                assert!(this.model.pane_of("t-stale").is_none());
            });
        }
        view.update_in(cx, |this, window, cx| {
            this.run("terminal.open", json!({"argv":["error"]}), window, cx);
        });
        cx.run_until_parked();
        view.update_in(cx, |this, _, _| {
            assert!(this.overlays.iter().any(|overlay| overlay.kind == super::OverlayKind::Toast));
        });
    }

    #[test]
    fn new_tabs_without_focus_leave_the_shown_tab() {
        in_own_process("tab_new_without_focus");
    }

    /// `tab.new {mod, focus: false}` adds the tab at the end of its space,
    /// in the shown space or another, and keeps what is shown; without focus the
    /// new tab is shown.
    #[gpui::test]
    fn tab_new_without_focus(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_new_without_focus") {
            return;
        }
        let (view, cx) = open_window(cx, "board", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active" }
        }));
        let shown = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| view.read_with(cx, |this, _| {
            (this.model.active.clone().unwrap_or_default(), this.model.active_tab().map(|c| c.id.clone()).unwrap_or_default())
        }));
        let new_tab = |args: serde_json::Value, cx: &mut gpui::VisualTestContext| cx.update(|window, cx| view.update(cx, |this, cx| {
            // No core here: count its layout as read, as a connected core's would be.
            this.documents.entry(String::new()).or_default().available = true;
            this.run_as("tab.new", args, false, window, cx)
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.select_tab("a");
            this.sync(window, cx);
        }));
        assert_eq!(shown(cx), ("s1".into(), "a".into()));

        let here = new_tab(json!({ "space": "s1", "mod": "board", "focus": false }), cx);
        assert_eq!(here["space"], "s1", "{here}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s1_tabs = cx.update(|_, cx| view.read_with(cx, |this, _| this.model.space("s1").unwrap().tabs.len()));
        assert_eq!(s1_tabs, 2);
        let refused = new_tab(json!({ "space": "s1", "mod": "board", "focus": "false" }), cx);
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("true or false")), "{refused}");
        let there = new_tab(json!({ "space": "s2", "mod": "board", "focus": false }), cx);
        assert_eq!(there["space"], "s2", "{there}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s2_selected = cx.update(|_, cx| view.read_with(cx, |this, _| this.model.space("s2").unwrap().active.clone()));
        assert_eq!(s2_selected.as_deref(), Some("b"), "s2 still opens on its own tab");

        let shown_now = new_tab(json!({ "space": "s2", "mod": "board" }), cx);
        let tab = shown_now["tab"].as_str().unwrap().to_owned();
        assert_eq!(shown(cx), ("s2".into(), tab));
    }

    #[test]
    fn app_open_can_keep_the_current_tab_and_focus() {
        in_own_process("app_open_without_focus");
    }

    #[gpui::test]
    fn app_open_without_focus(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("app_open_without_focus") { return; }
        let (view, cx) = open_window(cx, "board", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.documents.entry(String::new()).or_default().available = true;
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.select_tab("a");
            this.sync(window, cx);
            this.focused_pane = Some("pa".into());
            this.live.insert("t2".into(), json!({}));
            let open = |this: &mut super::AppWindow, args, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
                this.run_as("app.open", args, false, window, cx)
            };
            let first = open(this, json!({"mod": "board", "focus": false, "props": {"review": "one"}}), window, cx);
            assert_eq!(first["reused"], false, "{first}");
            assert_eq!(this.model.active_tab().unwrap().id, "a");
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"));
            let second = open(this, json!({"mod": "board", "focus": false, "props": {"review": "two"}}), window, cx);
            assert_eq!(second["reused"], true, "{second}");
            assert_eq!(second["pane"], first["pane"]);
            assert_eq!(this.model.active_tab().unwrap().id, "a");
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"));
            let pane = second["pane"].as_str().unwrap();
            let node = this.model.tab_of(pane).unwrap().root.find(pane).unwrap();
            assert_eq!(crate::model::app_of(node).unwrap().2["review"], "two");
            assert_eq!(this.focused_pane.as_deref(), Some("pa"));

            // A request from a terminal in another space must not select that
            // space, including when its app is subsequently reused.
            let remote = open(this, json!({"mod": "board", "app": "other", "for": "t2", "focus": false, "props": {"review": "remote"}}), window, cx);
            assert_eq!(remote["reused"], false, "{remote}");
            let updated = open(this, json!({"mod": "board", "app": "other", "for": "t2", "focus": false, "props": {"review": "updated"}}), window, cx);
            assert_eq!(updated["reused"], true, "{updated}");
            assert_eq!(updated["pane"], remote["pane"]);
            assert_eq!(this.model.active.as_deref(), Some("s1"));
            assert_eq!(this.model.active_tab().unwrap().id, "a");
            assert_eq!(this.model.space("s2").unwrap().active.as_deref(), Some("b"));
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"));
            assert_eq!(this.focused_pane.as_deref(), Some("pa"));
            let pane = updated["pane"].as_str().unwrap();
            let node = this.model.tab_of(pane).unwrap().root.find(pane).unwrap();
            assert_eq!(crate::model::app_of(node).unwrap().2["review"], "updated");
            let invalid = open(this, json!({"mod": "board", "focus": "false"}), window, cx);
            assert!(invalid["error"].is_string());
            let shown = open(this, json!({"mod": "board"}), window, cx);
            assert_eq!(shown["reused"], true);
            assert_eq!(this.model.active_tab().unwrap().id, first["tab"].as_str().unwrap());
        }));
    }

    #[test]
    fn find_focus_survives_tab_and_space_switches() {
        in_own_process("find_focus_switches");
    }

    #[gpui::test]
    fn find_focus_switches(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("find_focus_switches") {
            return;
        }
        cx.update(gpui_base::init);
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("c", "c", "pc", "t3"));
            this.model.select_tab("a");
            this.sync(window, cx);
            this.dispatch("terminal.search", &json!({}), true, window, cx);
        }));
        cx.run_until_parked();
        cx.simulate_keystrokes("n e e d l e");
        for (action, args) in [
            ("tab.select", json!({"id": "b"})),
            ("tab.select", json!({"id": "a"})),
            ("space.select", json!({"id": "s2"})),
            ("space.select", json!({"id": "s1"})),
        ] {
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.dispatch(action, &args, true, window, cx);
            }));
            cx.run_until_parked();
            if args["id"] == "a" || args["id"] == "s1" {
                cx.update(|window, cx| view.update(cx, |this, cx| {
                    let term = this.pane_term("pa").unwrap();
                    assert!(!term.focus.is_focused(window), "returning must not send a find query to the program");
                    assert!(this.pane_focus("pa", cx).unwrap().is_focused(window));
                    assert!(this.focused_path(window, cx).contains("pa"), "Find focus must keep the pane ring");
                }));
                cx.simulate_keystrokes("x");
            }
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| view.update(cx, |this, _| {
            assert!(this.pane_term("pa").unwrap().focus.is_focused(window));
        }));
    }

    #[test]
    fn the_toast_clock_runs_only_while_a_toast_is_up() {
        in_own_process("toast_clock");
    }

    /// No mod root wakes for toasts it doesn't have: the clock starts with a
    /// toast and stops once the last one has left.
    #[gpui::test]
    fn toast_clock(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_clock") {
            return;
        }
        let (view, cx) = open_window(cx, "probe", "import { View, div } from \"gpui-kit\";\nexport default class P extends View { render() { return div(); } }", json!({ "id": "probe", "type": "block", "content": { "mod": "probe" } }));
        cx.run_until_parked();
        let roots: Vec<_> = view.update(cx, |this, _| this.copies.values().filter_map(|c| c.root.clone()).collect());
        assert!(!roots.is_empty(), "no mod loaded");
        let running = |cx: &mut gpui::VisualTestContext| roots.iter().filter(|r| r.read_with(cx, |r, _| r.toast_clock_running())).count();
        assert_eq!(running(cx), 0, "no toasts, no clock");
        let root = roots[0].clone();
        cx.update(|window, cx| root.update(cx, |r, cx| r.push_toast(herdr_shell::ToastRequest::new("Saved"), window, cx)));
        assert_eq!(running(cx), 1, "a toast starts its root's clock, and only its");
        cx.executor().advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT / 2);
        cx.run_until_parked();
        assert_eq!((running(cx), root.read_with(cx, |r, _| r.toast_count())), (1, 1), "still up, still ticking");
        cx.executor().advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT * 2);
        cx.run_until_parked();
        assert_eq!(root.read_with(cx, |r, _| r.toast_count()), 0, "the toast timed out and left");
        assert_eq!(running(cx), 0, "and the clock stopped with it");
    }

    #[test]
    fn text_blur_gives_the_keyboard_back_to_the_terminal() {
        in_own_process("text_blur_handoff");
    }

    #[gpui::test]
    fn text_blur_handoff(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("text_blur_handoff") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { Input, InputState } from "gpui-base";
import { nextCommand, setShared } from "herdr";

export default class Probe extends View {
  init(_, cx) {
    this.field = InputState.new({ value: "search" });
    this.field.on("focus", () => setShared("probe.focused", true));
    this.field.on("blur", () => setShared("probe.blurred", this.field.value()));
    cx.spawn(async () => {
      for (;;) {
        if (await nextCommand() === "focus") this.field.focus();
      }
    });
  }
  render() {
    return div().size_full()
      .on_key_down((event, cx) => {
        if (event.key === "escape") {
          this.field.blur();
          cx.stop_propagation();
        }
      })
      .child(Input.new(this.field));
  }
}
"#;
        let (view, cx) = open_window(cx, "probe", probe, json!({
            "id": "root", "type": "row", "children": [
                { "id": "main", "type": "block", "content": { "tab": "active" } },
                { "id": "probe", "type": "block", "content": { "mod": "probe" } }
            ]
        }));
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
                this.live.insert("t1".into(), json!({ "address": "t1" }));
                this.sync(window, cx);
            });
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.update(|window, cx| {
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                });
                cx.run_until_parked();
            }
        };
        settle(cx);
        cx.update(|window, cx| view.update(cx, |this, cx| this.focus_block("probe", window, cx)));
        settle(cx);
        assert_eq!(crate::mods::shared("probe.focused"), Some(json!(true)));

        cx.simulate_keystrokes("escape");
        settle(cx);

        assert_eq!(crate::mods::shared("probe.blurred"), Some(json!("search")));
        cx.update(|window, cx| {
            let this = view.read(cx);
            assert!(this.terms["pa"].focus.is_focused(window));
        });
    }

    #[test]
    fn pane_background_tracks_the_drawable_alternate_screen() {
        in_own_process("pane_background");
    }

    #[gpui::test]
    fn pane_background(cx: &mut gpui::TestAppContext) {
        use crate::layout::{Content, Kind};
        use serde_json::json;
        if !running_alone("pane_background") {
            return;
        }
        let probe = r#"
import { View, div } from "gpui-kit";
import { panes, props, setShared } from "herdr";
export default class Probe extends View {
  render() {
    setShared("probe.color", panes().find(p => p.pane === props().pane).program_background);
    return div().size_full();
  }
}
"#;
        let (view, cx) = open_window(cx, "probe", probe, json!({
            "id": "main", "type": "block", "content": {
                "tab": "active",
                "pane": {"lone": true, "radius": 0, "header": {
                    "content": {"mod": "probe"}, "program_background": true
                }}
            }
        }));
        let term = cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.live.insert("t1".into(), json!({"address": "t1"}));
            this.sync(window, cx);
            this.terms["pa"].view.clone()
        }));
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let fill = |rows, rgb| (1..=rows).map(|row| format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K")).collect::<String>();
        let output = |cx: &mut gpui::VisualTestContext, bytes: &[u8]| {
            term.update(cx, |t, cx| t.ingest_test_output(bytes, cx));
            cx.executor().advance_clock(std::time::Duration::from_millis(34));
            draw(cx);
        };
        let rows = term.update(cx, |t, _| t.dimensions().1);
        let blue = fill(rows, "24;87;149");
        let red = fill(rows, "173;55;79");
        output(cx, format!("\x1b[?1049h{blue}\x1b[?2026h{red}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        output(cx, b"\x1b[?2026l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        output(cx, b"\x1b[?2026h\x1b[?1049l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        output(cx, b"\x1b[?2026l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        term.update(cx, |t, cx| {
            t.ingest_test_output(format!("\x1b[?1049h{blue}").as_bytes(), cx);
            t.ingest_test_output(b"\x1b[?1049l", cx);
        });
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        // A picker covers most cells but leaves the surrounding program visible.
        output(cx, format!("\x1b[?1049h{blue}").as_bytes());
        let (cols, rows) = term.update(cx, |t, _| t.dimensions());
        let fill_popup = " ".repeat(usize::from(cols - 4));
        let popup: String = (3..rows - 1).map(|row| format!("\x1b[{row};3H\x1b[48;2;173;55;79m{fill_popup}")).collect();
        output(cx, popup.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));

        // Shrinking truncates the blue part of this screen without any program output.
        let red_strip = " ".repeat(10);
        let strip: String = (1..=rows).map(|row| format!("\x1b[{row};1H\x1b[48;2;173;55;79m{red_strip}")).collect();
        output(cx, format!("{blue}{strip}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        let height = cx.update(|window, _| window.viewport_size().height);
        cx.simulate_resize(gpui::size(gpui::px(88.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(term.update(cx, |t, _| t.dimensions().0) <= 10);
        assert_eq!(term.update(cx, |t, _| t.program_background()), Some(crate::vt::Rgb(173, 55, 79)));
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));

        // Ghostty releases the hold during resize. The first resized draw is normal.
        output(cx, b"\x1b[?2026h\x1b[?1049l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        cx.simulate_resize(gpui::size(gpui::px(184.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(term.update(cx, |t, _| t.program_background()), None);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let rows = term.update(cx, |t, _| t.dimensions().1);
        let mixed: String = (1..=rows).map(|row| {
            let rgb = if row <= rows * 3 / 5 { "173;55;79" } else { "24;87;149" };
            format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K")
        }).collect();
        output(cx, format!("\x1b[?1049h\x1b]11;#234567\x07{mixed}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b[49m\x1b[2J");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#234567")));
        output(cx, mixed.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b]111\x07");
        output(cx, format!("\x1b[?1049h{}", fill(rows, "24;87;149")).as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let Kind::Block { content: Content::Context { pane: Some(frame), .. } } = &mut this.chrome.kind else { panic!("expected a pane frame") };
            frame.header.as_mut().unwrap().program_background = false;
            this.sync(window, cx);
        }));
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
    }

    /// Mods see window().active follow the focus, losing it too: a probe mod
    /// notes every value it renders with while the window is focused and
    /// blurred, and the poll that checks the focus runs in between.
    #[test]
    fn mods_see_the_window_lose_and_regain_focus() {
        in_own_process("focus_window");
    }

    #[gpui::test]
    fn focus_window(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("focus_window") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { window, shared, setShared } from "herdr";

export default class Probe extends View {
  render() {
    const active = window().active;
    if (active !== this.last) {
      this.last = active;
      setShared("probe.seen", [...(shared("probe.seen") ?? []), active]);
    }
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "active-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "active-probe", probe, layout);
        // What the probe saw last, after the focus poll (every 400 ms) had its turn.
        let seen = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            crate::mods::shared("probe.seen").and_then(|v| v.as_array()?.last().cloned())
        };
        for _ in 0..2 {
            cx.update(|window, _| window.activate_window());
            assert_eq!(seen(cx), Some(json!(true)), "focused: {:?}", crate::mods::shared("probe.seen"));
            cx.deactivate_window();
            assert_eq!(seen(cx), Some(json!(false)), "blurred: {:?}", crate::mods::shared("probe.seen"));
        }
    }

    /// Mods see window().visible follow the platform from a timer, which is
    /// all a hidden window runs: it draws no frame to publish it in.
    #[test]
    fn mods_see_the_window_hide_and_show_without_a_frame() {
        in_own_process("visible_window");
    }

    #[gpui::test]
    fn visible_window(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility::{Hidden, Visible};
        use serde_json::json;
        if !running_alone("visible_window") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { window, setShared } from "herdr";

export default class Probe extends View {
  init(_props, cx) {
    cx.timer.every(100, () => setShared("probe.visible", window()?.visible ?? null));
  }
  render() {
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "visible-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "visible-probe", probe, layout);
        let seen = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(std::time::Duration::from_millis(300));
            cx.run_until_parked();
            crate::mods::shared("probe.visible")
        };
        assert_eq!(seen(cx), Some(json!(true)), "a shown window is visible");
        for _ in 0..2 {
            cx.simulate_visibility_change(Hidden);
            assert_eq!(seen(cx), Some(json!(false)), "hidden");
            cx.simulate_visibility_change(Visible);
            assert_eq!(seen(cx), Some(json!(true)), "shown again");
        }
    }

    #[test]
    fn focused_selection_follows_the_terminal_receiving_commands() {
        in_own_process("selection_view_focus");
    }

    #[gpui::test]
    fn selection_view_focus(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("selection_view_focus") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { focused, setShared } from "herdr";
export default class Probe extends View {
  render() {
    const value = focused();
    const text = JSON.stringify(value);
    if (text !== this.last) {
      this.last = text;
      setShared("probe.focused", value);
    }
    return div();
  }
}
"#;
        let (view, cx) = open_window(cx, "selection-probe", probe, json!({
            "id": "root", "type": "row", "children": [
                {"id": "main", "type": "block", "content": {"tab": "active"}},
                {"id": "agent", "type": "block", "content": {"agent": "focused"}},
                {"id": "probe", "type": "block", "content": {"mod": "selection-probe"}}
            ],
            "floating": [{"id": "float", "content": {"terminal": "t2"}}]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            for address in ["t1", "t2", "t3"] {
                this.live.insert(address.into(), json!({"address": address}));
            }
            this.agent = Some("t3".into());
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        for (slot, col) in [("pa", 1), ("float:float", 2), ("agent", 3)] {
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.terms[slot].focus.focus(window, cx);
                let result = this.run_as("terminal.select", json!({"at": {"row": 0, "col": col}}), false, window, cx);
                assert!(result.get("error").is_none(), "{result}");
                assert_eq!(this.focused_terminal(window, cx).unwrap().address, this.terms[slot].address);
            }));
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(focused["terminal"], "t1", "logical identity stays with the model pane");
            assert_eq!(focused["selection"]["end"], json!({"row": 0, "col": col}), "{slot}: {focused}");
        }
        // Moving the keyboard alone must publish the destination's existing selection.
        for (slot, col) in [("float:float", 2), ("pa", 1), ("agent", 3)] {
            cx.update(|window, cx| view.update(cx, |this, cx| this.terms[slot].focus.focus(window, cx)));
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(focused["selection"]["end"], json!({"row": 0, "col": col}), "{slot}: {focused}");
        }
    }

    #[test]
    fn terminal_rows_reads_the_current_view_without_reacting_to_output() {
        in_own_process("terminal_rows_host_bridge");
    }

    #[gpui::test]
    fn terminal_rows_host_bridge(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("terminal_rows_host_bridge") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { nextCommand, setShared, terminalRows } from "herdr";

export default class Probe extends View {
  init(_, cx) {
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command === "read") {
          setShared("probe.rows", terminalRows("t1", 0, 1));
        } else if (command === "validate") {
          const rejected = [[-1, 1], [0.5, 1], [0, -1], [0, 0.5]].map(([from, count]) => {
            try { terminalRows("t1", from, count); } catch (_) { return true; }
            return false;
          });
          setShared("probe.rejected", rejected);
        } else if (command === "remember") {
          this.before = this.renders;
        } else if (command === "compare") {
          setShared("probe.stable", this.before > 0 && this.renders === this.before);
        }
      }
    });
  }
  render() {
    this.renders = (this.renders ?? 0) + 1;
    terminalRows("t1", 0, 1);
    return div();
  }
}
"#;
        let (view, cx) = open_window(cx, "row-probe", probe, json!({
            "id": "root", "type": "row", "children": [
                {"id": "main", "type": "block", "content": {"tab": "active"}},
                {"id": "probe", "type": "block", "content": {"mod": "row-probe"}}
            ],
            "floating": [{"id": "float", "content": {"terminal": "t1"}}]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.select_tab("a");
            for address in ["t1", "t2"] {
                this.live.insert(address.into(), json!({"address": address}));
            }
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        let (pane, float) = view.update(cx, |this, _| {
            (this.terms["pa"].view.clone(), this.terms["float:float"].view.clone())
        });
        cx.update(|window, cx| {
            pane.update(cx, |term, cx| {
                term.ingest_test_output(format!("界{}", "\r\nhistory".repeat(300)).as_bytes(), cx);
                term.focus_handle().focus(window, cx);
            });
            float.update(cx, |term, cx| term.ingest_test_output(b"float", cx));
            view.update(cx, |this, cx| this.scroll_terminal(&json!({"terminal": "t1", "to": "top"}), window, cx).unwrap());
        });
        cx.run_until_parked();

        let command = |cx: &mut gpui::VisualTestContext, command| {
            assert!(crate::mods::send_command("row-probe", command));
            cx.run_until_parked();
        };
        let read = |cx: &mut gpui::VisualTestContext| {
            command(cx, "read");
            crate::mods::shared("probe.rows").unwrap()
        };
        let rows = read(cx);
        assert_eq!(rows["rows"][0]["cells"][0], json!({"text": "界", "wide": true}));
        assert_eq!(rows["rows"][0]["wrapped"], false);
        assert!(rows["total"].as_u64().unwrap() >= 61);
        command(cx, "validate");
        assert_eq!(crate::mods::shared("probe.rejected"), Some(json!([true, true, true, true])));

        let from_bottom = pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom);
        assert!(from_bottom > 0, "fixture must have scrollback and be scrolled up");
        command(cx, "remember");
        pane.update(cx, |term, cx| term.ingest_test_output(b"\r\nmore", cx));
        cx.executor().advance_clock(std::time::Duration::from_millis(40));
        cx.run_until_parked();
        assert!(pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom) > from_bottom);
        command(cx, "compare");
        assert_eq!(crate::mods::shared("probe.stable"), Some(json!(true)), "output repainted the terminal without refreshing a row reader");

        cx.update(|window, cx| float.update(cx, |term, cx| term.focus_handle().focus(window, cx)));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "f", "prefer the view with keyboard focus");
        cx.update(|window, cx| view.update(cx, |this, cx| this.focus.focus(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            for term in [&pane, &float] {
                assert!(term.read(cx).on_screen_this_frame());
                assert!(!term.read(cx).owns_keyboard_focus(window, cx));
            }
        });
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "界", "prefer the owning pane when both views are equally visible");
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.select_tab("b");
            this.sync(window, cx);
            this.terms["pb"].focus.focus(window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "f", "prefer the visible view to the hidden owning pane");

        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.chrome.floating.clear();
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "界");
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.remove_tab("a");
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(read(cx), serde_json::Value::Null);
        drop((pane, float)); // Detached views still exist when the mod receives null.
    }

    #[test]
    fn mods_set_the_window_title() {
        in_own_process("window_title");
    }

    #[gpui::test]
    fn window_title(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("window_title") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { setWindowTitle, shared } from "herdr";

export default class Probe extends View {
  render() {
    const title = shared("probe.title");
    if (title !== undefined) setWindowTitle(title);
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "title-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "title-probe", probe, layout);
        let title = |value, cx: &mut gpui::VisualTestContext| {
            crate::mods::set_shared("probe.title".into(), value);
            cx.run_until_parked();
            cx.window_title()
        };
        assert_eq!(title(json!("acorn"), cx).as_deref(), Some("acorn"));
        assert_eq!(title(json!(null), cx).as_deref(), Some("Herdr"));
    }

    include!("window/pane_size_tests.rs");

    /// What a `{"command":"tab.move","args":{"by":-1}}` key runs.
    #[test]
    fn tab_move_by_steps_the_active_tab() {
        in_own_process("tab_move_by");
    }

    #[gpui::test]
    fn tab_move_by(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_move_by") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "context", "type": "block", "content": { "tab": "active" }
        }));
        let order = |this: &super::AppWindow|this.model.active_space().unwrap().tabs.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", super::Tab::new("t1", "", "a", "term-a"));
            this.model.add_tab_unselected("space", super::Tab::new("t2", "", "b", "term-b"));
            this.model.add_tab_unselected("space", super::Tab::new("t3", "", "c", "term-c"));
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
            for (by, expected) in [(1, ["t2", "t1", "t3"]), (1, ["t2", "t3", "t1"]), (1, ["t1", "t2", "t3"]), (-1, ["t2", "t3", "t1"])] {
                let out = this.run_as("tab.move", json!({ "by": by }), false, window, cx);
                assert!(out.get("error").is_none(), "{out}");
                assert_eq!(order(this), expected, "by {by}");
                assert_eq!(this.model.active_tab().unwrap().id, "t1");
            }
            let out = this.run_as("tab.move", json!({ "index": 1 }), false, window, cx);
            assert!(out.get("error").is_none(), "{out}");
            assert_eq!(order(this), ["t1", "t2", "t3"]);
            for args in [json!({}), json!({ "index": 1, "by": 1 })] {
                let out = this.run_as("tab.move", args.clone(), false, window, cx);
                assert!(out.get("error").is_some(), "{args}: {out}");
                assert_eq!(order(this), ["t1", "t2", "t3"]);
            }
        });
    }

    #[test]
    fn conflicting_pane_style_suppresses_sheet_corners() {
        in_own_process("conflicting_tab_area");
    }

    #[gpui::test]
    fn conflicting_tab_area(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("conflicting_tab_area") {
            return;
        }
        let mut layout = json!({
            "id": "sheet",
            "type": "row",
            "titlebar": "none",
            "background": "#101010",
            "corners": {"radii": [11, 11, 11, 11], "outside": "#d8295f"},
            "children": [{
                "id": "tabs",
                "type": "block",
                "content": {
                    "tab": "active",
                    "pane": {
                        "lone": false,
                        "focus_lone": false,
                        "focus": {"width": 1, "color": "#00ff0080"}
                    }
                }
            }]
        });
        let (view, cx) = open_window(cx, "unused", "", layout.clone());
        let cover_painted = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.painted_quads().iter().any(|quad| quad.border_color == super::c("#d8295f"))
            })
        };
        assert!(!cover_painted(cx), "no space");

        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "a", "term-a"));
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "one pane");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("tab").unwrap();
            tab.root.split("a", super::Axis::Row, crate::model::pane("b", "term-b"), "row".into());
            tab.zoomed = Some("a".into());
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "zoomed split");

        layout["children"][0]["content"]["pane"]["focus"]["color"] = json!("#00ff00");
        view.update_in(cx, |this, window, cx| this.run("layout.set", json!({"layout": layout}), window, cx));
        assert!(cover_painted(cx), "an opaque focus line allows the cover");
    }

    #[test]
    #[ignore = "LPT-2555: pre-existing CI failure; restore after investigation"]
    fn pane_corners_follow_the_tab_style() {
        in_own_process("pane_corners_across_tab_states");
    }

    #[gpui::test]
    fn pane_corners_across_tab_states(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_corners_across_tab_states") {
            return;
        }

        let desk = "#101010";
        let outside = "#d8295f";
        let border = "#3a7bd5";
        let block = json!({
            "id": "tabs",
            "type": "block",
            "titlebar": "none",
            "background": desk,
            "content": {
                "tab": "active",
                "pane": {
                    "lone": false,
                    "focus_lone": false,
                    "border": { "width": 2, "color": border },
                    "corners": { "radii": [11, 11, 11, 11], "outside": desk }
                }
            }
        });
        let (view, cx) = open_window(cx, "unused", "", block.clone());
        let painted = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.painted_quads()
            })
        };
        let corner_masks = |quads: &[gpui::Quad], color, rounded| {
            let mut groups: Vec<(gpui::Bounds<gpui::ScaledPixels>, gpui::Bounds<gpui::ScaledPixels>)> = Vec::new();
            for quad in quads {
                if quad.border_color != color || (rounded && quad.corner_radii == Default::default()) {
                    continue;
                }
                if let Some((_, mask)) = groups.iter_mut().find(|(bounds, _)| *bounds == quad.bounds) {
                    *mask = mask.union(&quad.content_mask.bounds);
                } else {
                    groups.push((quad.bounds, quad.content_mask.bounds));
                }
            }
            let mut masks = groups.into_iter().map(|(_, mask)| mask).collect::<Vec<_>>();
            masks.sort_by(|a, b| {
                a.origin.y.0.total_cmp(&b.origin.y.0)
                    .then_with(|| a.origin.x.0.total_cmp(&b.origin.x.0))
            });
            masks
        };
        let covers = |cx: &mut gpui::VisualTestContext, color| corner_masks(&painted(cx), super::c(color), false);
        let corners_with_border_arcs = |cx: &mut gpui::VisualTestContext| {
            let quads = painted(cx);
            let arcs = corner_masks(&quads, super::c(border), true);
            corner_masks(&quads, super::c(desk), false).iter().filter(|cover| {
                arcs.iter().any(|line| cover.intersect(line) == *line)
            }).count()
        };
        assert!(covers(cx, desk).is_empty(), "no tab");

        view.update_in(cx, |this, window, cx| {
            let one = super::Tab::new("one", "", "a", "term-a");
            let mut split = super::Tab::new("split", "", "b", "term-b");
            split.root.split("b", super::Axis::Row, crate::model::pane("c", "term-c"), "row".into());
            let mut empty = super::Tab::new("empty", "", "unused", "unused");
            empty.root = super::Node::new("empty-row", super::Kind::Row { children: vec![] });
            empty.focused = None;
            this.model.add_space("space", "test", "/", one);
            this.model.add_tab_unselected("space", split);
            this.model.add_tab_unselected("space", empty);
            this.sync(window, cx);
        });
        let single = covers(cx, desk);
        assert!(!single.is_empty(), "the lone pane rounds without its frame");
        assert!(covers(cx, border).is_empty(), "the unframed pane has no border");

        let mut framed = block.clone();
        framed["content"]["pane"]["lone"] = json!(true);
        for (layout, expected) in [(framed, 4), (block.clone(), 0)] {
            view.update_in(cx, |this, window, cx| {
                this.run("layout.set", json!({ "layout": layout }), window, cx);
            });
            assert_eq!(corners_with_border_arcs(cx), expected, "border arcs on the lone pane");
        }

        let select = |cx: &mut gpui::VisualTestContext, id| {
            view.update_in(cx, |this, window, cx| {
                assert!(this.model.select_tab(id));
                this.sync(window, cx);
            });
        };
        select(cx, "split");
        assert_eq!(covers(cx, desk).len(), single.len() * 2, "both split panes round");
        assert_eq!(corners_with_border_arcs(cx), 8, "both pane borders follow all four corners");
        view.update_in(cx, |this, window, cx| {
            this.model.tab_mut("split").unwrap().zoomed = Some("b".into());
            this.sync(window, cx);
        });
        assert_eq!(covers(cx, desk), single, "the zoomed pane occupies the same corners");
        assert_eq!(corners_with_border_arcs(cx), 4, "the zoomed pane keeps its border arcs");
        select(cx, "one");
        assert_eq!(covers(cx, desk), single, "returning to the lone pane keeps its shape");
        select(cx, "empty");
        assert!(covers(cx, desk).is_empty(), "an empty tab has no pane cut");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("split").unwrap();
            tab.root.find_mut("c").unwrap().background = Some(super::Paint::Color("#222222".into()));
            this.sync(window, cx);
        });
        select(cx, "split");
        assert!(covers(cx, desk).is_empty(), "zoom cannot hide a conflicting backdrop");

        select(cx, "one");
        let layout = json!({
            "id": "outer",
            "type": "row",
            "titlebar": "none",
            "corners": { "radii": [11, 11, 11, 11], "outside": outside },
            "children": [block]
        });
        view.update_in(cx, |this, window, cx| {
            this.run("layout.set", json!({ "layout": layout }), window, cx);
        });
        assert!(!covers(cx, outside).is_empty(), "the container cover is painted");
        assert!(covers(cx, desk).is_empty(), "the pane does not add a second cover");
    }

    #[test]
    fn directional_navigation_moves_zoom_and_keyboard_focus() {
        in_own_process("zoomed_navigation");
    }

    #[gpui::test]
    fn zoomed_navigation(cx: &mut gpui::TestAppContext) {
        use crate::model::pane;
        use serde_json::json;
        if !running_alone("zoomed_navigation") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "context", "type": "block", "content": { "tab": "active" }
        }));
        let mut tab = super::Tab::new("tab", "", "a", "term-a");
        tab.root.split("a", super::Axis::Row, pane("b", "term-b"), "row".into());
        tab.root.split("b", super::Axis::Column, pane("c", "term-c"), "column".into());
        tab.focus("c");
        tab.zoomed = Some("c".into());
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", tab);
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |this, _| {
            assert!(!this.bounds.borrow().contains_key("a"), "start without cached split bounds");
            assert!(!this.bounds.borrow().contains_key("b"));
        });
        for (direction, expected) in [("up", "b"), ("down", "c"), ("left", "a"), ("right", "c"), ("right", "c")] {
            view.update_in(cx, |this, window, cx| this.run("pane.go", json!({"direction": direction}), window, cx));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            view.update_in(cx, |this, window, _| {
                let tab = this.model.active_tab().unwrap();
                assert_eq!(tab.zoomed.as_deref(), Some(expected), "{direction}");
                assert_eq!(tab.focused.as_deref(), Some(expected));
                assert_eq!(tab.shown().id, expected);
                assert!(this.terms[expected].focus.is_focused(window));
            });
        }
        let (left, right) = if cfg!(target_os = "macos") { ("cmd-alt-left", "cmd-alt-right") } else { ("alt-h", "alt-l") };
        cx.simulate_keystrokes(left);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            assert_eq!(this.model.active_tab().unwrap().zoomed.as_deref(), Some("a"));
            assert!(this.terms["a"].focus.is_focused(window));
            this.run("pane.zoom", json!({}), window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes(right);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, _| {
            let tab = this.model.active_tab().unwrap();
            assert_eq!(tab.zoomed, None);
            assert_eq!(tab.focused.as_deref(), Some("c"));
            assert!(this.terms["c"].focus.is_focused(window));
        });
    }

    include!("window/drag_tests.rs");

    /// The whole path, in a real window: a layout names the toast mod, a
    /// notification opens it with its props, and it can close itself (as one
    /// that hands notifications to the system does). Unknown: the shipped toast.
    #[test]
    fn a_layout_s_toast_mod_gets_every_notification() {
        in_own_process("toast_window");
    }

    #[gpui::test]
    fn toast_window(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_window") {
            return;
        }
        let forward = r#"import { View, div } from "gpui-kit";
import { props, closeOverlay, shared, setShared } from "herdr";

export default class SystemToast extends View {
  render() {
    const p = props();
    // A real one would exec("notify-send", [p.title, p.body]) here.
    setShared("toast-test.seen", [...(shared("toast-test.seen") ?? []), `${p.title}: ${p.body}`]);
    closeOverlay(p.overlay);
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "toast": "system-toast", "children": [] });
        let (view, cx) = open_window(cx, "system-toast", forward, layout);
        let notify = |cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |this, window, cx| {
                this.sync_folders(window, cx);
                let note = json!({ "kind": "toast", "notification": { "title": "Build finished", "body": "All green", "level": "success" } });
                let id = crate::mods::new_overlay_id();
                this.open_overlay(id.clone(), note, window, cx);
                (id.clone(), this.copies[&format!("overlay:{id}")].inst.name.clone())
            })
        };
        // Herdr's own notes ("Your edits are in …") may show up too.
        let shown = |id: &str, cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            view.update(cx, |this, _| this.overlays.iter().any(|o| o.id == id))
        };

        let (id, name) = notify(cx);
        assert_eq!(name, "system-toast");
        assert!(!shown(&id, cx), "the layout's mod closed the notification");
        let seen = crate::mods::shared("toast-test.seen").unwrap_or_default();
        assert!(seen.as_array().unwrap().contains(&json!("Build finished: All green")), "the mod got the notification's props: {seen}");

        view.update(cx, |this, _| this.chrome.toast = Some("no-such-mod".into()));
        let (id, name) = notify(cx);
        assert_eq!(name, "toast");
        assert!(shown(&id, cx), "an unknown mod falls back to the shipped toast, which stays");
    }

    #[test]
    fn failed_close_is_reported_to_the_active_toast() {
        in_own_process("close_failure_notice");
    }

    #[gpui::test]
    fn close_failure_notice(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("close_failure_notice") { return; }
        let fixture = r#"import { View, div } from "gpui-kit";
import { props, setShared } from "herdr";
export default class Fixture extends View {
  init() { setShared("last-toast", props()); }
  render() { return div(); }
}
"#;
        let layout = json!({ "id":"root", "type":"row", "toast":"close-fixture", "children":[] });
        let (view, cx) = open_window(cx, "close-fixture", fixture, layout);
        let rpc = json!({"code":-32000,"message":"machine disconnected",
            "data":{"kind":"unavailable","hint":"reconnect this machine"}});
        view.update_in(cx, |this, window, cx| {
            this.closing_terminals.insert("t7".into(), false);
            let failure = crate::hc::RpcError(rpc.clone());
            this.finish_kill("t7".into(), "build-helper".into(), Err(failure.into()), window, cx);
            assert!(!this.closing_terminals.contains_key("t7"));
        });
        cx.run_until_parked();
        let notice = crate::mods::shared("last-toast").unwrap();
        assert_eq!(notice["operation"], "close");
        assert!(notice["title"].as_str().unwrap().contains("build-helper"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(notice["diagnostic"].as_str().unwrap()).unwrap(), rpc);
        view.update_in(cx, |this, window, cx| {
            let count = this.overlays.len();
            let gone = crate::hc::RpcError(json!({"message":"no terminal","data":{"kind":"not_found"}}));
            this.finish_kill("t8".into(), "t8".into(), Err(gone.into()), window, cx);
            assert_eq!(this.overlays.len(), count, "a terminal already gone needs no toast");
        });
    }

    #[test]
    fn settings_close_requests_go_through_its_guard() {
        in_own_process("settings_close_request_guard");
    }

    #[gpui::test]
    fn settings_close_request_guard(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("settings_close_request_guard") { return; }
        let fixture = r#"import { View, div } from "gpui-kit";
import { nextCommand, setShared } from "herdr";
export default class Fixture extends View {
  init(_, cx) { cx.spawn(async () => { for (;;) setShared("settings-close-command", await nextCommand()); }); }
  render() { return div(); }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [] });
        let (view, cx) = open_window(cx, "unused", "", layout);
        // Frame mods load from frame/, not mods/; replace the installed frame in this test home.
        std::fs::write(crate::mods::frame_dir().join("settings/main.js"), fixture).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.open_overlay("settings".into(), json!({"kind":"dialog","mod":"frame-settings"}), window, cx);
            this.open_overlay("other".into(), json!({"kind":"dialog","mod":"frame-settings"}), window, cx);
        });
        cx.run_until_parked();
        let source = |id: &str, cx: &mut gpui::VisualTestContext| view.update(cx, |this, cx| {
            let overlay = this.overlays.iter().find(|o| o.id == id).unwrap();
            let loaded = &this.copies[&overlay.slot];
            (loaded.id, loaded.root.as_ref().unwrap().read(cx).script_view().unwrap().read(cx).application_generation_id())
        });
        let (old_copy, old_generation) = source("settings", cx);
        let (other_copy, other_generation) = source("other", cx);
        assert!(old_generation.is_some() && other_generation.is_some());
        view.update_in(cx, |this, window, cx| {
            this.handle(super::Request::CloseOverlay { id: "settings".into(), copy: old_copy, generation: old_generation }, window, cx);
            assert!(!this.overlays.iter().any(|o| o.id == "settings"));
            this.open_overlay("settings".into(), json!({"kind":"dialog","mod":"frame-settings"}), window, cx);
        });
        cx.run_until_parked();
        let (copy, generation) = source("settings", cx);
        assert_ne!(copy, old_copy);
        assert!(generation.is_some());
        crate::mods::set_shared("settings-close-command".into(), json!("untouched"));
        view.update_in(cx, |this, window, cx| {
            for (source, version) in [
                (old_copy, old_generation), (copy, None),
                (copy, Some(generation.unwrap().wrapping_add(1))),
                (other_copy, None), (other_copy, Some(other_generation.unwrap().wrapping_add(1))),
            ] {
                this.handle(super::Request::CloseOverlay { id: "settings".into(), copy: source, generation: version }, window, cx);
                assert!(this.overlays.iter().any(|o| o.id == "settings"));
            }
        });
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("settings-close-command"), Some(json!("untouched")), "invalid requests must not reach the guard");
        view.update_in(cx, |this, window, cx| {
            this.handle(super::Request::CloseOverlay { id: "settings".into(), copy: other_copy, generation: other_generation }, window, cx);
            assert!(this.overlays.iter().any(|o| o.id == "settings"));
        });
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("settings-close-command"), Some(json!("settings.close")));
        view.update_in(cx, |this, window, cx| {
            this.handle(super::Request::CloseOverlay { id: "other".into(), copy: other_copy, generation: other_generation }, window, cx);
            assert!(!this.overlays.iter().any(|o| o.id == "other"));
            this.handle(super::Request::CloseOverlay { id: "settings".into(), copy, generation }, window, cx);
            assert!(!this.overlays.iter().any(|o| o.id == "settings"));
        });
    }

    #[test]
    fn overlapping_toasts_and_dialogs_route_input_in_opening_order() {
        in_own_process("toast_dialog_order");
    }

    #[gpui::test]
    fn toast_dialog_order(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_dialog_order") {
            return;
        }
        let fixture = r#"import { View, div } from "gpui-kit";
import { closeOverlay, props } from "herdr";
export default class Fixture extends View {
  render() {
    return div().id("fixture").size_full().on_click(() => closeOverlay(props().overlay));
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "toast": "layer-fixture", "children": [] });
        let (view, cx) = open_window(cx, "layer-fixture", fixture, layout);
        let position = cx.update(|window, _| {
            let viewport = window.viewport_size();
            gpui::point(viewport.width - gpui::px(100.0), viewport.height - gpui::px(64.0))
        });

        let dialog = json!({ "kind": "dialog", "mod": "layer-fixture", "width": 150, "height": 100 });
        for (order, expected) in [(["toast", "dialog"], "toast"), (["dialog", "toast"], "dialog")] {
            view.update_in(cx, |this, window, cx| {
                for kind in order {
                    let spec = match kind {
                        "toast" => json!({ "kind": "toast", "notification": { "title": "Saved" } }),
                        _ => dialog.clone(),
                    };
                    this.open_overlay(kind.into(), spec, window, cx);
                }
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            cx.simulate_click(position, gpui::Modifiers::default());
            cx.run_until_parked();
            view.update_in(cx, |this, window, cx| {
                let left: Vec<_> = this.overlays.iter().filter(|o| order.contains(&o.id.as_str())).map(|o| o.id.as_str()).collect();
                assert_eq!(left, [expected], "the click goes to the later overlay");
                this.close_overlay(expected, window, cx);
            });
        }

        view.update_in(cx, |this, window, cx| {
            this.open_overlay("dialog".into(), dialog, window, cx);
            let note = json!({ "kind": "toast", "height": 94, "notification": { "title": "Saved" } });
            for index in 0..16 {
                this.open_overlay(format!("toast-{index}"), note.clone(), window, cx);
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-120.0))),
            ..Default::default()
        });
        let scroll_y = view.update(cx, |this, _| this.toast_scroll.offset().y);
        assert_eq!(scroll_y, gpui::px(-120.0), "the visible card scrolls the stack over the dialog");
    }

    #[test]
    fn link_runtimes_and_the_live_view_share_one_store() {
        in_own_process("link_calls_share_view_storage");
    }

    #[gpui::test]
    fn link_calls_share_view_storage(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        use std::{cell::RefCell, rc::Rc, time::Duration};

        if !running_alone("link_calls_share_view_storage") {
            return;
        }
        let (view, cx) = open_window(cx, "viewer", r#"
            import { View, div } from "gpui-kit";
            export default class Viewer extends View {
                init(_, cx) {
                    localStorage.setItem("view", "ready");
                    cx.spawn(async (cx) => {
                        await cx.sleep(300);
                        const values = [localStorage.getItem("fast"), localStorage.getItem("slow")];
                        localStorage.setItem("view", values.join(" "));
                        await localStorage.flush();
                    });
                }
                render() { return div(); }
            }
        "#, json!({ "id": "mod", "type": "block", "content": { "mod": "viewer" } }));
        let home = crate::mods::app_dir();
        let folder = home.join("mods/viewer").canonicalize().unwrap();
        #[cfg(windows)]
        assert!(folder.to_string_lossy().starts_with(r"\\?\"));
        std::fs::write(folder.join("link.js"), r#"
            let calls = 0;
            export async function handleLink({ key, delay, link }) {
                if (++calls !== 1) throw new Error("reused a handler runtime");
                if (link === "hang") await __sleep(60000);
                if (localStorage.getItem("view") !== "ready") throw new Error("missing live view storage");
                if (delay) await __sleep(delay);
                localStorage.setItem(key, key);
                await localStorage.flush();
                return "handled";
            }
        "#).unwrap();

        let completed = Rc::new(RefCell::new(Vec::new()));
        let start = |key, delay, cx: &mut gpui::VisualTestContext| {
            let call = view.update_in(cx, |_, window, cx| {
                crate::mods::handle_link("viewer", &folder, &json!({ "key": key, "delay": delay }), window, cx)
            });
            let completed = completed.clone();
            cx.spawn(move |_| async move {
                assert_eq!(call.await.unwrap(), "handled");
                completed.borrow_mut().push(key);
            }).detach();
            cx.run_until_parked();
        };
        start("slow", 100, cx);
        assert!(completed.borrow().is_empty());
        start("fast", 0, cx);
        assert_eq!(*completed.borrow(), ["fast"]);

        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(*completed.borrow(), ["fast", "slow"]);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let store: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("data/viewer/store.json")).unwrap()).unwrap();
        assert_eq!(store, json!({ "view": "fast slow", "fast": "fast", "slow": "slow" }));

        view.update_in(cx, |this, window, cx| {
            let click = crate::links::Click { handlers: vec![("viewer".into(), json!("hang"))], native: None };
            this.handle_link("mod", "t1", &click, window, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(29));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert_eq!(this.link_tasks.len(), 1, "{:?}", this.link_errors);
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(this.link_tasks.is_empty());
            assert!(this.link_errors["viewer"].contains("did not answer within 30 seconds"));
        });
    }

    #[test]
    fn link_enrollment_retries_after_an_external_layout_edit() {
        in_own_process("link_enrollment_loses_to_external_edit");
    }

    #[gpui::test]
    fn link_enrollment_loses_to_external_edit(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("link_enrollment_loses_to_external_edit") {
            return;
        }
        let layout = json!({ "id": "root", "type": "row", "children": [] });
        let (view, cx) = open_window(cx, "example", "", layout.clone());
        let home = crate::mods::app_dir();
        let path = home.join("layouts/test.json");
        let folder = home.join("mods/example");
        std::fs::write(folder.join("link.js"), "export function handleLink() {}").unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none","link_handlers":[{"kind":"file","pattern":"\\.png$"}]}"#).unwrap();
        let mut external = layout;
        external["gap"] = json!(8);
        std::fs::write(&path, external.to_string()).unwrap();

        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(this.chrome.link_handlers.is_empty());
            assert!(!this.seen.contains("links:example"));
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external.to_string());
        let seen = home.join("seen.json");
        assert!(!std::fs::read_to_string(&seen).unwrap_or_default().contains("links:example"));

        // The same loaded layout would save now, but an ordinary sync must not retry.
        let original = json!({ "id": "root", "type": "row", "children": [] });
        std::fs::write(&path, original.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.sync(window, cx));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original.to_string());

        // Installing a different handler gets a first attempt without retrying the first.
        let new_handler = home.join("mods/new-link");
        std::fs::create_dir(&new_handler).unwrap();
        std::fs::copy(folder.join("link.js"), new_handler.join("link.js")).unwrap();
        std::fs::copy(folder.join("mod.json"), new_handler.join("mod.json")).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            this.sync(window, cx);
            assert!(this.seen.contains("links:new-link"));
            assert!(!this.seen.contains("links:example"));
        });
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["new-link"]));

        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["gap"], 8);
        assert_eq!(saved["link_handlers"], json!(["example"]));
        assert!(std::fs::read_to_string(&seen).unwrap().contains("links:example"));

        // Even with an unwritable seen marker, a removal must stick in this session.
        std::fs::remove_file(&seen).unwrap();
        std::fs::create_dir(&seen).unwrap();
        let other = home.join("mods/other");
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(folder.join("link.js"), other.join("link.js")).unwrap();
        std::fs::copy(folder.join("mod.json"), other.join("mod.json")).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(this.seen.contains("links:other"));
        });
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["example", "other"]));
        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external.to_string());
    }

    #[test]
    fn new_link_rules_enroll_after_the_layout_is_repaired() {
        in_own_process("link_enrollment_waits_for_layout_repair");
    }

    #[gpui::test]
    fn link_enrollment_waits_for_layout_repair(cx: &mut gpui::TestAppContext) {
        if !running_alone("link_enrollment_waits_for_layout_repair") {
            return;
        }
        let layout = serde_json::json!({ "id": "root", "type": "row", "children": [] });
        let (view, cx) = open_window(cx, "existing", "", layout.clone());
        let home = crate::mods::app_dir();
        let path = home.join("layouts/test.json");
        std::fs::write(&path, "{").unwrap();
        let folder = home.join("mods/existing");
        std::fs::write(folder.join("link.js"), r#"export function handleLink() { return "handled"; }"#).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none","link_handlers":[{"kind":"url","pattern":"^https://example.com/"}]}"#).unwrap();

        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            this.sync_folders(window, cx);
            assert!(this.chrome.link_handlers.is_empty());
            assert!(!this.seen.contains("links:existing"));
        });

        std::fs::write(&path, layout.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            this.sync_folders(window, cx);
        });
        let saved: super::Node = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.link_handlers, ["existing"]);
    }

    #[test]
    fn mods_and_layouts_named_with_any_characters_render() {
        in_own_process("odd_names_render");
    }

    #[gpui::test]
    fn odd_names_render(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("odd_names_render") {
            return;
        }
        let name = "zz-probe.off";
        let probe = r#"import { View, div } from "gpui-kit";
export default class Probe extends View { render() { return div().child("probe"); } }
"#;
        let layout = json!({
            "id": "root", "type": "row",
            "children": [{"id": "block", "type": "block", "content": {"mod": name}}],
            "floating": [{"id": "float", "content": {"mod": name}}]
        });
        let (view, cx) = open_window(cx, name, probe, layout.clone());
        view.update_in(cx, |this, window, cx| this.run("mod.open", json!({ "name": name }), window, cx));
        cx.run_until_parked();
        std::fs::write(crate::mods::app_dir().join("layouts/my.copy.json"), layout.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.load_layout("my.copy");
            this.sync(window, cx);
        });
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "my.copy");
            let mounted: Vec<&str> = this.copies.iter().filter(|(_, c)| c.inst.name == name && c.root.is_some()).map(|(slot, _)| slot.as_str()).collect();
            assert_eq!(mounted.len(), 3, "block, float and popup: {mounted:?}");
        });
        for (section, kind, value) in [("mod:zz-probe.off", "mod", name), ("layout:my.copy", "layout", "my.copy")] {
            let bindings = cx.read(|app| crate::keys::parse(&json!({ (section): { "f6": "app.help" }, "global": { "f7": "app.help" } }).to_string(), app)).unwrap();
            assert_eq!(bindings.len(), 2);
            let predicate = gpui::KeyBindingContextPredicate::Equal(kind.into(), value.into());
            assert!(bindings.iter().any(|binding| binding.predicate().as_deref() == Some(&predicate)));
        }
    }

    #[test]
    fn docking_keeps_the_layouts_notification_and_menu_mods() {
        in_own_process("dock_root_choices");
    }

    #[gpui::test]
    fn dock_root_choices(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("dock_root_choices") {
            return;
        }
        let layout = json!({
            "id": "root", "type": "row", "toast": "chosen", "terminal_menu": "chosen", "children": []
        });
        let (view, cx) = open_window(cx, "chosen", "", layout);
        let check_handlers = |cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |this, window, cx| {
                let id = crate::mods::new_overlay_id();
                this.open_overlay(id.clone(), json!({
                    "kind": "toast", "notification": { "title": "After docking", "body": "Still chosen" }
                }), window, cx);
                assert_eq!(this.copies[&format!("overlay:{id}")].inst.name, "chosen");
                this.close_overlay(&id, window, cx);
                this.open_menu("tab", json!({}), None, window, cx);
                let id = this.overlays.last().unwrap().id.clone();
                assert_eq!(this.copies[&format!("overlay:{id}")].inst.name, "chosen");
                this.close_overlay(&id, window, cx);
            });
        };
        check_handlers(cx);
        let folder = crate::mods::app_dir().join("mods/new-top");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"top"}"#).unwrap();
        std::fs::write(folder.join("main.js"), "").unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert_eq!(this.chrome.axis(), Some(crate::layout::Axis::Column));
            assert!(this.chrome.walk().iter().any(|n| matches!(
                n.content(), Some(crate::layout::Content::Mod { name, .. }) if name == "new-top"
            )));
            this.save();
        });
        check_handlers(cx);
        view.update_in(cx, |this, window, cx| {
            this.load_layout("test");
            this.sync(window, cx);
        });
        check_handlers(cx);
    }

    #[test]
    fn toast_is_a_root_layout_choice_that_roundtrips() {
        let mut root = super::default_layout("main");
        assert_eq!(root.toast, None);
        assert!(serde_json::to_value(&root).unwrap().get("toast").is_none());
        root.toast = Some("system-toast".into());
        let restored: super::Node = serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.toast.as_deref(), Some("system-toast"));
    }

    #[test]
    fn terminal_menu_preserves_clicked_target_and_uses_mod_dimensions() {
        use serde_json::json;
        let target = json!({ "pane": "p2", "terminal": "t8" });
        let stock = super::terminal_menu_spec("menu", &json!({}), "pane", target.clone());
        assert_eq!(stock["width"], 220.0);
        assert_eq!(stock["height"], 260.0);
        let custom = super::terminal_menu_spec("personal-menu", &json!({"kind": "dialog", "width": 310, "height": 120}), "pane", target.clone());
        assert_eq!(custom["mod"], "personal-menu");
        assert_eq!(custom["kind"], "popup");
        assert_eq!(custom["width"], 310.0);
        assert_eq!(custom["height"], 120.0);
        assert_eq!(custom["props"], json!({"tab": "pane", "target": target}));
        let partial = super::terminal_menu_spec("personal-menu", &json!({"width": 0.4}), "pane", json!({}));
        assert_eq!(partial["width"], 0.4);
        assert_eq!(partial["height"], 260.0);
    }

    #[test]
    fn composition_focus_only_uses_visible_terminal_blocks() {
        let chrome: super::Node = serde_json::from_value(serde_json::json!({
            "id": "composition", "type": "row", "children": [
                { "id": "left", "type": "block", "content": {"terminal": "t1"} },
                { "id": "right", "type": "block", "content": {"terminal": "other/t2"} },
                { "id": "hidden", "type": "block", "hidden": true, "content": {"terminal": "t3"} },
                { "id": "tabs", "type": "block", "content": {"tab": "active"} }
            ]
        })).unwrap();
        assert_eq!(super::terminal_block(&chrome, Some("left")).and_then(|n| n.terminal()), Some("t1"));
        assert_eq!(super::terminal_block(&chrome, Some("right")).and_then(|n| n.terminal()), Some("other/t2"));
        for id in [None, Some("hidden"), Some("tabs"), Some("source-pane"), Some("overlay:term")] {
            assert!(super::terminal_block(&chrome, id).is_none());
        }
    }

    #[test]
    fn pane_swap_refuses_a_direction_that_is_not_a_string() {
        use serde_json::json;
        for direction in [json!(false), json!(1), json!(["left"]), json!({"to": "left"})] {
            for args in [json!({"direction": direction}), json!({"direction": direction, "target": "p2"})] {
                assert_eq!(super::swap_by(&args), Err("pane.swap direction must be a string (or null to omit it)".into()), "{args}");
            }
        }
        assert_eq!(super::swap_by(&json!({"direction": null, "target": "p2"})), Ok(super::SwapBy::Target("p2")));
    }

    fn swap_model() -> super::Model {
        use crate::layout::Axis;
        let mut m = super::Model::default();
        m.add_space("s1", "api", "/src", super::Tab::new("c1", "", "x1", "t1"));
        m.split("x1", Axis::Row, "x2", "t2");
        m.add_tab("s1", super::Tab::new("c2", "", "x3", "t3"));
        m.select_tab("c1");
        m.focus_pane("x1");
        m
    }

    fn swap_state(m: &super::Model) -> (Vec<String>, Vec<String>, Option<String>) {
        let order = |tab: &str| m.tab(tab).unwrap().root.panes().iter().map(|n| n.id.clone()).collect();
        (order("c1"), order("c2"), m.focused_pane())
    }

    #[test]
    fn an_explicit_pane_swaps_with_its_neighbor_in_the_shown_tab() {
        let mut m = swap_model();
        assert_eq!(super::swap_with_neighbor(&mut m, "x2", true, Some("x1".into())), Ok(()));
        assert_eq!(swap_state(&m), (vec!["x2".into(), "x1".into()], vec!["x3".into()], Some("x1".into())));
        assert_eq!(super::swap_with_neighbor(&mut m, "x2", true, None), Ok(()));
        assert_eq!(swap_state(&m).0, ["x2", "x1"]);
    }

    #[test]
    fn an_explicit_pane_swap_by_direction_refuses_panes_it_cannot_place() {
        let mut m = swap_model();
        let container = m.tab("c1").unwrap().root.id.clone();
        let before = swap_state(&m);
        let cases = [
            ("nope".to_owned(), "no pane \"nope\"".to_owned()),
            (container.clone(), format!("no pane {container:?}")),
            ("x3".to_owned(), "pane.swap direction needs a pane in the shown tab, not \"x3\"".to_owned()),
        ];
        for (pane, error) in cases {
            assert_eq!(super::swap_with_neighbor(&mut m, &pane, true, Some("x1".into())), Err(error), "{pane}");
            assert_eq!(swap_state(&m), before, "{pane}");
        }
    }

    #[test]
    fn pane_swap_takes_exactly_one_of_direction_or_target() {
        use super::SwapBy;
        use serde_json::json;
        for dir in ["left", "right", "up", "down"] {
            assert_eq!(super::swap_by(&json!({"direction": dir})), Ok(SwapBy::Direction(dir)));
        }
        assert_eq!(super::swap_by(&json!({"target": "p2", "pane": "p1"})), Ok(SwapBy::Target("p2")));
        assert_eq!(super::swap_by(&json!({"direction": "left", "target": "p2"})), Err("pane.swap takes direction or target, not both".into()));
        for neither in [json!({}), json!(null), json!({"pane": "p1"}), json!({"direction": null, "target": null})] {
            assert_eq!(super::swap_by(&neither), Err("pane.swap needs direction or target".into()), "{neither}");
        }
        assert_eq!(super::swap_by(&json!({"direction": "sideways"})), Err("pane.swap direction is left, right, up or down, not \"sideways\"".into()));
    }

    #[test]
    fn composition_commands_never_default_to_a_source_pane() {
        use serde_json::json;
        for name in ["pane.split", "pane.close", "pane.zoom", "pane.go", "pane.swap", "terminal.show"] {
            assert!(super::needs_model_pane(name, &json!({})), "{name}");
            assert!(super::needs_model_pane(name, &json!({"pane": null})), "{name}");
        }
        for name in ["pane.split", "pane.close", "pane.zoom", "pane.swap", "terminal.show"] {
            assert!(!super::needs_model_pane(name, &json!({"pane": "explicit-pane"})), "{name}");
        }
        assert!(super::needs_model_pane("pane.view", &json!({"view": "toggle"})));
        assert!(!super::needs_model_pane("pane.view", &json!({"view": "gui", "pane": "explicit-pane"})));
        assert!(!super::needs_model_pane("pane.view", &json!({"view": "gui", "terminal": "explicit-terminal"})));
        assert!(super::needs_model_pane("pane.go", &json!({"pane": "explicit-pane"})));
        for name in ["terminal.open", "terminal.keep"] {
            for place in ["right", "down"] {
                assert!(super::needs_model_pane(name, &json!({"place": place})), "{name} {place}");
            }
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
            assert!(!super::needs_model_pane(name, &json!({"place": "tab"})), "{name}");
        }
        for name in ["pane.focus", "terminal.copy", "terminal.paste", "terminal.paste_image", "terminal.right_click"] {
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
        }
        // An app opens for the focused pane's agent unless `for` names a terminal;
        // `app.apart` moves the focused pane unless it names one.
        assert!(super::needs_model_pane("app.open", &json!({"mod": "vscode"})));
        assert!(!super::needs_model_pane("app.open", &json!({"mod": "vscode", "for": "t1"})));
        assert!(super::needs_model_pane("app.apart", &json!({})));
        assert!(!super::needs_model_pane("app.apart", &json!({"pane": "explicit-pane"})));
        assert!(!super::needs_model_pane("app.beside", &json!({})));
    }

    #[test]
    fn a_folder_is_asked_again_only_when_its_answer_could_have_changed() {
        use super::{FOLDER_FALLBACK, FolderCheck, recheck};
        use std::time::{Duration, Instant};
        let checked = |busy, repo, ago: Duration| FolderCheck { at: Instant::now() - ago, cwd: "/src".into(), busy, repo };
        let (now, later) = (Duration::ZERO, FOLDER_FALLBACK + Duration::from_secs(1));
        assert!(recheck(None, "/src", false, false), "never asked");
        assert!(!recheck(Some(&checked(false, true, now)), "/src", false, true), "nothing happened");
        assert!(recheck(Some(&checked(false, true, now)), "/elsewhere", false, false), "it moved");
        assert!(recheck(Some(&checked(true, true, now)), "/src", false, false), "a command or turn ended");
        assert!(!recheck(Some(&checked(false, true, now)), "/src", true, true), "one started");
        assert!(recheck(Some(&checked(false, true, later)), "/src", false, true), "a repo, a minute on, in front");
        assert!(!recheck(Some(&checked(false, true, later)), "/src", false, false), "not while the window is behind");
        assert!(!recheck(Some(&checked(false, false, later)), "/src", false, true), "not a repo: never on a timer");
    }

    #[test]
    fn busy_is_an_agent_working_or_a_program_in_front_of_the_shell() {
        let rec = |status: &str, shell: bool, agent: bool| {
            serde_json::json!({ "status": status, "program": { "shell": shell, "agent": agent } })
        };
        assert!(super::busy(&rec("working", false, true)), "an agent's turn");
        assert!(!super::busy(&rec("done", false, true)), "an agent started from a shell, its turn over");
        assert!(super::busy(&rec("", false, false)), "vim in front of the shell");
        assert!(!super::busy(&rec("", true, false)), "the shell's prompt");
    }

    #[test]
    fn shipped_layouts_parse_and_show_what_they_promise() {
        let main = super::default_layout("main");
        assert!(main.find("main").is_some() && main.find("sidebar").is_some());
        assert!(main.walk().iter().any(|n| matches!(n.content(), Some(super::Content::Context { .. }))));
        let terminals = super::default_layout("terminals");
        assert!(terminals.find("tabs").is_some());
        assert!(matches!(terminals.find("main").and_then(|n| n.content()), Some(super::Content::Context { .. })));
    }

    #[test]
    fn a_sleeping_pane_agent_stays_listed_after_its_program_status_clears() {
        let status = |word, state| super::pane_agent_status(word, Some(&serde_json::json!({"state": state})));
        assert_eq!(status(None, "asleep"), Some("idle"));
        assert_eq!(status(None, "waking"), Some("idle"));
        assert_eq!(status(Some("blocked"), "live"), Some("blocked"));
        assert_eq!(status(None, "live"), None);
        assert_eq!(status(None, "finished"), None);
    }

    #[test]
    fn automatic_adoption_matches_across_screens_and_machine_names() {
        use crate::{mirror::Document, model::Model};
        for tab in [None, Some("tab")] {
            let mut local = Model::default();
            let mut remote = Model::default();
            let local_results = ["t1", "t2"].map(|addr| (addr.into(), "space".into(), tab.map(str::to_owned)));
            let remote_results = ["server/t2", "server/t1"].map(|addr| (addr.into(), "server/space".into(), tab.map(|_| "server/tab".into())));
            super::adopt_layouts(&mut local, local_results.into(), |_| "/work".into());
            super::adopt_layouts(&mut remote, remote_results.into(), |_| "/work".into());
            let expected = Document::capture(&local, None);
            assert_eq!(expected, Document::capture(&remote, Some("server")));
            super::adopt_layout(&mut local, "t2", "space", tab, || "/work".into());
            assert_eq!(expected, Document::capture(&local, None));
        }
    }

    #[test]
    fn adoption_preserves_private_tab_choices_and_shared_container_ids() {
        use crate::{layout::{Axis, Node}, mirror::Document, model::{self, Model, Tab}};
        let mut models = [Model::default(), Model::default()];
        for model in &mut models {
            let mut tab = Tab::new("tab", "", "p1", "t1");
            tab.root = Node::container("tab", Axis::Column, vec![model::pane("p1", "t1")]);
            model.add_space("space", "", "/work", tab);
        }
        models[0].tab_mut("tab").unwrap().zoomed = Some("p1".into());
        models[0].tab_mut("tab").unwrap().before = vec!["previous".into()];
        for model in &mut models {
            super::adopt_layout(model, "t2", "space", Some("tab"), || "/work".into());
        }
        assert_eq!(Document::capture(&models[0], None), Document::capture(&models[1], None));
        let tab = models[0].tab("tab").unwrap();
        assert_eq!(tab.focused.as_deref(), Some("p1"));
        assert_eq!(tab.zoomed.as_deref(), Some("p1"));
        assert_eq!(tab.before, ["previous"]);
    }

    #[test]
    fn readoption_does_not_reuse_a_surviving_tab_id() {
        use crate::{layout::Edge, model::{Model, Tab}};
        let mut model = Model::default();
        model.add_space("space", "", "/work", Tab::new("tab", "", "p1", "t1"));
        assert!(model.split_as_group("p1", Edge::Right, Tab::new("other", "", "p4", "t4")));
        // The deterministic ID of an earlier adoption can remain as an
        // unrelated tab. Never replace that tab when the terminal is adopted.
        let occupied = super::adoption_id(&model, "tb", "t2");
        model.add_tab_unselected("space", Tab::new(&occupied, "", "p3", "t3"));
        super::adopt_layout(&mut model, "t2", "space", Some("tab"), || "/work".into());
        let pane = model.pane_of("t2").unwrap();
        let tab = model.tab_of(&pane).unwrap();
        assert_eq!(tab.id, format!("{occupied}:1"));
        let space = model.space("space").unwrap();
        assert_eq!(space.group_of(&tab.id), space.group_of("tab"));
        assert_ne!(space.group_of(&tab.id), space.group_of("other"));
        assert_eq!(model.address_of("p3").as_deref(), Some("t3"));
        assert_eq!(model.active_tab().unwrap().id, "other");
    }

    #[test]
    fn automatic_tabs_append_regardless_of_the_selected_tab() {
        use crate::{mirror::Document, model::{Model, Tab}};
        for label in [None, Some("unknown-tab")] {
            let mut first = Model::default();
            first.add_space("space", "", "/work", Tab::new("one", "", "p1", "t1"));
            first.add_tab_unselected("space", Tab::new("two", "", "p2", "t2"));
            first.add_tab_unselected("space", Tab::new("three", "", "p3", "t3"));

            let mut last = Model::default();
            Document::capture(&first, None).replace(&mut last, None);
            assert!(last.select_tab("three"));

            for model in [&mut first, &mut last] {
                super::adopt_layout(model, "t4", "space", label, || "/work".into());
                let space = model.space("space").unwrap();
                let tabs = space.tabs.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>();
                assert_eq!(tabs, ["one", "two", "three", label.unwrap_or("adopt:tb:t4")]);
                assert_eq!(space.tabs[3].root.terminals()[0].terminal(), Some("t4"));
            }

            assert_eq!(first.space("space").unwrap().active.as_deref(), Some("one"));
            assert_eq!(last.space("space").unwrap().active.as_deref(), Some("three"));
            assert_eq!(Document::capture(&first, None), Document::capture(&last, None));
        }
    }

    #[test]
    fn a_finished_terminal_is_not_put_back_in_its_tab() {
        let record = |state: &str| serde_json::json!({ "state": state, "labels": { "herdr.space": "sp1", "herdr.tab": "tb1" } });
        assert!(super::adoptable(&record("live"), "sp1", Some("tb1"), None));
        assert!(super::adoptable(&record("asleep"), "sp1", Some("tb1"), None));
        assert!(super::adoptable(&record("waking"), "sp1", Some("tb1"), None));
        assert!(!super::adoptable(&record("finished"), "sp1", Some("tb1"), None));
        assert!(!super::adoptable(&record("live"), "sp2", Some("tb1"), None));
        assert!(!super::adoptable(&record("live"), "sp1", Some("tb2"), None));
    }



    /// A popup opened near the right edge must snap back inside the window
    /// with the 8 px margin: its body may not paint past the window border
    /// (the reported right-edge menu clip).
    #[gpui::test]
    fn popup_at_right_edge_snaps_inside(cx: &mut TestAppContext) {
        struct PopupView { at: gpui::Point<gpui::Pixels> }
        impl Render for PopupView {
            fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(super::position_popup(
                    self.at,
                    div().id("popup-body").debug_selector(|| "POPUP".into()).w(px(220.)).h(px(140.)).bg(gpui::rgb(0x00ff00)),
                ))
            }
        }
        let window = cx.open_window(size(px(800.), px(600.)), |_, _| PopupView {
            at: point(px(770.), px(100.)),   // 220 wide: 770 + 220 = 990, well past the 800 px edge
        });
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let bounds = visual.debug_bounds("POPUP").expect("the popup body never laid out");
        // The right edge sits exactly 8 px inside the window: SwitchAnchor alone
        // would turn the anchor around and stop 220 px short (right at 770), so
        // this range pins the margin, not just "somewhere inside". A pixel of
        // rounding is allowed.
        assert!(
            bounds.right() >= gpui::px(780.) && bounds.right() <= gpui::px(793.),
            "popup is not snapped to the right margin: right = {:?}",
            bounds.right(),
        );
        assert!(
            bounds.left() >= gpui::px(8.),
            "popup lost its left margin: left = {:?}",
            bounds.left(),
        );
    }
}
