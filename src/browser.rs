//! A native HTTP(S) view for trusted mods. Web pages get no Herdr IPC bridge.
mod policy;
mod embed;
#[cfg(windows)]
mod live_link;
#[cfg(windows)]
pub(crate) use live_link::LiveLink;
#[cfg(windows)]
mod live_protocol;
#[cfg(windows)]
mod live_theme;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod suspend;
#[cfg(windows)]
mod win32;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::create;

use gpui::{App, HitboxId, HitboxBehavior, AnyElement, Bounds, IntoElement, ParentElement, Pixels, Styled, Window, WindowId, canvas, div};
use herdr_shell::{ArgumentDescriptor, ArgumentSchema, ComponentArgument, ComponentDataValue, ComponentDescriptor, ComponentMaterializer, ComponentPayload, ComponentRegistry, ConstructorDescriptor, FrozenComponentRegistry, MaterializeRequest, StateDescriptor, StateMethodDescriptor, COMPONENT_REGISTRY_API_VERSION};
use std::{cell::RefCell, rc::{Rc, Weak}, sync::{Arc, Mutex}};

type State = Rc<RefCell<Browser>>;
// Only the pane id crosses the native new-window callback's Send + Sync boundary.
type LinkPane = Arc<Mutex<Option<String>>>;
#[cfg(test)]
thread_local! {
    static TEST_SURFACES: RefCell<std::collections::HashMap<String, (bool, Vec<[i32; 4]>)>> = RefCell::new(std::collections::HashMap::new());
}

#[cfg(test)]
pub(crate) fn test_surface(url: &str) -> Option<(bool, Vec<[i32; 4]>)> {
    TEST_SURFACES.with_borrow(|surfaces| surfaces.get(url).cloned())
}
#[cfg(test)]
pub(crate) fn clear_test_surfaces() {
    TEST_SURFACES.with_borrow_mut(|surfaces| surfaces.clear());
}
thread_local! {
    static VIEWS: RefCell<Vec<Weak<RefCell<Browser>>>> = const { RefCell::new(Vec::new()) };
    /// Topmost canvas regions painted over native views in this frame.
    static COVERS: RefCell<Vec<(WindowId, Bounds<Pixels>)>> = const { RefCell::new(Vec::new()) };
}

/// Marks its parent's area as drawn over native views this frame: a toast,
/// a menu, a dialog's backdrop. Native views leave that area to GPUI.
pub fn cover() -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_native_view_cover(bounds),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Register an overlay drawn directly by a GPUI canvas before `end_frame`.
pub(crate) fn cover_bounds(bounds: Bounds<Pixels>, window: &Window) {
    COVERS.with_borrow_mut(|covers| covers.push((window.window_handle().window_id(), bounds)));
}

/// Replace the fallback behind the native clip hole with the pane background.
/// A live WebView still draws outside the preview; errors and unloaded states
/// keep their own GPUI content.
#[cfg(windows)]
pub(crate) fn paint_docking_underlay(preview: Bounds<Pixels>, background: gpui::Hsla, window: &mut Window) {
    let owner = window.window_handle().window_id();
    VIEWS.with_borrow(|views| {
        for state in views.iter().filter_map(Weak::upgrade) {
            let state = state.borrow();
            if state.window != owner || state.native.is_none() || state.error.is_some()
                || state.live.as_ref().is_some_and(|page| !page.enabled)
            {
                continue;
            }
            let Some(hitbox) = state.hitbox.and_then(|id| window.prepainted_hitbox(id)) else { continue };
            let covered = preview.intersect(&hitbox.bounds).intersect(&hitbox.content_mask.bounds);
            if covered.size.width > gpui::px(0.) && covered.size.height > gpui::px(0.) {
                window.paint_quad(gpui::fill(covered, gpui::Hsla { a: 1., ..background }));
            }
        }
    });
}

#[cfg(windows)]
struct LivePage {
    scheme: String,
    html: String,
    storage_key: String,
    height: Option<f64>,
    geometry: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
    enabled: bool,
    near: bool,
    generation: u64,
    messages: Rc<RefCell<Vec<(u64, String)>>>,
    suspension: Rc<suspend::Suspension>,
    theme: Rc<live_theme::LiveTheme>,
}
struct Browser {
    window: WindowId,
    url: String,
    link_pane: LinkPane,
    #[cfg(windows)]
    live: Option<LivePage>,
    native: Option<wry::WebView>,
    #[cfg(not(target_os = "linux"))]
    context: Option<wry::WebContext>,
    error: Option<String>,
    hitbox: Option<HitboxId>,
    bounds: Option<wry::Rect>,
    visible: bool,
    #[cfg(windows)]
    creating: bool,
    #[cfg(windows)]
    host: gpui::AsyncWindowContext,
    /// Wry's container window, which holds the WebView2 windows.
    #[cfg(windows)]
    hwnd: Option<isize>,
    /// What overlays cut out of it now.
    #[cfg(windows)]
    holes: Vec<[i32; 4]>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(live) = &self.live { live.suspension.invalidate(); }
        #[cfg(windows)]
        if let Some(view) = self.native.take() {
            let repaint = self.visible && self.live.is_none();
            windows::close(&self.host, self.hwnd, view, self.context.take(), repaint);
        }
        #[cfg(not(windows))]
        if let Some(view) = &self.native {
            let _ = view.set_visible(false);
        }
    }
}

#[cfg(not(windows))]
fn create(state: &State, window: &mut Window, cx: &mut App) {
    let mut browser = state.borrow_mut();
    if let Err(error) = browser.create(window, cx) { browser.error = Some(error.to_string()); }
}

#[cfg(any(windows, test))]
fn windows_bounds(bounds: Bounds<Pixels>, scale: f32) -> wry::Rect {
    let scale = f64::from(scale);
    let x = f64::from(f32::from(bounds.origin.x)) * scale;
    let y = f64::from(f32::from(bounds.origin.y)) * scale;
    let width = f64::from(f32::from(bounds.size.width)) * scale;
    let height = f64::from(f32::from(bounds.size.height)) * scale;
    // Wry converts logical bounds using the HWND DPI, which may differ from GPUI's scale.
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(x, y).into(),
        size: wry::dpi::PhysicalSize::new(width, height).into(),
    }
}
#[cfg(test)]
#[test]
fn windows_browser_bounds_follow_gpui_scale_not_hwnd_dpi() {
    let content = Bounds::new(gpui::point(gpui::px(192.), gpui::px(153.)), gpui::size(gpui::px(1200.), gpui::px(800.)));
    let hwnd_scale = 1.5;
    for gpui_scale in [1.0, 1.5] {
        let published = windows_bounds(content, gpui_scale);
        let position = published.position.to_physical::<i32>(hwnd_scale);
        let size = published.size.to_physical::<i32>(hwnd_scale);
        assert_eq!((position.x, position.y, size.width, size.height), (
            (192. * gpui_scale) as i32, (153. * gpui_scale).round() as i32,
            (1200. * gpui_scale) as i32, (800. * gpui_scale) as i32,
        ));
    }
}
impl Browser {
    fn builder<'a>(url: &str, context: &'a mut wry::WebContext, link_pane: LinkPane) -> wry::WebViewBuilder<'a> {
        wry::WebViewBuilder::new_with_web_context(context)
            .with_url(url)
            .with_visible(false)
            .with_navigation_handler(|url| policy::allows_navigation(&url))
            // No popups, downloads, custom protocols, initialization scripts or
            // native IPC. A link that asks for a new window opens as a terminal
            // link does: in the Herdr tab that shows it, else the system browser.
            .with_new_window_req_handler(move |url, _| {
                if policy::allows_navigation(&url) {
                    let pane = link_pane.lock().unwrap().clone();
                    crate::mods::request(crate::mods::Request::BrowserLink { url, pane });
                }
                wry::NewWindowResponse::Deny
            })
            .with_download_started_handler(|_, _| false)
    }

    #[cfg(not(windows))]
    fn create(&mut self, window: &mut Window, cx: &mut App) -> anyhow::Result<()> {
        if self.native.is_some() || self.error.is_some() { return Ok(()); }
        #[cfg(target_os = "linux")]
        let view = linux::build(&self.url, window, cx, self.link_pane.clone())?;
        #[cfg(not(target_os = "linux"))]
        let view = {
            let mut context = wry::WebContext::new(Some(crate::mods::app_dir().join("browser")));
            let view = Self::builder(&self.url, &mut context, self.link_pane.clone()).build_as_child(window)?;
            self.context = Some(context);
            view
        };
        // Wry's X11 host is installed after its initial visibility is applied.
        // Hide once more after construction so its child window is hidden too.
        view.set_visible(false)?;
        self.native = Some(view);
        Ok(())
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        self.hitbox = Some(window.insert_hitbox(bounds, HitboxBehavior::Normal).id);
        // Wry must not substitute the HWND DPI for GPUI's scale on Windows.
        #[cfg(windows)]
        let rect = windows_bounds(bounds, window.scale_factor());
        #[cfg(not(windows))]
        let rect = {
            let x = f64::from(f32::from(bounds.origin.x));
            let y = f64::from(f32::from(bounds.origin.y));
            let width = f64::from(f32::from(bounds.size.width));
            let height = f64::from(f32::from(bounds.size.height));
            if cfg!(target_os = "linux") {
                let scale = f64::from(window.scale_factor());
                wry::Rect {
                    position: wry::dpi::PhysicalPosition::new(x * scale, y * scale).into(),
                    size: wry::dpi::PhysicalSize::new(width * scale, height * scale).into(),
                }
            } else {
                wry::Rect {
                    position: wry::dpi::LogicalPosition::new(x, y).into(),
                    size: wry::dpi::LogicalSize::new(width, height).into(),
                }
            }
        };
        // Creation may still be pending on Windows. Keep the latest requested
        // rectangle even when this canvas is cached before the native view arrives.
        self.bounds = Some(rect);
        let Some(view) = &self.native else { return };
        if let Err(error) = view.set_bounds(rect) {
            self.error = Some(error.to_string());
        }
    }

    fn show(&mut self, window: &Window, dragging: bool, covers: &[Bounds<Pixels>], cx: &App) {
        let hitbox = self.hitbox.and_then(|id| window.prepainted_hitbox(id));
        #[cfg(windows)]
        if let Some(live) = &mut self.live {
            live.geometry = hitbox.map(|hitbox| (hitbox.bounds, hitbox.content_mask.bounds));
        }
        // Windows cuts overlays and the parts outside the pane's clip mask out
        // of the native view; elsewhere either hides it.
        let mut covers = covers.to_vec();
        if let Some(id) = self.hitbox {
            covers.extend(window.native_view_covers_after(id));
        }
        if cfg!(windows) && let Some(hitbox) = hitbox.as_ref() {
            covers.extend(policy::outside_mask(&hitbox.bounds, &hitbox.content_mask.bounds, window.scale_factor()));
        }
        let covers = covers.as_slice();
        let overlay = dragging || hitbox.is_some_and(|hitbox| {
            policy::fully_covered(&hitbox.bounds, covers) || (!cfg!(windows) && !policy::holes(&hitbox.bounds, covers, 1.).is_empty())
        });
        #[cfg(windows)]
        if let (Some(hwnd), Some(hitbox)) = (self.hwnd, hitbox.as_ref()) {
            let scale = window.scale_factor();
            let holes = policy::holes(&hitbox.bounds, covers, scale);
            if holes != self.holes {
                let size = |v: Pixels| (f32::from(v) * scale).round() as i32;
                win32::set_holes(hwnd as _, size(hitbox.bounds.size.width), size(hitbox.bounds.size.height), &holes);
                self.holes = holes;
            }
        }
        let unclipped = hitbox.is_some_and(|hitbox| {
            // Windows cuts the clipped parts out (above). WKWebView keeps a
            // floating-point logical frame; GTK children use integer device
            // pixels, like GPUI's rendered mask.
            if cfg!(windows) {
                true
            } else if cfg!(target_os = "macos") {
                policy::is_unclipped(&hitbox.bounds, &hitbox.content_mask.bounds)
            } else {
                policy::is_unclipped_at_scale(&hitbox.bounds, &hitbox.content_mask.bounds, window.scale_factor())
            }
        });
        let show = policy::should_show(hitbox.is_some(), unclipped, overlay) && self.error.is_none();
        #[cfg(test)]
        if self.url.starts_with("https://surface-test.invalid/") {
            let holes = hitbox.map(|hitbox| policy::holes(&hitbox.bounds, covers, 1.)).unwrap_or_default();
            TEST_SURFACES.with_borrow_mut(|surfaces| { surfaces.insert(self.url.clone(), (show, holes)); });
        }
        if show && let Some(hitbox) = hitbox {
            // Clicking a child HWND need not focus its GPUI pane. Bind links to
            // the pane that is actually drawing this browser, even in a split.
            let visible = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
            let pane = window.root::<crate::window::AppWindow>().flatten()
                .and_then(|root| root.read(cx).browser_pane_at(visible.center()));
            *self.link_pane.lock().unwrap() = pane;
        }
        tracing::trace!(geometry = ?hitbox.map(|hitbox| (hitbox.bounds, hitbox.content_mask.bounds)), overlay, unclipped, show, visible = self.visible, "native browser visibility");
        if show == self.visible {
            #[cfg(windows)]
            self.update_suspension();
            return;
        }
        if let Some(view) = &self.native {
            if !show {
                #[cfg(windows)]
                windows::return_focus(self.hwnd);
                #[cfg(not(windows))]
                if let Err(error) = view.focus_parent() {
                    tracing::warn!("browser focus could not return to its parent: {error}");
                }
            }
            match view.set_visible(show) {
                Ok(()) => {
                    self.visible = show;
                    #[cfg(windows)]
                    if !show && hitbox.is_none() && self.live.is_none() {
                        windows::request_present_after_hide(window);
                    }
                    // GTK can restore its default size when a hidden child is shown.
                    #[cfg(target_os = "linux")]
                    if show {
                        if let Some(bounds) = self.bounds {
                            if let Err(error) = view.set_bounds(bounds) { self.error = Some(error.to_string()); }
                        }
                    }
                },
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        #[cfg(windows)]
        self.update_suspension();
    }

    #[cfg(windows)]
    fn update_suspension(&self) {
        use wry::WebViewExtWindows;
        if let (Some(live), Some(view)) = (&self.live, &self.native) {
            suspend::visibility(self.host.foreground_executor(), view.webview(), live.suspension.clone(), live_page_active(self.visible, live.near));
            live.theme.refresh(self.host.foreground_executor(), view, live.suspension.clone());
        }
    }
}

/// A native child can own the keyboard while GPUI still remembers the last
/// focused terminal. Do not treat that retained handle as a new terminal click.
#[cfg(windows)]
pub(crate) fn native_pane_has_focus(window: &Window) -> bool {
    let owner = window.window_handle().window_id();
    VIEWS.with_borrow(|views| {
        views.iter().filter_map(Weak::upgrade).any(|state| {
            let state = state.borrow();
            state.window == owner && state.visible
                && state.hwnd.is_some_and(|hwnd| windows::native_has_focus(hwnd as _))
        })
    })
}

/// Native children follow cache-aware frame geometry, not render callbacks:
/// a cached view can still be on screen without executing its canvas again.
/// Hide children for overlays, clipping, or an absent (inactive-tab) hitbox.
pub fn end_frame(dragging: bool) -> impl IntoElement {
    canvas(|_, _, _| (), move |_, _, window, cx| {
        let id = window.window_handle().window_id();
        let mut covers: Vec<Bounds<Pixels>> = COVERS.with_borrow_mut(|covers| {
            let mine = covers.iter().filter(|(w, _)| *w == id).map(|(_, b)| *b).collect();
            covers.retain(|(w, _)| *w != id);
            mine
        });
        // Window-owned tooltips are prepainted after the root, but before paint.
        // Their bounds belong to this window and disappear on the next hidden frame.
        covers.extend(window.tooltip_bounds());
        VIEWS.with_borrow_mut(|views| {
            views.retain(|weak| {
                let Some(view) = weak.upgrade() else { return false };
                let mut view = view.borrow_mut();
                if view.window == id { view.show(window, dragging, &covers, cx); }
                true
            });
        });
        embed::end_frame(dragging, &covers, window, cx);
    })
}

#[cfg(windows)]
fn live_ids(session: &str, entry: &str, page: &str) -> (String, String) {
    use sha2::{Digest, Sha256};
    let session_digest = format!("{:x}", Sha256::digest(session.as_bytes()));
    let scheme = format!("pierdr{}", &session_digest[..32]);
    let mut digest = Sha256::new();
    for part in [session, entry, page] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    (scheme, format!("live-page.{:x}", digest.finalize()))
}

#[cfg(all(test, windows))]
#[test]
fn live_pages_share_only_session_origin_and_keep_distinct_saved_states() {
    let a = live_ids("session", "reply-a", "chart");
    let b = live_ids("session", "reply-b", "chart");
    let c = live_ids("other-session", "reply-a", "chart");
    assert_eq!(a.0, b.0);
    assert_ne!(a.0, c.0);
    assert_ne!(a.1, b.1);
    assert_ne!(a.1, c.1);
    assert_ne!(live_ids("a", "bc", "d").1, live_ids("ab", "c", "d").1);
}
#[cfg(windows)]
fn live_page_active(visible: bool, near: bool) -> bool {
    visible || near
}

#[cfg(all(test, windows))]
#[test]
fn a_near_or_visible_page_stays_active() {
    assert!(live_page_active(true, false));
    assert!(live_page_active(false, true));
    assert!(live_page_active(true, true));
    assert!(!live_page_active(false, false));
}

#[cfg(windows)]
fn logical_live_height(css_height: f64, zoom: f32) -> f64 {
    css_height / f64::from(zoom)
}

#[cfg(all(test, windows))]
#[test]
fn live_page_height_uses_unzoomed_logical_pixels() {
    assert!((logical_live_height(336., 1.2) - 280.).abs() < 0.001);
    assert_eq!(logical_live_height(360., 1.0), 360.);
}
#[cfg(windows)]
fn enqueue_live_message(queue: &mut Vec<(u64, String)>, generation: u64, message: String) -> bool {
    const MAX_MESSAGES: usize = 64;
    const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
    if message.len() > MAX_MESSAGE_BYTES { return false; }
    let is_save = |message: &str| {
        serde_json::from_str::<serde_json::Value>(message).ok().is_some_and(|value| {
            value.get("type").and_then(|v| v.as_str()) == Some("saveState") && value.get("value").is_some()
        })
    };
    if is_save(&message) {
        // Only the most recent snapshot matters, even when a page saves faster
        // than the foreground executor can drain IPC messages.
        queue.retain(|(queued_generation, queued)| *queued_generation != generation || !is_save(queued));
        if queue.len() >= MAX_MESSAGES { queue.remove(0); }
    } else if queue.len() >= MAX_MESSAGES {
        return false;
    }
    queue.push((generation, message));
    true
}

#[cfg(all(test, windows))]
#[test]
fn latest_page_state_survives_a_saturated_message_queue() {
    let mut queue = Vec::new();
    for value in 0..1000 {
        assert!(enqueue_live_message(&mut queue, 1, format!(r#"{{"type":"saveState","value":{value}}}"#)));
    }
    assert_eq!(queue.len(), 1);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&queue[0].1).unwrap()["value"], 999);
    for _ in 0..64 { enqueue_live_message(&mut queue, 1, r#"{"type":"wheel"}"#.into()); }
    assert!(enqueue_live_message(&mut queue, 1, r#"{"type":"saveState","value":1000}"#.into()));
    assert!(queue.iter().any(|(_, message)| message.contains("1000")));
    assert!(queue.len() <= 64);
}

#[cfg(windows)]
fn drain_live_messages(state: &State, window: &mut Window, cx: &mut gpui::App) {
    let (generation, queue) = {
        let state = state.borrow();
        let Some(live) = &state.live else { return };
        (live.generation, live.messages.clone())
    };
    let messages = std::mem::take(&mut *queue.borrow_mut());
    for (message_generation, message) in messages {
        if message_generation == generation { live_message(state, &message, window, cx); }
    }
}
#[cfg(windows)]
fn live_message(state: &State, message: &str, window: &mut Window, cx: &mut gpui::App) {
    if message.len() > 1024 * 1024 { return; }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(message) else { return };
    match value.get("type").and_then(|v| v.as_str()) {
        Some("saveState") => {
            let Some(saved) = value.get("value") else { return };
            let key = state.borrow().live.as_ref().map(|live| live.storage_key.clone());
            if let Some(key) = key { crate::mods::set_shared(key, saved.clone()); }
        }
        Some("height") => {
            let Some(height) = value.get("height").and_then(|v| v.as_f64()).filter(|n| n.is_finite() && *n >= 0. && *n <= 1_000_000.) else { return };
            if let Some(live) = &mut state.borrow_mut().live { live.height = Some(height); }
            crate::mods::request(crate::mods::Request::Refresh);
            window.refresh();
        }
        Some("wheel") => {
            let number = |name| value.get(name).and_then(|v| v.as_f64()).filter(|n| n.is_finite() && n.abs() <= 100_000.).map(|n| n as f32);
            let (Some(dx), Some(dy), Some(x), Some(y)) = (number("deltaX"), number("deltaY"), number("clientX"), number("clientY")) else { return };
            let Some((bounds, mask)) = ({ let state = state.borrow(); if state.visible { state.live.as_ref().and_then(|live| live.geometry) } else { None } }) else { return };
            let position = bounds.origin + gpui::point(gpui::px(x), gpui::px(y));
            if !bounds.contains(&position) || !mask.contains(&position) { return; }
            let delta = match value.get("deltaMode").and_then(|v| v.as_u64()) {
                Some(0) => gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-dx), gpui::px(-dy))),
                Some(1) => gpui::ScrollDelta::Lines(gpui::point(-dx, -dy)),
                Some(2) => gpui::ScrollDelta::Pixels(gpui::point(gpui::px(-dx * f32::from(bounds.size.width)), gpui::px(-dy * f32::from(bounds.size.height)))),
                _ => return,
            };
            window.dispatch_event(gpui::PlatformInput::Scroll(gpui::ScrollEvent { position, delta, ..Default::default() }), cx);
        }
        _ => {}
    }
}
struct BrowserElement;
impl ComponentMaterializer for BrowserElement {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let argument = request.payload().downcast_ref::<ComponentArgument>().unwrap().clone();
        let state = request.with_state::<State, _>(&argument, Clone::clone)?;
        request.with_window_app(|window, cx| {
            #[cfg(test)]
            if state.borrow().url.starts_with("https://surface-test.invalid/") { return Ok(()); }
            create(&state, window, cx);
            Ok(())
        })?;
        let message = {
            let state = state.borrow();
            #[cfg(windows)]
            let unloaded = state.live.as_ref().is_some_and(|live| !live.enabled);
            #[cfg(not(windows))]
            let unloaded = false;
            state.error.clone().unwrap_or_else(|| if unloaded {
                "Live page unloaded.".into()
            } else {
                "Browser hidden while its surface is clipped or covered.".into()
            })
        };
        let element = div().relative().size_full()
            .child(div().absolute().size_full().p(gpui::px(16.)).child(message))
            .child(canvas(move |bounds, window, _| state.borrow_mut().layout(bounds, window), |_, _, _, _| {}).size_full());
        request.finish(element)
    }
}

pub fn components() -> FrozenComponentRegistry {
    let mut registry = ComponentRegistry::new(COMPONENT_REGISTRY_API_VERSION, "herdr-browser").unwrap();
    registry.register_state(StateDescriptor::new(
        "BrowserState", "HerdrBrowserState", vec![ArgumentDescriptor::new("url", ArgumentSchema::String)],
        |args, window, _cx| {
            let ComponentArgument::String(url) = &args[0] else { unreachable!() };
            if !policy::allows_navigation(url) { return Err("Expected an HTTP(S) URL without credentials".into()); }
            let state = Rc::new(RefCell::new(Browser { window: window.window_handle().window_id(), url: url.clone(), link_pane: Default::default(), #[cfg(windows)] live: None, native: None, #[cfg(not(target_os = "linux"))] context: None, error: None, hitbox: None, bounds: None, visible: false,
                #[cfg(windows)] creating: false, #[cfg(windows)] host: window.to_async(_cx), #[cfg(windows)] hwnd: None, #[cfg(windows)] holes: Vec::new() }));
            VIEWS.with_borrow_mut(|views| views.push(Rc::downgrade(&state)));
            Ok(Box::new(state))
        },
    ).with_documentation("A retained native browser. Pages have no Herdr IPC. HTTP(S) only; no popups or downloads.")
    .with_methods(vec![
        StateMethodDescriptor::new::<State>("navigate", "(url: string): void", |state, args, _, _| {
            let Some(ComponentDataValue::String(url)) = args.first() else { anyhow::bail!("Expected a URL") };
            anyhow::ensure!(policy::allows_navigation(url), "Expected an HTTP(S) URL without credentials");
            let mut state = state.borrow_mut();
            if let Some(view) = &state.native { view.load_url(url)?; }
            state.url = url.clone();
            state.error = None;
            Ok(ComponentDataValue::Null)
        }),
        StateMethodDescriptor::new::<State>("reload", "(): void", |state, _, _, _| {
            let mut state = state.borrow_mut();
            if let Some(view) = &state.native { view.reload()?; }
            state.error = None;
            Ok(ComponentDataValue::Null)
        }),
        StateMethodDescriptor::new::<State>("back", "(): void", |state, _, _, _| {
            if let Some(view) = &state.borrow().native { view.evaluate_script("history.back()")?; }
            Ok(ComponentDataValue::Null)
        }),
        StateMethodDescriptor::new::<State>("url", "(): string", |state, _, _, _| {
            let state = state.borrow();
            let url = match &state.native { Some(view) => view.url()?, None => state.url.clone() };
            Ok(ComponentDataValue::String(url))
        }).with_readonly(true),
        StateMethodDescriptor::new::<State>("error", "(): string | null", |state, _, _, _| {
            Ok(state.borrow().error.clone().map(ComponentDataValue::String).unwrap_or(ComponentDataValue::Null))
        }).with_readonly(true),
    ])).unwrap();
    registry.register(ComponentDescriptor::new("Browser", Arc::new(BrowserElement))
        .with_documentation("Native browser element. Retain BrowserState in init and render Browser(state).")
        .with_constructors(vec![ConstructorDescriptor::new("Browser", vec![ArgumentDescriptor::new("state", ArgumentSchema::Entity("HerdrBrowserState"))], |args| Ok(ComponentPayload::new(args[0].clone())))])
        .with_methods(vec![])).unwrap();
    #[cfg(windows)]
    {
        registry.register_state(StateDescriptor::new(
            "LivePageState", "HerdrLivePageState",
            vec![ArgumentDescriptor::new("sessionId", ArgumentSchema::String), ArgumentDescriptor::new("entryId", ArgumentSchema::String), ArgumentDescriptor::new("pageId", ArgumentSchema::String), ArgumentDescriptor::new("html", ArgumentSchema::String)],
            |args, window, cx| {
                let (ComponentArgument::String(session), ComponentArgument::String(entry), ComponentArgument::String(page), ComponentArgument::String(html)) = (&args[0], &args[1], &args[2], &args[3]) else { unreachable!() };
                if session.is_empty() || entry.is_empty() || page.is_empty() {
                    return Err("Session, entry and page identifiers must not be empty".into());
                }
                let (scheme, storage_key) = live_ids(session, entry, page);
                let state = Rc::new(RefCell::new(Browser {
                    window: window.window_handle().window_id(), url: format!("{scheme}://localhost/index.html"),
                    link_pane: Default::default(),
                    live: Some(LivePage { scheme, html: html.clone(), storage_key, height: None, geometry: None, enabled: true, near: false, generation: 0, messages: Rc::new(RefCell::new(Vec::new())), suspension: suspend::Suspension::new(), theme: Rc::new(live_theme::LiveTheme::default()) }),
                    native: None, context: None, error: None, hitbox: None, bounds: None, visible: false,
                    creating: false, host: window.to_async(cx), hwnd: None, holes: Vec::new(),
                }));
                VIEWS.with_borrow_mut(|views| views.push(Rc::downgrade(&state)));
                Ok(Box::new(state))
            },
        ).with_documentation("An isolated, retained live HTML page. Session and page IDs identify its persistent saved state.")
        .with_methods(vec![
            StateMethodDescriptor::new::<State>("height", "(): number | null", |state, _, _, _| {
                Ok(state.borrow().live.as_ref().and_then(|live| live.height).map(|height| ComponentDataValue::Number(logical_live_height(height, crate::settings::zoom()))).unwrap_or(ComponentDataValue::Null))
            }).with_readonly(true),
            StateMethodDescriptor::new::<State>("error", "(): string | null", |state, _, _, _| {
                Ok(state.borrow().error.clone().map(ComponentDataValue::String).unwrap_or(ComponentDataValue::Null))
            }).with_readonly(true),
            StateMethodDescriptor::new::<State>("setNear", "(near: boolean): void", |state, args, _, _| {
                let Some(ComponentDataValue::Boolean(near)) = args.first() else { anyhow::bail!("Expected a boolean proximity value") };
                let mut state = state.borrow_mut();
                if let Some(live) = &mut state.live { live.near = *near; }
                state.update_suspension();
                Ok(ComponentDataValue::Null)
            }),
            StateMethodDescriptor::new::<State>("unload", "(): void", |state, _, window, cx| {
                drain_live_messages(state, window, cx);
                let mut state = state.borrow_mut();
                if let Some(live) = &mut state.live {
                    live.enabled = false;
                    live.generation = live.generation.wrapping_add(1);
                    live.suspension.invalidate();
                    live.suspension = suspend::Suspension::new();
                    live.theme = Rc::new(live_theme::LiveTheme::default());
                }
                if let Some(view) = state.native.take() {
                    let context = state.context.take();
                    let hwnd = state.hwnd.take();
                    windows::close(&state.host, hwnd, view, context, false);
                }
                state.visible = false;
                state.holes.clear();
                crate::mods::request(crate::mods::Request::Refresh);
                window.refresh();
                Ok(ComponentDataValue::Null)
            }),
            StateMethodDescriptor::new::<State>("load", "(): void", |state, _, window, cx| {
                {
                    let mut state = state.borrow_mut();
                    if let Some(live) = &mut state.live { live.enabled = true; }
                    state.error = None;
                }
                create(state, window, cx);
                crate::mods::request(crate::mods::Request::Refresh);
                window.refresh();
                Ok(ComponentDataValue::Null)
            }),
        ])).unwrap();
        registry.register(ComponentDescriptor::new("LivePage", Arc::new(BrowserElement))
            .with_documentation("Render a LivePageState in a sized history row. To open an HTTP(S) link, use the native link context menu and confirm the address in Herdr.")
            .with_constructors(vec![ConstructorDescriptor::new("LivePage", vec![ArgumentDescriptor::new("state", ArgumentSchema::Entity("HerdrLivePageState"))], |args| Ok(ComponentPayload::new(args[0].clone())))])
            .with_methods(vec![])).unwrap();
    }
    embed::register(&mut registry);
    registry.register(crate::window::tab_dock_component()).unwrap();
    registry.register(crate::window::group_dock_component()).unwrap();
    registry.freeze().unwrap()
}
