//! A live page can suggest a destination via WebView2's native link hit test.
//! Only selecting our native menu item creates a request for host confirmation.
use super::Browser;
use gpui::AsyncWindowContext;
use std::{cell::RefCell, rc::Weak};
use url::Url;
use webview2_com::{
    ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND, ICoreWebView2_2, ICoreWebView2_11,
        ICoreWebView2Environment9,
    },
    take_pwstr,
};
use windows::{
    Win32::System::Com::IStream,
    core::{BOOL, Interface, PWSTR, w},
};
use wry::WebViewExtWindows;

#[derive(Clone)]
pub(super) struct Source {
    state: Weak<RefCell<Browser>>,
    generation: u64,
}

impl Source {
    pub(super) fn new(state: Weak<RefCell<Browser>>, generation: u64) -> Self {
        Self { state, generation }
    }

    fn is_current(&self, require_visible: bool) -> bool {
        self.state.upgrade().is_some_and(|state| {
            let Ok(state) = state.try_borrow() else {
                return false;
            };
            (!require_visible || state.visible)
                && state.error.is_none()
                && state.native.is_some()
                && state
                    .live
                    .as_ref()
                    .is_some_and(|live| live.enabled && live.generation == self.generation)
        })
    }
}

/// No mod command or page IPC can construct one of these.
pub(crate) struct LiveLink {
    source: Source,
    url: Url,
}

impl LiveLink {
    pub(crate) fn is_current(&self, require_visible: bool) -> bool {
        self.source.is_current(require_visible)
    }

    pub(crate) fn url(&self) -> &str {
        self.url.as_str()
    }

    pub(crate) fn display_url(&self) -> String {
        let url = self.url();
        if url.len() <= URL_DISPLAY_COLUMNS {
            return url.to_owned();
        }
        let lines: Vec<_> = url
            .as_bytes()
            .chunks(URL_DISPLAY_COLUMNS)
            .map(|line| std::str::from_utf8(line).expect("canonical link is ASCII"))
            .collect();
        format!("{}\n\n(Line breaks added for display.)", lines.join("\n"))
    }
}

// Fit the entire canonical destination in the native dialog, never elide it.
const URL_DISPLAY_COLUMNS: usize = 48;
const MAX_URL_BYTES: usize = 16 * URL_DISPLAY_COLUMNS;

fn destination(input: &str) -> Option<Url> {
    if input.len() > MAX_URL_BYTES || input.chars().any(char::is_control) {
        return None;
    }
    let url = super::policy::http_url(input)?;
    let host = url.host_str()?.trim_end_matches('.');
    let private = host
        .strip_prefix("pierdr")
        .and_then(|host| host.strip_suffix(".localhost"))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    (!private && url.as_str().len() <= MAX_URL_BYTES && url.as_str().is_ascii()).then_some(url)
}

pub(super) fn install(
    view: &wry::WebView,
    source: Source,
    cx: AsyncWindowContext,
) -> windows::core::Result<()> {
    let webview = view.webview().cast::<ICoreWebView2_11>()?;
    let handler = ContextMenuRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(sender), Some(args)) = (sender, args) else {
            return Ok(());
        };
        if !source.is_current(true) {
            return Ok(());
        }

        // SAFETY: WebView2 invokes both callbacks on the view's owning thread.
        // The returned URI is COM-allocated; take_pwstr frees it.
        unsafe {
            let target = args.ContextMenuTarget()?;
            let mut has_link = BOOL::default();
            target.HasLinkUri(&mut has_link)?;
            if !has_link.as_bool() {
                return Ok(());
            }
            let mut raw = PWSTR::null();
            target.LinkUri(&mut raw)?;
            let Some(url) = destination(&take_pwstr(raw)) else {
                return Ok(());
            };

            let environment = sender
                .cast::<ICoreWebView2_2>()?
                .Environment()?
                .cast::<ICoreWebView2Environment9>()?;
            let item = environment.CreateContextMenuItem(
                w!("Open link in Herdr tab…"),
                None::<&IStream>,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
            )?;
            // Bind the immutable URL to this item, not to mutable state shared
            // across menus. Do not retain WebView2 event args or the source view.
            let mut link = Some(LiveLink {
                source: source.clone(),
                url,
            });
            let cx = cx.clone();
            let selected = CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                if let Some(link) = link.take().filter(|link| link.is_current(true)) {
                    // A native dialog must not start inside a WebView2 callback.
                    cx.spawn(async move |cx| {
                        crate::window::AppWindow::open_live_link(cx, link).await;
                    })
                    .detach();
                }
                Ok(())
            }));
            item.add_CustomItemSelected(&selected, &mut 0)?;
            args.MenuItems()?.InsertValueAtIndex(0, &item)?;
        }
        Ok(())
    }));
    // SAFETY: registration occurs on the owning thread before navigation.
    unsafe { webview.add_ContextMenuRequested(&handler, &mut 0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_prompt_shows_the_entire_destination_without_changing_the_opened_url() {
        let expected = format!("https://example.test/{}?q=a&v=2#last", "a".repeat(90));
        let link = LiveLink {
            source: Source::new(Weak::new(), 0),
            url: destination(&expected).unwrap(),
        };
        let details = link.display_url();
        let (wrapped, _) = details.split_once("\n\n").unwrap();
        assert_eq!(wrapped.lines().collect::<String>(), expected);
        assert!(
            wrapped
                .lines()
                .all(|line| line.len() <= URL_DISPLAY_COLUMNS)
        );
        assert_eq!(link.url(), expected);
        assert!(
            !link.is_current(false),
            "a dropped page cannot open its link"
        );
    }
    #[test]
    fn only_a_displayable_non_private_http_destination_can_be_confirmed() {
        let url = destination("HTTPS://Bücher.example:443/a%20b?q=2#here").unwrap();
        assert_eq!(url.as_str(), "https://xn--bcher-kva.example/a%20b?q=2#here");
        assert!(destination("http://example.test/").is_some());
        for url in [
            "/relative",
            "mailto:docs@example.test",
            "file:///example.txt",
            "https://reader:password@example.test/",
            "https://example.test/line\nbreak",
            "pierdrabcd://localhost/index.html",
            "http://pierdr0123456789abcdef0123456789abcdef.localhost/index.html",
            "https://PIERDR0123456789ABCDEF0123456789ABCDEF.LOCALHOST.:8080/",
        ] {
            assert!(destination(url).is_none(), "{url}");
        }
        assert!(
            destination(&format!(
                "https://example.test/{}",
                "a".repeat(MAX_URL_BYTES)
            ))
            .is_none()
        );
    }
}
