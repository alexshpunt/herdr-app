//! The test surface (LPT-2304, `docs/test-surface.md`): structured input and
//! read-back for isolated test Apps, so native checks need neither the OS
//! cursor and keyboard nor the shared desktop.
//!
//! The commands (`commands::TEST_COMMANDS`) exist only when the App was started
//! with `HERDR_TEST_INPUT=1`. Without it `herdr-app do` refuses them, `commands`
//! does not list them and `status` has no test fields. The gate is read once.
//!
//! Input goes through `Window::dispatch_event`, the call the platform's own input
//! callback makes for every OS message, so a click here and a posted click reach
//! the same handlers. It runs in the control loop outside the view's update, so
//! handlers may update the view freely.

use crate::commands::{self, Command};
use crate::test_tree::{self, Selector};
use gpui::{
    AsyncWindowContext, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, PlatformInput, Pixels, Point, ScrollDelta,
    ScrollEvent, ScrollSource, TouchPhase, Window, point, px,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The environment variable that opens the gate; only the value `1` does.
pub const GATE: &str = "HERDR_TEST_INPUT";

/// Render scales the fixture can take: (DPI, `HERDR_TEST_SCALE_FACTOR` value).
/// The same table as `vendor/gpui-pre-windows/src/fixture_scale.rs`.
const SCALES: [(u32, &str); 4] = [(96, "1.0"), (120, "1.25"), (144, "1.5"), (168, "1.75")];

/// The longest wait a command may add after its events.
const MAX_SETTLE_MS: u64 = 5000;
/// How long to wait for a frame after an event before going on.
const FRAME_WAIT: Duration = Duration::from_millis(250);
/// How long a resize or a scale switch may take.
const CHANGE_WAIT: Duration = Duration::from_secs(3);

fn gate_value(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Whether this App was started with `HERDR_TEST_INPUT=1`.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| gate_value(std::env::var(GATE).ok().as_deref()))
}

/// The error a test command gets when it cannot run, or None when it may.
pub fn refusal(name: &str, gate_open: bool, from_control: bool) -> Option<String> {
    if !gate_open {
        return Some(format!(
            "{name} is a test command: start this App with {GATE}=1 to use it"
        ));
    }
    (!from_control).then(|| {
        format!("{name} runs only through `herdr-app do`, not from keys or mods")
    })
}

/// The test command a control request names, if it names one.
pub fn claimed(cmd: &Value) -> Option<&'static Command> {
    commands::find_test(cmd.get("do")?.as_str()?)
}

// ---- parsing ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    fn gpui(self) -> MouseButton {
        match self {
            Button::Left => MouseButton::Left,
            Button::Right => MouseButton::Right,
            Button::Middle => MouseButton::Middle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move,
    Down,
    Up,
    Click,
    Dblclick,
    Wheel,
    Drag,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pointer {
    pub action: Action,
    pub x: f64,
    pub y: f64,
    pub button: Button,
    pub modifiers: Modifiers,
    /// The wheel's change: lines, or pixels when `pixels`.
    pub dx: f64,
    pub dy: f64,
    pub pixels: bool,
    pub to: Option<(f64, f64)>,
    pub steps: u32,
    pub settle_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Keys {
    pub strokes: Vec<Keystroke>,
    pub settle_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    Pointer(Pointer),
    Key(Keys),
    Resize { width: u32, height: u32 },
    State,
    Scale { dpi: u32 },
    Tree { role: Option<String> },
    Find(Selector),
    /// `ui.click` and `ui.hover`: a pointer action at the center of the element found.
    Act { selector: Selector, pointer: Pointer },
    Wait { selector: Selector, until: Until, timeout_ms: u64 },
    /// `ui.notify`: the notification a mod's `notify()` would send.
    Notify { notification: Value },
}

/// What `ui.wait` waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Present,
    Absent,
    /// Present, with the same bounds for `STABLE_MS`.
    Stable,
}

/// How long an element's bounds must hold for `ui.wait` with `until: stable`.
const STABLE_MS: u64 = 100;
/// How often `ui.wait` looks at the tree.
const WAIT_POLL: Duration = Duration::from_millis(20);
const DEFAULT_WAIT_MS: u64 = 3000;
pub(crate) const MAX_WAIT_MS: u64 = 30_000;

fn selector(args: &Value, name: &str) -> Result<Selector, String> {
    let nth = match number(args, "nth")? {
        None => None,
        Some(n) if n.fract() == 0.0 && (0.0..=100_000.0).contains(&n) => Some(n as usize),
        Some(_) => return Err("nth must be a whole number from 0".into()),
    };
    let found = Selector {
        id: text(args, "id")?.map(str::to_owned),
        label: text(args, "label")?.map(str::to_owned),
        contains: text(args, "contains")?.map(str::to_owned),
        role: text(args, "role")?.map(test_tree::snake_role),
        nth,
    };
    if found.id.is_none() && found.label.is_none() && found.contains.is_none() && found.role.is_none() {
        return Err(format!("{name} needs one of id, label, contains or role"));
    }
    Ok(found)
}

fn number(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| format!("{key} must be a number")),
    }
}

fn required_number(args: &Value, key: &str) -> Result<f64, String> {
    number(args, key)?.ok_or_else(|| format!("needs {key}"))
}

fn text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn settle(args: &Value) -> Result<u64, String> {
    match number(args, "settle_ms")? {
        None => Ok(0),
        Some(ms) if (0.0..=MAX_SETTLE_MS as f64).contains(&ms) && ms.fract() == 0.0 => Ok(ms as u64),
        Some(_) => Err(format!("settle_ms must be a whole number from 0 to {MAX_SETTLE_MS}")),
    }
}

fn pair(args: &Value, key: &str) -> Result<Option<(f64, f64)>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(_)) => {
            let value = &args[key];
            let x = required_number(value, "x").map_err(|e| format!("{key}: {e}"))?;
            let y = required_number(value, "y").map_err(|e| format!("{key}: {e}"))?;
            Ok(Some((x, y)))
        }
        Some(_) => Err(format!("{key} must be an object {{x, y}}")),
    }
}

fn button_arg(args: &Value, name: &str) -> Result<Button, String> {
    match text(args, "button").map_err(|e| format!("{name}: {e}"))?.unwrap_or("left") {
        "left" => Ok(Button::Left),
        "right" => Ok(Button::Right),
        "middle" => Ok(Button::Middle),
        other => Err(format!("{name}: unknown button {other:?}; use left, right or middle")),
    }
}

fn flag(args: &Value, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(on)) => Ok(*on),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

fn modifiers(args: &Value) -> Result<Modifiers, String> {
    let names: Vec<String> = match args.get("modifiers") {
        None | Some(Value::Null) => return Ok(Modifiers::default()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|m| m.as_str().map(str::to_owned).ok_or("modifiers must be strings"))
            .collect::<Result<_, _>>()?,
        Some(Value::String(list)) => list
            .split(|c: char| c == ',' || c == '+' || c == '-' || c.is_whitespace())
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(_) => return Err("modifiers must be a list of ctrl, shift, alt, win".into()),
    };
    let mut out = Modifiers::default();
    for name in names {
        match name.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => out.control = true,
            "shift" => out.shift = true,
            "alt" => out.alt = true,
            "win" | "cmd" | "super" | "platform" => out.platform = true,
            other => return Err(format!("unknown modifier {other:?}; use ctrl, shift, alt or win")),
        }
    }
    Ok(out)
}

fn host_os() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

/// One keystroke per typed character, with the character as its text.
fn text_strokes(text: &str) -> Vec<Keystroke> {
    text.chars()
        .map(|c| {
            let key = match c {
                ' ' => "space".to_owned(),
                '\n' => "enter".to_owned(),
                '\t' => "tab".to_owned(),
                c => c.to_lowercase().collect(),
            };
            Keystroke {
                modifiers: Modifiers { shift: c.is_uppercase(), ..Modifiers::default() },
                key,
                key_char: Some(c.to_string()),
                ..Keystroke::default()
            }
        })
        .collect()
}

fn dpi_for(factor: f64) -> Option<u32> {
    SCALES
        .iter()
        .find(|(dpi, _)| (factor - *dpi as f64 / 96.0).abs() < 1e-6)
        .map(|(dpi, _)| *dpi)
}

/// The scale `HERDR_TEST_SCALE_FACTOR` armed at startup, as a DPI.
fn armed_dpi() -> Option<u32> {
    let value = std::env::var("HERDR_TEST_SCALE_FACTOR").ok()?;
    SCALES.iter().find(|(_, name)| *name == value).map(|(dpi, _)| *dpi)
}

fn dimension(args: &Value, key: &str) -> Result<u32, String> {
    let n = required_number(args, key)?;
    if n.fract() != 0.0 || !(64.0..=16384.0).contains(&n) {
        return Err(format!("{key} must be a whole number of pixels from 64 to 16384"));
    }
    Ok(n as u32)
}

/// Checks a command's arguments and turns them into a plan. No window is needed.
pub fn parse(name: &str, args: &Value) -> Result<Plan, String> {
    let command = commands::find_test(name).ok_or_else(|| format!("unknown test command {name:?}"))?;
    commands::validate_args(command, args)?;
    if let Some(arg) = commands::missing(command, args) {
        return Err(format!("{name} needs {arg}"));
    }
    let fail = |e: String| format!("{name}: {e}");
    match name {
        "ui.pointer" => {
            let action = match text(args, "action").map_err(fail)?.unwrap_or_default() {
                "move" => Action::Move,
                "down" => Action::Down,
                "up" => Action::Up,
                "click" => Action::Click,
                "dblclick" => Action::Dblclick,
                "wheel" => Action::Wheel,
                "drag" => Action::Drag,
                other => {
                    return Err(format!(
                        "{name}: unknown action {other:?}; use move, down, up, click, dblclick, wheel or drag"
                    ));
                }
            };
            let button = button_arg(args, name)?;
            let pixels = match text(args, "unit").map_err(fail)?.unwrap_or("lines") {
                "lines" => false,
                "pixels" => true,
                other => return Err(format!("{name}: unknown unit {other:?}; use lines or pixels")),
            };
            let dx = number(args, "dx").map_err(fail)?.unwrap_or(0.0);
            let dy = number(args, "dy").map_err(fail)?.unwrap_or(0.0);
            let to = pair(args, "to").map_err(fail)?;
            let steps = match number(args, "steps").map_err(fail)? {
                None => 8,
                Some(n) if n.fract() == 0.0 && (1.0..=200.0).contains(&n) => n as u32,
                Some(_) => return Err(format!("{name}: steps must be a whole number from 1 to 200")),
            };
            match action {
                Action::Wheel if dx == 0.0 && dy == 0.0 => {
                    return Err(format!("{name}: wheel needs dx or dy"));
                }
                Action::Drag if to.is_none() => return Err(format!("{name}: drag needs to {{x, y}}")),
                Action::Drag => {}
                _ if to.is_some() => return Err(format!("{name}: to is only for drag")),
                _ => {}
            }
            Ok(Plan::Pointer(Pointer {
                action,
                x: required_number(args, "x").map_err(fail)?,
                y: required_number(args, "y").map_err(fail)?,
                button,
                modifiers: modifiers(args).map_err(fail)?,
                dx,
                dy,
                pixels,
                to,
                steps,
                settle_ms: settle(args).map_err(fail)?,
            }))
        }
        "ui.key" => {
            let strokes = match (text(args, "keys").map_err(fail)?, text(args, "text").map_err(fail)?) {
                (Some(_), Some(_)) | (None, None) => {
                    return Err(format!("{name}: give exactly one of keys or text"));
                }
                (Some(keys), None) => {
                    let strokes = keys
                        .split_whitespace()
                        .map(|key| {
                            Keystroke::parse_with_os(key, host_os())
                                .map_err(|_| format!("{name}: unknown key {key:?}; use keys.json syntax such as enter, right or ctrl-shift-p"))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if strokes.is_empty() {
                        return Err(format!("{name}: keys is empty"));
                    }
                    if strokes.len() > 64 {
                        return Err(format!("{name}: at most 64 keys at once"));
                    }
                    strokes
                }
                (None, Some(text)) => {
                    if text.is_empty() || text.chars().count() > 1000 {
                        return Err(format!("{name}: text must have 1 to 1000 characters"));
                    }
                    text_strokes(text)
                }
            };
            Ok(Plan::Key(Keys { strokes, settle_ms: settle(args).map_err(fail)? }))
        }
        "window.resize" => Ok(Plan::Resize {
            width: dimension(args, "width").map_err(fail)?,
            height: dimension(args, "height").map_err(fail)?,
        }),
        "window.state" => Ok(Plan::State),
        "app.test_scale" => {
            let factor = match args.get("factor") {
                Some(Value::Number(n)) => n.as_f64(),
                Some(Value::String(s)) => s.trim().parse().ok(),
                _ => None,
            };
            let dpi = factor.and_then(dpi_for).ok_or_else(|| {
                format!("{name}: factor must be 1.0, 1.25, 1.5 or 1.75")
            })?;
            Ok(Plan::Scale { dpi })
        }
        "ui.tree" => Ok(Plan::Tree { role: text(args, "role").map_err(fail)?.map(test_tree::snake_role) }),
        "ui.find" => Ok(Plan::Find(selector(args, name).map_err(fail)?)),
        "ui.click" | "ui.hover" => {
            let click = name == "ui.click";
            let action = match (click, flag(args, "double").map_err(fail)?) {
                (false, _) => Action::Move,
                (true, false) => Action::Click,
                (true, true) => Action::Dblclick,
            };
            Ok(Plan::Act {
                selector: selector(args, name).map_err(fail)?,
                pointer: Pointer {
                    action,
                    x: 0.0,
                    y: 0.0,
                    button: button_arg(args, name)?,
                    modifiers: modifiers(args).map_err(fail)?,
                    dx: 0.0,
                    dy: 0.0,
                    pixels: false,
                    to: None,
                    steps: 8,
                    settle_ms: settle(args).map_err(fail)?,
                },
            })
        }
        "ui.wait" => {
            let until = match text(args, "until").map_err(fail)?.unwrap_or("present") {
                "present" => Until::Present,
                "absent" => Until::Absent,
                "stable" => Until::Stable,
                other => return Err(format!("{name}: unknown until {other:?}; use present, absent or stable")),
            };
            let timeout_ms = match number(args, "timeout_ms").map_err(fail)? {
                None => DEFAULT_WAIT_MS,
                Some(ms) if ms.fract() == 0.0 && (1.0..=MAX_WAIT_MS as f64).contains(&ms) => ms as u64,
                Some(_) => {
                    return Err(format!("{name}: timeout_ms must be a whole number from 1 to {MAX_WAIT_MS}"));
                }
            };
            let selector = selector(args, name).map_err(fail)?;
            if until == Until::Absent && selector.nth.is_some() {
                return Err(format!("{name}: nth does not apply to until absent"));
            }
            Ok(Plan::Wait { selector, until, timeout_ms })
        }
        "ui.notify" => {
            let level = text(args, "level").map_err(fail)?.unwrap_or("info");
            if !["info", "success", "warning", "error"].contains(&level) {
                return Err(format!("{name}: unknown level {level:?}; use info, success, warning or error"));
            }
            let mut notification = json!({
                "title": text(args, "title").map_err(fail)?.unwrap_or_default(),
                "body": text(args, "body").map_err(fail)?.unwrap_or_default(),
                "level": level,
            });
            if let Some(ms) = number(args, "timeout_ms").map_err(fail)? {
                if ms.fract() != 0.0 || !(1.0..=600_000.0).contains(&ms) {
                    return Err(format!("{name}: timeout_ms must be a whole number from 1 to 600000"));
                }
                notification["timeout"] = json!(ms as u64);
            }
            Ok(Plan::Notify { notification })
        }
        other => Err(format!("unknown test command {other:?}")),
    }
}

// ---- events ----------------------------------------------------------------

fn at(x: f64, y: f64, scale: f32) -> Point<Pixels> {
    point(px(x as f32 / scale), px(y as f32 / scale))
}

/// The events of one pointer action at a render scale, in the order the
/// platform would deliver them, and the button that is held after them.
/// `held` is the button held before. Coordinates are physical client pixels.
pub fn pointer_events(p: &Pointer, scale: f32, held: Option<Button>) -> (Vec<PlatformInput>, Option<Button>) {
    let mods = p.modifiers;
    let mut held = held;
    let mut out = Vec::new();
    let mouse_move = |x: f64, y: f64, held: Option<Button>| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at(x, y, scale),
            pressed_button: held.map(Button::gpui),
            modifiers: mods,
        })
    };
    let down = |x: f64, y: f64, count: usize| {
        PlatformInput::MouseDown(MouseDownEvent {
            button: p.button.gpui(),
            position: at(x, y, scale),
            modifiers: mods,
            click_count: count,
            first_mouse: false,
        })
    };
    let up = |x: f64, y: f64, count: usize| {
        PlatformInput::MouseUp(MouseUpEvent {
            button: p.button.gpui(),
            position: at(x, y, scale),
            modifiers: mods,
            click_count: count,
        })
    };
    if mods.modified() {
        out.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
            modifiers: mods,
            ..ModifiersChangedEvent::default()
        }));
    }
    let (x, y) = (p.x, p.y);
    match p.action {
        Action::Move => out.push(mouse_move(x, y, held)),
        Action::Down => {
            out.push(down(x, y, 1));
            held = Some(p.button);
        }
        Action::Up => {
            out.push(up(x, y, 1));
            held = None;
        }
        Action::Click | Action::Dblclick => {
            out.push(mouse_move(x, y, held));
            for count in 1..=if p.action == Action::Click { 1 } else { 2 } {
                out.push(down(x, y, count));
                out.push(up(x, y, count));
            }
            held = None;
        }
        Action::Wheel => {
            out.push(mouse_move(x, y, held));
            let delta = if p.pixels {
                ScrollDelta::Pixels(point(px(p.dx as f32 / scale), px(p.dy as f32 / scale)))
            } else {
                ScrollDelta::Lines(point(p.dx as f32, p.dy as f32))
            };
            out.push(PlatformInput::Scroll(ScrollEvent {
                position: at(x, y, scale),
                delta,
                modifiers: mods,
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }));
        }
        Action::Drag => {
            let (to_x, to_y) = p.to.unwrap_or((x, y));
            out.push(mouse_move(x, y, None));
            out.push(down(x, y, 1));
            let pressed = Some(p.button);
            for step in 1..=p.steps {
                let t = step as f64 / p.steps as f64;
                out.push(mouse_move(x + (to_x - x) * t, y + (to_y - y) * t, pressed));
            }
            out.push(up(to_x, to_y, 1));
            held = None;
        }
    }
    if mods.modified() {
        out.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent::default()));
    }
    (out, held)
}

/// The events of one keystroke, for a key press that is not text: the
/// chord's modifiers, the key down (and its text), the key up, the modifiers released.
fn key_events(stroke: &Keystroke) -> (Vec<PlatformInput>, bool) {
    let mut out = Vec::new();
    let modified = stroke.modifiers.modified() && !stroke.is_modifier_key();
    if modified {
        out.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
            modifiers: stroke.modifiers,
            ..ModifiersChangedEvent::default()
        }));
    }
    out.push(PlatformInput::KeyDown(KeyDownEvent {
        keystroke: stroke.clone(),
        is_held: false,
        prefer_character_input: false,
    }));
    out.push(PlatformInput::KeyUp(KeyUpEvent { keystroke: stroke.clone() }));
    if modified {
        out.push(PlatformInput::ModifiersChanged(ModifiersChangedEvent::default()));
    }
    (out, modified)
}

// ---- running ---------------------------------------------------------------

thread_local! {
    /// The button a `down` left held, for the moves and the `up` after it.
    static HELD: Cell<Option<Button>> = const { Cell::new(None) };
}

fn round2(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

/// The window as `window.state` reports it.
pub fn window_state(window: &Window) -> Value {
    let scale = window.scale_factor();
    let size = window.viewport_size();
    let (w, h) = (size.width.as_f32(), size.height.as_f32());
    json!({
        "client": { "width": (w * scale).round() as u32, "height": (h * scale).round() as u32 },
        "logical": { "width": round2(w), "height": round2(h) },
        "scale": round2(scale),
        "dpi": (scale * 96.0).round() as u32,
        "scale_override_armed": armed_dpi().is_some(),
        "maximized": window.is_maximized(),
        "fullscreen": window.is_fullscreen(),
        "minimized": minimized(window),
        "active": window.is_window_active(),
    })
}

/// What `status` adds when the gate is open: the render scale, the sidebar's
/// width, its view and the theme. `sidebar` is the node's measured logical
/// bounds width and its layout size, when the shown layout has one.
pub fn extend_status(status: &mut Value, window: &Window, sidebar: Option<(f32, Value, bool)>, view: Option<Value>, theme: (String, bool)) {
    let scale = window.scale_factor();
    status["test_input"] = json!(true);
    status["render_scale"] = json!(round2(scale));
    status["sidebar"] = match sidebar {
        Some((width, size, hidden)) => json!({
            "width": round2(width),
            "frame_px": (width * scale).round() as u32,
            "size": size,
            "hidden": hidden,
        }),
        None => Value::Null,
    };
    status["sidebar_view"] = view.unwrap_or(Value::Null);
    status["theme"] = json!({ "name": theme.0, "dark": theme.1 });
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as windows_sys::Win32::Foundation::HWND),
        _ => None,
    }
}

#[cfg(windows)]
fn minimized(window: &Window) -> Value {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
    match hwnd(window) {
        Some(h) => json!(unsafe { IsIconic(h) } != 0),
        None => Value::Null,
    }
}

#[cfg(not(windows))]
fn minimized(_: &Window) -> Value {
    Value::Null
}

/// Waits until the window has drawn a frame after what was just dispatched, or a moment passes.
async fn next_frame(cx: &mut AsyncWindowContext) {
    let drawn = Rc::new(Cell::new(false));
    let flag = drawn.clone();
    if cx.update(|window, _| window.on_next_frame(move |_, _| flag.set(true))).is_err() {
        return;
    }
    let started = Instant::now();
    while !drawn.get() && started.elapsed() < FRAME_WAIT {
        cx.background_executor().timer(Duration::from_millis(2)).await;
    }
}

async fn sleep(cx: &mut AsyncWindowContext, ms: u64) {
    if ms > 0 {
        cx.background_executor().timer(Duration::from_millis(ms)).await;
    }
}

async fn dispatch(cx: &mut AsyncWindowContext, events: Vec<PlatformInput>) -> Result<usize, String> {
    let count = events.len();
    for event in events {
        cx.update(|window, app| {
            window.dispatch_event(event, app);
        })
        .map_err(|e| e.to_string())?;
        next_frame(cx).await;
    }
    Ok(count)
}

/// Polls the window until `done` holds for its state, or the wait is over.
async fn until(cx: &mut AsyncWindowContext, done: impl Fn(&Window) -> bool) -> Result<bool, String> {
    let started = Instant::now();
    loop {
        if cx.update(|window, _| done(window)).map_err(|e| e.to_string())? {
            return Ok(true);
        }
        if started.elapsed() >= CHANGE_WAIT {
            return Ok(false);
        }
        cx.background_executor().timer(Duration::from_millis(10)).await;
    }
}

fn client_size(window: &Window) -> (u32, u32) {
    let scale = window.scale_factor();
    let size = window.viewport_size();
    ((size.width.as_f32() * scale).round() as u32, (size.height.as_f32() * scale).round() as u32)
}

async fn execute(plan: Plan, cx: &mut AsyncWindowContext) -> Result<Value, String> {
    match plan {
        Plan::State => cx.update(|window, _| window_state(window)).map_err(|e| e.to_string()),
        Plan::Notify { notification } => {
            // The channel a mod's `notify()` uses: the window opens the toast on its next poll.
            let id = crate::mods::new_overlay_id();
            crate::mods::request(crate::mods::Request::OpenOverlay {
                id: id.clone(),
                spec: json!({ "kind": "toast", "notification": notification }),
            });
            Ok(json!({ "ok": true, "id": id }))
        }
        Plan::Pointer(p) => {
            let (scale, (width, height)) =
                cx.update(|window, _| (window.scale_factor(), client_size(window))).map_err(|e| e.to_string())?;
            let inside = |x: f64, y: f64| (0.0..=width as f64).contains(&x) && (0.0..=height as f64).contains(&y);
            if !inside(p.x, p.y) || p.to.is_some_and(|(x, y)| !inside(x, y)) {
                return Err(format!(
                    "ui.pointer: the point is outside the {width}x{height} client area (physical pixels)"
                ));
            }
            let (events, held) = pointer_events(&p, scale, HELD.get());
            let count = dispatch(cx, events).await?;
            HELD.set(held);
            sleep(cx, p.settle_ms).await;
            Ok(json!({ "ok": true, "events": count }))
        }
        Plan::Key(keys) => {
            let mut count = 0;
            for stroke in &keys.strokes {
                let (events, _) = key_events(stroke);
                // The text of the key goes to the focused input after the key down, as typed text does.
                count += type_stroke(cx, events, stroke).await?;
            }
            sleep(cx, keys.settle_ms).await;
            Ok(json!({ "ok": true, "events": count }))
        }
        Plan::Resize { width, height } => {
            let blocked = cx
                .update(|window, _| {
                    if window.is_maximized() || window.is_fullscreen() {
                        return Some("window.resize: the window is maximized or fullscreen; restore it first");
                    }
                    let scale = window.scale_factor();
                    window.resize(gpui::size(px(width as f32 / scale), px(height as f32 / scale)));
                    None
                })
                .map_err(|e| e.to_string())?;
            if let Some(message) = blocked {
                return Err(message.into());
            }
            let reached = until(cx, |window| {
                let (w, h) = client_size(window);
                w.abs_diff(width) <= 1 && h.abs_diff(height) <= 1
            })
            .await?;
            let state = cx.update(|window, _| window_state(window)).map_err(|e| e.to_string())?;
            if reached {
                Ok(state)
            } else {
                Err(format!("window.resize: the window did not reach {width}x{height}; it is {state}"))
            }
        }
        Plan::Scale { dpi } => set_scale(cx, dpi).await,
        Plan::Tree { role } => {
            let (nodes, (width, height)) = snapshot(cx).await?;
            let listed = test_tree::tree_json(&nodes, role.as_deref());
            let (enabled, active) =
                cx.update(|window, _| (window.is_a11y_enabled(), window.is_a11y_active())).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "client": { "width": width, "height": height },
                "count": listed.len(),
                // Nodes the last frame built, drawn or not; 0 with `active` false means the gate did not reach the window.
                "accessibility": { "enabled": enabled, "active": active, "nodes": nodes.len() },
                "nodes": listed,
            }))
        }
        Plan::Find(selector) => {
            let (nodes, _) = snapshot(cx).await?;
            let found = test_tree::find(&nodes, &selector);
            let picked: Vec<&_> = match selector.nth {
                Some(n) => found.get(n).copied().into_iter().collect(),
                None => found.iter().copied().take(test_tree::MAX_MATCHES).collect(),
            };
            Ok(json!({
                "ok": true,
                "count": found.len(),
                "matches": picked.iter().map(|node| test_tree::node_json(node, None)).collect::<Vec<_>>(),
            }))
        }
        Plan::Act { selector, mut pointer } => {
            let (nodes, client) = snapshot(cx).await?;
            let node = test_tree::pick(&nodes, &selector).map_err(|e| format!("{}: {e}", act_name(&pointer)))?;
            let (x, y) = test_tree::visible_center(node, client).map_err(|e| format!("{}: {e}", act_name(&pointer)))?;
            let element = test_tree::node_json(node, None);
            (pointer.x, pointer.y) = (x, y);
            let mut done = Box::pin(execute(Plan::Pointer(pointer), cx)).await?;
            done["element"] = element;
            done["point"] = json!({ "x": x, "y": y });
            Ok(done)
        }
        Plan::Wait { selector, until, timeout_ms } => wait_for(cx, &selector, until, timeout_ms).await,
    }
}

fn act_name(pointer: &Pointer) -> &'static str {
    if pointer.action == Action::Move { "ui.hover" } else { "ui.click" }
}

/// The last drawn tree and the client size, as one read.
async fn snapshot(cx: &mut AsyncWindowContext) -> Result<(Vec<gpui::A11yNodeInfo>, (u32, u32)), String> {
    cx.update(|window, _| (window.a11y_snapshot(), client_size(window))).map_err(|e| e.to_string())
}

async fn wait_for(cx: &mut AsyncWindowContext, selector: &Selector, until: Until, timeout_ms: u64) -> Result<Value, String> {
    let started = Instant::now();
    let limit = Duration::from_millis(timeout_ms);
    let mut held: Option<([f64; 4], Instant)> = None;
    loop {
        let (nodes, _) = snapshot(cx).await?;
        let found = test_tree::find(&nodes, selector);
        let node = match selector.nth {
            Some(n) => found.get(n).copied(),
            None => found.first().copied(),
        };
        let waited = started.elapsed().as_millis() as u64;
        match (until, node) {
            (Until::Absent, None) => return Ok(json!({ "ok": true, "waited_ms": waited })),
            (Until::Present, Some(node)) => {
                return Ok(json!({ "ok": true, "waited_ms": waited, "element": test_tree::node_json(node, None) }));
            }
            (Until::Stable, Some(node)) => {
                let bounds = node.bounds.unwrap_or_default();
                match held {
                    Some((was, since)) if was == bounds => {
                        if since.elapsed() >= Duration::from_millis(STABLE_MS) {
                            return Ok(json!({ "ok": true, "waited_ms": waited, "element": test_tree::node_json(node, None) }));
                        }
                    }
                    _ => held = Some((bounds, Instant::now())),
                }
            }
            (Until::Stable, None) => held = None,
            _ => {}
        }
        if started.elapsed() >= limit {
            let state = match (until, node) {
                (Until::Absent, _) => format!("{} elements with {} are still on screen", found.len(), selector.describe()),
                (Until::Stable, Some(_)) => format!("the element with {} still moves", selector.describe()),
                _ => format!("no element with {} is on screen", selector.describe()),
            };
            return Err(format!("ui.wait: timed out after {timeout_ms} ms: {state}"));
        }
        cx.background_executor().timer(WAIT_POLL).await;
    }
}

/// One keystroke: its events, with the key's text typed in after a key down nothing handled.
async fn type_stroke(cx: &mut AsyncWindowContext, events: Vec<PlatformInput>, stroke: &Keystroke) -> Result<usize, String> {
    let total = events.len();
    for event in events {
        let is_down = matches!(event, PlatformInput::KeyDown(_));
        cx.update(|window, app| {
            if is_down {
                // `dispatch_keystroke` is the key down plus the text input a key makes
                // when no binding takes it; it fills the text of keys like space and enter.
                window.dispatch_keystroke(stroke.clone(), app);
            } else {
                window.dispatch_event(event, app);
            }
        })
        .map_err(|e| e.to_string())?;
        next_frame(cx).await;
    }
    Ok(total)
}

#[cfg(windows)]
async fn set_scale(cx: &mut AsyncWindowContext, dpi: u32) -> Result<Value, String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_USER};
    if armed_dpi().is_none() {
        return Err("app.test_scale: start this App with HERDR_TEST_SCALE_FACTOR set to 1.0, 1.25, 1.5 or 1.75".into());
    }
    let target = dpi as f32 / 96.0;
    let posted = cx
        .update(|window, _| {
            if (window.scale_factor() - target).abs() < 0.001 {
                return Ok(());
            }
            let handle = hwnd(window).ok_or("app.test_scale: the window has no Windows handle")?;
            // Posted, not sent: the handler resizes the window and calls back into
            // this one, which is busy now. Its message is the one the fixture documents
            // (vendor/PATCHES.md, Win8): WM_USER + 11, the DPI in WPARAM, 0 in LPARAM.
            if unsafe { PostMessageW(handle, WM_USER + 11, dpi as usize, 0) } == 0 {
                return Err("app.test_scale: cannot post the scale message");
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    posted.map_err(str::to_owned)?;
    let reached = until(cx, |window| (window.scale_factor() - target).abs() < 0.001).await?;
    // The size and the new scale reach the view with the frame after the change.
    next_frame(cx).await;
    let state = cx.update(|window, _| window_state(window)).map_err(|e| e.to_string())?;
    if reached { Ok(state) } else { Err(format!("app.test_scale: the scale did not change to {target}; the window is {state}")) }
}

#[cfg(not(windows))]
async fn set_scale(_: &mut AsyncWindowContext, _: u32) -> Result<Value, String> {
    Err("app.test_scale: the render-scale fixture exists only on Windows".into())
}

/// Runs a claimed control request and answers `reply`. The window must not be in an update.
pub async fn run(command: &'static Command, args: Value, cx: &mut AsyncWindowContext, reply: std::sync::mpsc::Sender<Value>) {
    let answer = match refusal(command.name, enabled(), true) {
        Some(error) => Err(error),
        None => match parse(command.name, &args) {
            Ok(plan) => execute(plan, cx).await,
            Err(error) => Err(error),
        },
    };
    let _ = reply.send(answer.unwrap_or_else(|error| json!({ "error": error })));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pointer(args: Value) -> Pointer {
        match parse("ui.pointer", &args).unwrap() {
            Plan::Pointer(p) => p,
            other => panic!("not a pointer plan: {other:?}"),
        }
    }

    fn kinds(events: &[PlatformInput]) -> Vec<&'static str> {
        events
            .iter()
            .map(|e| match e {
                PlatformInput::MouseMove(_) => "move",
                PlatformInput::MouseDown(_) => "down",
                PlatformInput::MouseUp(_) => "up",
                PlatformInput::Scroll(_) => "scroll",
                PlatformInput::KeyDown(_) => "key-down",
                PlatformInput::KeyUp(_) => "key-up",
                PlatformInput::ModifiersChanged(_) => "modifiers",
                _ => "other",
            })
            .collect()
    }

    fn position(event: &PlatformInput) -> (f32, f32) {
        let p = match event {
            PlatformInput::MouseMove(e) => e.position,
            PlatformInput::MouseDown(e) => e.position,
            PlatformInput::MouseUp(e) => e.position,
            PlatformInput::Scroll(e) => e.position,
            other => panic!("no position: {other:?}"),
        };
        (p.x.as_f32(), p.y.as_f32())
    }

    #[test]
    fn only_the_value_one_opens_the_gate() {
        assert!(gate_value(Some("1")));
        for value in [None, Some(""), Some("0"), Some("true"), Some("yes"), Some("1 "), Some("01")] {
            assert!(!gate_value(value), "{value:?}");
        }
    }

    #[test]
    fn a_closed_gate_refuses_every_test_command_and_an_open_one_only_keys_and_mods() {
        for command in commands::TEST_COMMANDS {
            let closed = refusal(command.name, false, true).unwrap();
            assert!(closed.contains(command.name) && closed.contains(GATE), "{closed}");
            assert!(refusal(command.name, false, false).unwrap().contains(GATE));
            assert_eq!(refusal(command.name, true, true), None);
            assert!(refusal(command.name, true, false).unwrap().contains("herdr-app do"));
        }
    }

    #[test]
    fn test_commands_are_claimed_by_name_and_ordinary_ones_are_not() {
        for command in commands::TEST_COMMANDS {
            assert_eq!(claimed(&json!({ "do": command.name })).map(|c| c.name), Some(command.name));
            // They are not ordinary commands: keys, mods and the palette never see them.
            assert!(commands::find(command.name).is_none(), "{}", command.name);
        }
        for ordinary in ["space.new", "window.maximize", "app.theme"] {
            assert!(claimed(&json!({ "do": ordinary })).is_none());
        }
        assert!(claimed(&json!({ "status": true })).is_none());
        assert!(claimed(&json!({ "do": 5 })).is_none());
    }

    #[test]
    fn test_command_names_are_unique_and_do_not_collide_with_ordinary_ones() {
        let mut names: Vec<&str> = commands::TEST_COMMANDS.iter().map(|c| c.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), commands::TEST_COMMANDS.len());
        assert!(commands::TEST_COMMANDS.iter().all(|c| commands::find(c.name).is_none()));
    }

    #[test]
    fn pointer_arguments_are_checked() {
        let bad = |args: Value| parse("ui.pointer", &args).unwrap_err();
        assert!(bad(json!({})).contains("needs action"));
        assert!(bad(json!({ "action": "move", "y": 1 })).contains("needs x"));
        assert!(bad(json!({ "action": "move", "x": 1, "y": 1, "typo": 1 })).contains("unknown argument"));
        assert!(bad(json!({ "action": "tap", "x": 1, "y": 1 })).contains("unknown action"));
        assert!(bad(json!({ "action": "click", "x": "1", "y": 1 })).contains("x must be a number"));
        assert!(bad(json!({ "action": "click", "x": 1, "y": 1, "button": "back" })).contains("unknown button"));
        assert!(bad(json!({ "action": "click", "x": 1, "y": 1, "modifiers": ["hyper"] })).contains("unknown modifier"));
        assert!(bad(json!({ "action": "wheel", "x": 1, "y": 1 })).contains("wheel needs dx or dy"));
        assert!(bad(json!({ "action": "wheel", "x": 1, "y": 1, "dy": 1, "unit": "pages" })).contains("unknown unit"));
        assert!(bad(json!({ "action": "drag", "x": 1, "y": 1 })).contains("drag needs to"));
        assert!(bad(json!({ "action": "drag", "x": 1, "y": 1, "to": { "x": 2 } })).contains("to: needs y"));
        assert!(bad(json!({ "action": "move", "x": 1, "y": 1, "to": { "x": 2, "y": 2 } })).contains("only for drag"));
        assert!(bad(json!({ "action": "drag", "x": 1, "y": 1, "to": { "x": 2, "y": 2 }, "steps": 0 })).contains("steps"));
        assert!(bad(json!({ "action": "move", "x": 1, "y": 1, "settle_ms": 5001 })).contains("settle_ms"));
        assert!(bad(json!({ "action": "move", "x": 1, "y": 1, "settle_ms": -1 })).contains("settle_ms"));
        assert!(bad(json!({ "action": "move", "x": 1, "y": 1, "settle_ms": 1.5 })).contains("settle_ms"));
    }

    #[test]
    fn pointer_defaults_and_modifier_spellings() {
        let p = pointer(json!({ "action": "click", "x": 10, "y": 20.5 }));
        assert_eq!((p.x, p.y, p.button, p.steps, p.settle_ms), (10.0, 20.5, Button::Left, 8, 0));
        assert!(!p.modifiers.modified());
        let list = pointer(json!({ "action": "move", "x": 1, "y": 1, "modifiers": ["Ctrl", "shift"] }));
        let text = pointer(json!({ "action": "move", "x": 1, "y": 1, "modifiers": "ctrl+shift" }));
        assert_eq!(list.modifiers, text.modifiers);
        assert!(list.modifiers.control && list.modifiers.shift && !list.modifiers.alt);
        let win = pointer(json!({ "action": "move", "x": 1, "y": 1, "modifiers": ["win", "alt"] }));
        assert!(win.modifiers.platform && win.modifiers.alt);
    }

    #[test]
    fn a_click_is_a_move_a_press_and_a_release_at_the_logical_point() {
        let p = pointer(json!({ "action": "click", "x": 300, "y": 150, "button": "right" }));
        for (scale, expected) in [(1.0, (300.0, 150.0)), (1.5, (200.0, 100.0)), (1.75, (300.0 / 1.75, 150.0 / 1.75))] {
            let (events, held) = pointer_events(&p, scale, None);
            assert_eq!(kinds(&events), ["move", "down", "up"]);
            assert_eq!(held, None);
            for event in &events {
                let (x, y) = position(event);
                assert!((x - expected.0 as f32).abs() < 1e-3 && (y - expected.1 as f32).abs() < 1e-3, "{scale}: {x},{y}");
            }
            let PlatformInput::MouseDown(down) = &events[1] else { unreachable!() };
            assert_eq!((down.button, down.click_count, down.first_mouse), (MouseButton::Right, 1, false));
        }
    }

    #[test]
    fn a_double_click_counts_its_second_press() {
        let p = pointer(json!({ "action": "dblclick", "x": 5, "y": 5 }));
        let (events, _) = pointer_events(&p, 1.0, None);
        assert_eq!(kinds(&events), ["move", "down", "up", "down", "up"]);
        let counts: Vec<usize> = events
            .iter()
            .filter_map(|e| match e {
                PlatformInput::MouseDown(d) => Some(d.click_count),
                PlatformInput::MouseUp(u) => Some(u.click_count),
                _ => None,
            })
            .collect();
        assert_eq!(counts, [1, 1, 2, 2]);
    }

    #[test]
    fn a_held_button_shows_on_the_moves_until_it_is_released() {
        let down = pointer(json!({ "action": "down", "x": 1, "y": 1 }));
        let (events, held) = pointer_events(&down, 1.0, None);
        assert_eq!((kinds(&events), held), (vec!["down"], Some(Button::Left)));
        let step = pointer(json!({ "action": "move", "x": 9, "y": 9 }));
        let (events, held) = pointer_events(&step, 1.0, held);
        let PlatformInput::MouseMove(m) = &events[0] else { unreachable!() };
        assert_eq!(m.pressed_button, Some(MouseButton::Left));
        assert_eq!(held, Some(Button::Left));
        let release = pointer(json!({ "action": "up", "x": 9, "y": 9 }));
        let (events, held) = pointer_events(&release, 1.0, held);
        assert_eq!((kinds(&events), held), (vec!["up"], None));
        let (events, _) = pointer_events(&step, 1.0, None);
        let PlatformInput::MouseMove(m) = &events[0] else { unreachable!() };
        assert_eq!(m.pressed_button, None);
    }

    #[test]
    fn a_drag_presses_walks_in_steps_with_the_button_held_and_releases_at_the_end() {
        let p = pointer(json!({ "action": "drag", "x": 100, "y": 100, "to": { "x": 300, "y": 200 }, "steps": 4 }));
        let (events, held) = pointer_events(&p, 2.0, None);
        assert_eq!(kinds(&events), ["move", "down", "move", "move", "move", "move", "up"]);
        assert_eq!(held, None);
        assert_eq!(position(&events[1]), (50.0, 50.0));
        assert_eq!(position(&events[2]), (75.0, 62.5));
        assert_eq!(position(&events[5]), (150.0, 100.0));
        assert_eq!(position(&events[6]), (150.0, 100.0));
        let PlatformInput::MouseMove(first) = &events[0] else { unreachable!() };
        let PlatformInput::MouseMove(walk) = &events[3] else { unreachable!() };
        assert_eq!((first.pressed_button, walk.pressed_button), (None, Some(MouseButton::Left)));
    }

    #[test]
    fn the_wheel_scrolls_in_lines_or_in_logical_pixels_after_a_move() {
        let lines = pointer(json!({ "action": "wheel", "x": 90, "y": 60, "dy": -3 }));
        let (events, _) = pointer_events(&lines, 1.5, None);
        assert_eq!(kinds(&events), ["move", "scroll"]);
        let PlatformInput::Scroll(scroll) = &events[1] else { unreachable!() };
        assert!(matches!(scroll.delta, ScrollDelta::Lines(d) if d.x == 0.0 && d.y == -3.0));
        assert_eq!((scroll.touch_phase, scroll.source), (TouchPhase::Moved, ScrollSource::Pointer));
        assert_eq!(position(&events[1]), (60.0, 40.0));
        let pixels = pointer(json!({ "action": "wheel", "x": 90, "y": 60, "dx": 30, "unit": "pixels" }));
        let (events, _) = pointer_events(&pixels, 1.5, None);
        let PlatformInput::Scroll(scroll) = &events[1] else { unreachable!() };
        assert!(matches!(scroll.delta, ScrollDelta::Pixels(d) if d.x.as_f32() == 20.0 && d.y.as_f32() == 0.0));
    }

    #[test]
    fn held_modifiers_surround_the_action_and_ride_on_its_events() {
        let p = pointer(json!({ "action": "click", "x": 1, "y": 1, "modifiers": ["ctrl"] }));
        let (events, _) = pointer_events(&p, 1.0, None);
        assert_eq!(kinds(&events), ["modifiers", "move", "down", "up", "modifiers"]);
        let PlatformInput::MouseDown(down) = &events[2] else { unreachable!() };
        assert!(down.modifiers.control);
        let PlatformInput::ModifiersChanged(last) = &events[4] else { unreachable!() };
        assert!(!last.modifiers.modified());
    }

    #[test]
    fn keys_are_checked_and_parsed_in_keys_json_syntax() {
        let bad = |args: Value| parse("ui.key", &args).unwrap_err();
        assert!(bad(json!({})).contains("exactly one of keys or text"));
        assert!(bad(json!({ "keys": "enter", "text": "a" })).contains("exactly one of keys or text"));
        assert!(bad(json!({ "keys": "   " })).contains("keys is empty"));
        assert!(bad(json!({ "keys": "a-b" })).contains("unknown key"));
        assert!(bad(json!({ "keys": 5 })).contains("keys must be a string"));
        assert!(bad(json!({ "text": "" })).contains("1 to 1000"));
        assert!(bad(json!({ "keys": "a", "settle_ms": 9999 })).contains("settle_ms"));
        let Plan::Key(keys) = parse("ui.key", &json!({ "keys": "right ctrl-shift-p escape" })).unwrap() else { unreachable!() };
        let seen: Vec<(&str, bool, bool)> = keys.strokes.iter().map(|k| (k.key.as_str(), k.modifiers.control, k.modifiers.shift)).collect();
        assert_eq!(seen, [("right", false, false), ("p", true, true), ("escape", false, false)]);
    }

    #[test]
    fn typed_text_is_one_stroke_per_character_with_its_text() {
        let Plan::Key(keys) = parse("ui.key", &json!({ "text": "a B\n" })).unwrap() else { unreachable!() };
        let seen: Vec<(&str, Option<&str>, bool)> =
            keys.strokes.iter().map(|k| (k.key.as_str(), k.key_char.as_deref(), k.modifiers.shift)).collect();
        assert_eq!(
            seen,
            [("a", Some("a"), false), ("space", Some(" "), false), ("b", Some("B"), true), ("enter", Some("\n"), false)]
        );
    }

    #[test]
    fn a_chord_is_wrapped_in_its_modifiers_and_a_plain_key_is_not() {
        let chord = Keystroke::parse_with_os("ctrl-p", host_os()).unwrap();
        let (events, wrapped) = key_events(&chord);
        assert!(wrapped);
        assert_eq!(kinds(&events), ["modifiers", "key-down", "key-up", "modifiers"]);
        let plain = Keystroke::parse_with_os("right", host_os()).unwrap();
        let (events, wrapped) = key_events(&plain);
        assert!(!wrapped);
        assert_eq!(kinds(&events), ["key-down", "key-up"]);
    }

    #[test]
    fn window_size_and_scale_arguments_are_checked() {
        assert_eq!(parse("window.resize", &json!({ "width": 1860, "height": 1020 })).unwrap(), Plan::Resize { width: 1860, height: 1020 });
        for args in [json!({ "width": 1860 }), json!({ "width": 10.5, "height": 800 }), json!({ "width": 63, "height": 800 }), json!({ "width": 800, "height": 20000 }), json!({ "width": "800", "height": 800 })] {
            assert!(parse("window.resize", &args).is_err(), "{args}");
        }
        assert_eq!(parse("window.state", &json!({})).unwrap(), Plan::State);
        assert_eq!(parse("window.state", &Value::Null).unwrap(), Plan::State);
        assert!(parse("window.state", &json!({ "x": 1 })).unwrap_err().contains("unknown argument"));
        for (factor, dpi) in [(json!(1.0), 96), (json!(1), 96), (json!(1.25), 120), (json!("1.5"), 144), (json!(1.75), 168)] {
            assert_eq!(parse("app.test_scale", &json!({ "factor": factor })).unwrap(), Plan::Scale { dpi });
        }
        for factor in [json!(2.0), json!(0), json!("big"), json!(null), json!(1.3), json!([1.5])] {
            assert!(parse("app.test_scale", &json!({ "factor": factor })).is_err(), "{factor}");
        }
    }

    #[test]
    fn scales_match_the_windows_fixture_table() {
        // vendor/gpui-pre-windows/src/fixture_scale.rs: (96, "1.0"), (120, "1.25"), (144, "1.5"), (168, "1.75").
        let source = include_str!("../vendor/gpui-pre-windows/src/fixture_scale.rs");
        for (dpi, name) in SCALES {
            assert!(source.contains(&format!("({dpi}, \"{name}\")")), "{dpi} {name}");
        }
    }

    #[test]
    fn a_missing_command_is_unknown_not_a_panic() {
        assert!(parse("ui.swipe", &json!({})).unwrap_err().contains("unknown test command"));
    }

    #[test]
    fn a_lookup_needs_something_to_look_for_and_checks_its_arguments() {
        for name in ["ui.find", "ui.click", "ui.hover", "ui.wait"] {
            assert!(parse(name, &json!({})).unwrap_err().contains("needs one of id, label, contains or role"), "{name}");
            assert!(parse(name, &json!({ "id": 3 })).unwrap_err().contains("id must be a string"), "{name}");
            assert!(parse(name, &json!({ "id": "a", "nth": -1 })).unwrap_err().contains("nth"), "{name}");
            assert!(parse(name, &json!({ "id": "a", "nht": 1 })).is_err(), "{name}");
        }
        let Plan::Find(selector) = parse("ui.find", &json!({ "id": "a", "role": "RadioButton", "nth": 2 })).unwrap() else {
            unreachable!()
        };
        assert_eq!(selector.id.as_deref(), Some("a"));
        assert_eq!(selector.role.as_deref(), Some("radio_button"));
        assert_eq!(selector.nth, Some(2));
    }

    #[test]
    fn click_and_hover_make_a_pointer_action_at_the_element() {
        let Plan::Act { pointer, .. } = parse("ui.click", &json!({ "label": "Close" })).unwrap() else { unreachable!() };
        assert_eq!((pointer.action, pointer.button), (Action::Click, Button::Left));
        let Plan::Act { pointer, .. } =
            parse("ui.click", &json!({ "label": "Close", "double": true, "button": "right", "modifiers": ["ctrl"], "settle_ms": 50 })).unwrap()
        else {
            unreachable!()
        };
        assert_eq!((pointer.action, pointer.button, pointer.settle_ms), (Action::Dblclick, Button::Right, 50));
        assert!(pointer.modifiers.control);
        let Plan::Act { pointer, .. } = parse("ui.hover", &json!({ "label": "Close" })).unwrap() else { unreachable!() };
        assert_eq!(pointer.action, Action::Move);
        assert!(parse("ui.click", &json!({ "label": "x", "double": "yes" })).unwrap_err().contains("true or false"));
    }

    #[test]
    fn a_wait_has_a_default_a_limit_and_a_known_state() {
        let Plan::Wait { until, timeout_ms, .. } = parse("ui.wait", &json!({ "id": "a" })).unwrap() else { unreachable!() };
        assert_eq!((until, timeout_ms), (Until::Present, DEFAULT_WAIT_MS));
        let Plan::Wait { until, timeout_ms, .. } =
            parse("ui.wait", &json!({ "id": "a", "until": "stable", "timeout_ms": 30000 })).unwrap()
        else {
            unreachable!()
        };
        assert_eq!((until, timeout_ms), (Until::Stable, 30_000));
        assert!(parse("ui.wait", &json!({ "id": "a", "timeout_ms": 30001 })).unwrap_err().contains("timeout_ms"));
        assert!(parse("ui.wait", &json!({ "id": "a", "until": "gone" })).unwrap_err().contains("present, absent or stable"));
        assert!(parse("ui.wait", &json!({ "id": "a", "until": "absent", "nth": 0 })).unwrap_err().contains("nth"));
    }

    #[test]
    fn a_tree_may_be_limited_to_a_role() {
        assert_eq!(parse("ui.tree", &json!({})).unwrap(), Plan::Tree { role: None });
        assert_eq!(parse("ui.tree", &json!({ "role": "tab" })).unwrap(), Plan::Tree { role: Some("tab".into()) });
    }

    #[test]
    fn a_notice_needs_a_title_and_a_known_level() {
        let Plan::Notify { notification } =
            parse("ui.notify", &json!({ "title": "Saved", "level": "error", "timeout_ms": 9000 })).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(notification, json!({ "title": "Saved", "body": "", "level": "error", "timeout": 9000 }));
        let Plan::Notify { notification } = parse("ui.notify", &json!({ "title": "t" })).unwrap() else { unreachable!() };
        assert_eq!(notification["level"], "info");
        assert!(notification.get("timeout").is_none());
        assert!(parse("ui.notify", &json!({})).unwrap_err().contains("needs title"));
        assert!(parse("ui.notify", &json!({ "title": "t", "level": "loud" })).unwrap_err().contains("unknown level"));
        assert!(parse("ui.notify", &json!({ "title": "t", "timeout_ms": 0 })).unwrap_err().contains("timeout_ms"));
    }
}
