//! Defaults for an isolated live document, not the shared WebView2 profile.
use super::suspend::Suspension;
use crate::settings::{self, Theme};
use crate::ui_scale::{self, Typography};
use gpui::{AsyncWindowContext, ForegroundExecutor};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use webview2_com::{
    DOMContentLoadedEventHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_COLOR, ICoreWebView2_2, ICoreWebView2Controller2,
    },
};
use windows::core::{HSTRING, Interface};
use wry::WebViewExtWindows;

pub(super) struct Snapshot {
    dark: bool,
    typography: Rc<Typography>,
    colors: Rc<Theme>,
}

impl Snapshot {
    pub(super) fn current() -> Self {
        Self {
            dark: settings::get().dark,
            typography: ui_scale::typography(),
            colors: settings::theme(),
        }
    }

    fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.colors, &other.colors)
            && self.dark == other.dark
            && Rc::ptr_eq(&self.typography, &other.typography)
    }

    pub(super) fn background(&self) -> wry::RGBA {
        // Resolved colors are hexadecimal #rrggbb[aa]. The WebView2 default
        // background is opaque (the document can set its own CSS background).
        let color = &self.colors["background"];
        let rgb = u32::from_str_radix(&color[1..7], 16).expect("resolved background is hex");
        ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }

    pub(super) fn script(&self) -> String {
        let roles = &self.typography.roles;
        let options = serde_json::json!({
            "dark": self.dark,
            "zoom": self.typography.zoom,
            "body": roles["chat.body"],
            "h1": roles["chat.h1"],
            "h2": roles["chat.h2"],
            "h3": roles["chat.h3"],
            "inlineCode": roles["code.inline"],
            "blockCode": roles["code.block"],
            "strongWeight": self.typography.weights.strong,
            "faceWeightRange": format!("{} {}", settings::fonts::WEIGHT_RANGE.start(), settings::fonts::WEIGHT_RANGE.end()),
            "bundledFaces": {
                (settings::fonts::INTERFACE_FAMILY): "geist",
                (settings::DEFAULT_FONT): "jetbrains-mono",
            },
            "background": self.colors["background"],
            "foreground": self.colors["foreground"],
            "accent": self.colors["accent"],
            "dim": self.colors["dim"],
            "raised": self.colors["raised"],
            "input": self.colors["input"],
            "ring": self.colors["ring"],
        });
        format!(
            "\n;{}({options});",
            include_str!("live_theme.js").trim_end()
        )
    }
}

#[derive(Default)]
pub(super) struct LiveTheme {
    ready: Cell<bool>,
    queued: Cell<bool>,
    applied: RefCell<Option<Snapshot>>,
}

impl LiveTheme {
    pub(super) fn install(
        self: &Rc<Self>,
        view: &wry::WebView,
        initial: Snapshot,
        cx: AsyncWindowContext,
    ) -> windows::core::Result<()> {
        self.applied.replace(Some(initial));
        let state = self.clone();
        let handler = DOMContentLoadedEventHandler::create(Box::new(move |_, _| {
            state.ready.set(true);
            // Settings may have changed while WebView2 was creating or parsing.
            cx.spawn(async move |cx| {
                let _ = cx.update(|window, _| window.refresh());
            })
            .detach();
            Ok(())
        }));
        let view = view.webview().cast::<ICoreWebView2_2>()?;
        // SAFETY: called before navigation on the owning foreground thread.
        unsafe { view.add_DOMContentLoaded(&handler, &mut 0) }
    }

    pub(super) fn refresh(
        self: &Rc<Self>,
        executor: &ForegroundExecutor,
        view: &wry::WebView,
        suspension: Rc<Suspension>,
    ) {
        if !self.ready.get() || !suspension.is_active() || self.queued.get() {
            return;
        }
        let next = Snapshot::current();
        if self
            .applied
            .borrow()
            .as_ref()
            .is_some_and(|old| old.same(&next))
        {
            return;
        }
        self.queued.set(true);
        let state = self.clone();
        let webview = view.webview();
        let controller = view.controller();
        executor
            .spawn(async move {
                state.queued.set(false);
                // A page may have been hidden or unloaded after the frame.
                if !suspension.is_active() {
                    return;
                }
                let next = Snapshot::current();
                let (r, g, b, a) = next.background();
                if let Ok(controller) = controller.cast::<ICoreWebView2Controller2>() {
                    // SAFETY: this is the live controller's owning thread.
                    let _ = unsafe {
                        controller.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                            R: r,
                            G: g,
                            B: b,
                            A: a,
                        })
                    };
                }
                let script = HSTRING::from(next.script());
                let callback = ExecuteScriptCompletedHandler::create(Box::new(|result, _| {
                    if let Err(error) = result {
                        tracing::warn!(%error, "live page theme update failed");
                    }
                    Ok(())
                }));
                // SAFETY: WebView2 is used on its owning foreground thread,
                // outside of an App update or Browser borrow.
                if let Err(error) = unsafe { webview.ExecuteScript(&script, &callback) } {
                    tracing::warn!(%error, "live page theme update could not be queued");
                } else {
                    state.applied.replace(Some(next));
                }
            })
            .detach();
    }
}
