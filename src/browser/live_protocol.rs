//! Windows live-page origin. The document is supplied by the host, never by
//! a server. WebView2 maps `pierdr://localhost/` to `http://pierdr.localhost/`;
//! Wry maps requests back to the custom scheme before calling the handler.
use super::live_theme::Snapshot;
use std::{borrow::Cow, cell::Cell};
use wry::{
    WebContext, WebViewBuilder,
    http::{Request, Response, StatusCode},
};

// A response header is authoritative; document markup cannot relax it.
// Only the packaged scripts and font are loadable from this view's origin.
// Do not permit same-origin connections: on Windows a WebSocket can bypass
// Wry's HTTP handler.
const CSP: &str = concat!(
    "default-src 'none'; ",
    "script-src 'self' 'unsafe-inline'; ",
    "style-src 'unsafe-inline'; ",
    "font-src 'self'; ",
    "img-src data: blob:; ",
    "connect-src 'none'; frame-src 'none'; form-action 'none'; ",
    "base-uri 'none'; object-src 'none'; worker-src 'none'"
);

const DOCUMENT_PATH: &str = "/index.html";

pub(super) fn webview_origin(scheme: &str) -> String {
    format!("http://{scheme}.localhost")
}

pub(super) fn document_url(origin: &str) -> String {
    format!("{origin}{DOCUMENT_PATH}")
}

pub(super) enum Resource {
    Document,
    Script(&'static [u8]),
    Font(&'static [u8]),
}

/// The Wry protocol and the WebView2 request filter use the same allowlist.
/// Match the full suffix, not a decoded path, so queries and other resource
/// names do not qualify. `origin` is supplied by the host, never by the page.
pub(super) fn resource(uri: &str, origin: &str) -> Option<Resource> {
    match uri.strip_prefix(origin)? {
        DOCUMENT_PATH => Some(Resource::Document),
        "/assets/geist.ttf" => Some(Resource::Font(include_bytes!(
            "../../assets/fonts/Geist.ttf"
        ))),
        "/assets/jetbrains-mono.ttf" => Some(Resource::Font(include_bytes!(
            "../../assets/fonts/JetBrainsMono-Variable.ttf"
        ))),
        "/assets/chart-4.5.1.umd.min.js" => Some(Resource::Script(include_bytes!(
            "../../assets/live-page/chart-4.5.1.umd.min.js"
        ))),
        "/assets/beautiful-mermaid-1.1.3.mjs" => Some(Resource::Script(include_bytes!(
            "../../assets/live-page/beautiful-mermaid-1.1.3.mjs"
        ))),
        _ => None,
    }
}

fn response(request: &Request<Vec<u8>>, origin: &str, html: &[u8]) -> Response<Cow<'static, [u8]>> {
    let resource = if request.method() == wry::http::Method::GET {
        resource(&request.uri().to_string(), origin)
    } else {
        None
    };
    let response = Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");
    match resource {
        Some(Resource::Document) => response
            .status(StatusCode::OK)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", CSP)
            .body(Cow::Owned(html.to_vec())),
        Some(Resource::Script(js)) => response
            .status(StatusCode::OK)
            .header("Content-Type", "text/javascript; charset=utf-8")
            .body(Cow::Borrowed(js)),
        Some(Resource::Font(font)) => response
            .status(StatusCode::OK)
            .header("Content-Type", "font/ttf")
            .body(Cow::Borrowed(font)),
        None => response
            .status(StatusCode::NOT_FOUND)
            .header("Content-Security-Policy", "default-src 'none'")
            .body(Cow::Borrowed(&[] as &[u8])),
    }
    .expect("static response headers are valid")
}

/// Allow exactly the first navigation, which is Wry's own initial load. A
/// same-URL reload or meta refresh is a navigation too and must not reopen it.
fn initial_navigation(url: &str, document_url: &str, initial_pending: &Cell<bool>) -> bool {
    if url == document_url && initial_pending.get() {
        initial_pending.set(false);
        true
    } else {
        false
    }
}

pub(super) fn builder<'a>(
    context: &'a mut WebContext,
    scheme: String,
    html: String,
    initial_state: serde_json::Value,
    theme: &Snapshot,
    ipc: impl Fn(String) + 'static,
) -> WebViewBuilder<'a> {
    // Parsing JSON instead of emitting an object literal preserves `__proto__`
    // properties. The serialization is JavaScript source, not HTML markup.
    let state_json = serde_json::to_string(&initial_state).expect("JSON value serializes");
    let state_literal = serde_json::to_string(&state_json).expect("JSON string serializes");
    let script = format!(
        "const __pierdrInitialState = JSON.parse({state_literal});\n{}",
        include_str!("live_bridge.js")
    );
    let html = html.into_bytes();
    let origin = format!("{scheme}://localhost");
    let webview_url = document_url(&webview_origin(&scheme));
    let initial_pending = Cell::new(true);
    WebViewBuilder::new_with_web_context(context)
        .with_custom_protocol(scheme, move |_, request| response(&request, &origin, &html))
        .with_initialization_script(theme.script())
        .with_initialization_script(script)
        .with_background_color(theme.background())
        .with_ipc_handler(move |request| ipc(request.into_body()))
        .with_navigation_handler(move |url| {
            initial_navigation(&url, &webview_url, &initial_pending)
        })
        // Untrusted script can request a popup without a user gesture. Routing
        // it to a normal browser would bypass the page's network policy.
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_devtools(false)
        .with_visible(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "pierdr://localhost";
    const DOCUMENT_URL: &str = "pierdr://localhost/index.html";
    const WEBVIEW_DOCUMENT_URL: &str = "http://pierdr.localhost/index.html";

    #[test]
    fn only_initial_document_navigation_is_allowed() {
        let pending = Cell::new(true);
        assert!(!initial_navigation(
            "http://127.0.0.1/",
            WEBVIEW_DOCUMENT_URL,
            &pending
        ));
        assert!(!initial_navigation(
            "http://pierdr.localhost/index.html#other",
            WEBVIEW_DOCUMENT_URL,
            &pending
        ));
        assert!(initial_navigation(
            WEBVIEW_DOCUMENT_URL,
            WEBVIEW_DOCUMENT_URL,
            &pending
        ));
        assert!(!initial_navigation(
            WEBVIEW_DOCUMENT_URL,
            WEBVIEW_DOCUMENT_URL,
            &pending
        ));
        assert!(!initial_navigation(
            "https://example.com/",
            WEBVIEW_DOCUMENT_URL,
            &pending
        ));
    }

    #[test]
    fn protocol_serves_get_document_with_local_only_policy() {
        let request = Request::builder()
            .uri(DOCUMENT_URL)
            .body(Vec::new())
            .unwrap();
        let response = response(&request, ORIGIN, b"<p>hello</p>");
        assert_eq!(response.status(), StatusCode::OK);
        let policy = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        assert_eq!(
            policy.split("; ").find(|d| d.starts_with("script-src ")),
            Some("script-src 'self' 'unsafe-inline'")
        );
        assert_eq!(
            policy.split("; ").find(|d| d.starts_with("font-src ")),
            Some("font-src 'self'")
        );
        assert!(policy.contains("connect-src 'none'"));
        assert!(!policy.contains("https:"));
        assert_eq!(response.body().as_ref(), b"<p>hello</p>");
    }

    #[test]
    fn protocol_serves_only_the_bundled_typeface_at_its_exact_path() {
        let font = "/assets/geist.ttf";
        for (method, origin, suffix, allowed) in [
            ("GET", ORIGIN, font, true),
            ("POST", ORIGIN, font, false),
            ("GET", ORIGIN, "/assets/geist.ttf?other", false),
            ("GET", ORIGIN, "/assets/other.ttf", false),
            ("GET", "pierdr://other", font, false),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(format!("{origin}{suffix}"))
                .body(Vec::new())
                .unwrap();
            let response = response(&request, ORIGIN, b"");
            if allowed {
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(response.headers()["content-type"], "font/ttf");
                assert_eq!(response.headers()["x-content-type-options"], "nosniff");
                assert_eq!(
                    response.body().as_ref(),
                    include_bytes!("../../assets/fonts/Geist.ttf")
                );
            } else {
                assert_eq!(
                    response.status(),
                    StatusCode::NOT_FOUND,
                    "{method} {origin}{suffix}"
                );
            }
        }
    }

    #[test]
    fn protocol_serves_bundled_javascript_at_exact_versioned_paths() {
        for (path, content) in [
            ("/assets/chart-4.5.1.umd.min.js", "Chart.js v4.5.1"),
            ("/assets/beautiful-mermaid-1.1.3.mjs", "renderMermaidSVG"),
        ] {
            let request = Request::builder()
                .uri(format!("{ORIGIN}{path}"))
                .body(Vec::new())
                .unwrap();
            let response = response(&request, ORIGIN, b"<p>hello</p>");
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers()["content-type"],
                "text/javascript; charset=utf-8"
            );
            assert_eq!(response.headers()["x-content-type-options"], "nosniff");
            assert!(
                std::str::from_utf8(response.body())
                    .unwrap()
                    .contains(content),
                "{path}"
            );
        }
        for (method, uri) in [
            ("POST", DOCUMENT_URL),
            ("GET", "pierdr://localhost/index.html?version=1"),
            ("GET", "pierdr://other/index.html"),
            ("GET", "pierdr://localhost/assets/other.js"),
            (
                "GET",
                "pierdr://localhost/assets/chart-4.5.1.umd.min.js?version=1",
            ),
            ("POST", "pierdr://localhost/assets/chart-4.5.1.umd.min.js"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .body(Vec::new())
                .unwrap();
            assert_eq!(
                response(&request, ORIGIN, b"<p>hello</p>").status(),
                StatusCode::NOT_FOUND,
                "{method} {uri}"
            );
        }
    }
}
