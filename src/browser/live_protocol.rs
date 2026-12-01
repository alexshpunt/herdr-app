//! Windows live-page origin. The document is supplied by the host, never by
//! a server. WebView2 maps `pierdr://localhost/` to `http://pierdr.localhost/`;
//! Wry maps requests back to the custom scheme before calling the handler.
use std::{borrow::Cow, cell::Cell};
use wry::{
    WebContext, WebViewBuilder,
    http::{Request, Response, StatusCode},
};

// A response header is authoritative; document markup cannot relax it. The
// fixed CDNs are allowed by product policy. DNS rebinding of those domains is
// explicitly outside this policy's scope. `connect-src` is stricter than
// `self`: on Windows a same-origin WebSocket can bypass Wry's HTTP handler.
const CSP: &str = concat!(
    "default-src 'none'; ",
    "script-src 'self' 'unsafe-inline' https://cdn.jsdelivr.net https://unpkg.com https://cdnjs.cloudflare.com; ",
    "style-src 'self' 'unsafe-inline' https://cdn.jsdelivr.net https://unpkg.com https://cdnjs.cloudflare.com; ",
    "font-src 'self' https://cdn.jsdelivr.net https://unpkg.com https://cdnjs.cloudflare.com; ",
    "img-src 'self' data: blob: https://cdn.jsdelivr.net https://unpkg.com https://cdnjs.cloudflare.com; ",
    "connect-src 'none'; frame-src 'none'; form-action 'none'; ",
    "base-uri 'none'; object-src 'none'; worker-src 'none'"
);

fn document_response(
    request: &Request<Vec<u8>>,
    document_url: &str,
    html: &[u8],
) -> Response<Cow<'static, [u8]>> {
    if request.method() == wry::http::Method::GET && request.uri().to_string() == document_url {
        Response::builder()
            .status(StatusCode::OK)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", CSP)
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .body(Cow::Owned(html.to_vec()))
            .expect("static response headers are valid")
    } else {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header("Content-Security-Policy", "default-src 'none'")
            .header("Cache-Control", "no-store")
            .body(Cow::Borrowed(&[] as &[u8]))
            .expect("static response headers are valid")
    }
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
    let document_url = format!("{scheme}://localhost/index.html");
    let response_url = document_url.clone();
    let webview_url = format!("http://{scheme}.localhost/index.html");
    let initial_pending = Cell::new(true);
    WebViewBuilder::new_with_web_context(context)
        .with_custom_protocol(scheme, move |_, request| {
            document_response(&request, &response_url, &html)
        })
        .with_initialization_script(script)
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
    fn protocol_serves_only_get_document_with_host_policy() {
        let request = Request::builder()
            .uri(DOCUMENT_URL)
            .body(Vec::new())
            .unwrap();
        let response = document_response(&request, DOCUMENT_URL, b"<p>hello</p>");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-security-policy"], CSP);
        assert_eq!(response.body().as_ref(), b"<p>hello</p>");
        for (method, uri) in [
            ("POST", DOCUMENT_URL),
            ("GET", "pierdr://localhost/other"),
            ("GET", "pierdr://localhost/index.html?query"),
            ("GET", "pierdr://other/index.html"),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .body(Vec::new())
                .unwrap();
            assert_eq!(
                document_response(&request, DOCUMENT_URL, b"secret").status(),
                StatusCode::NOT_FOUND
            );
        }
        assert!(CSP.contains("connect-src 'none'"));
    }
}
