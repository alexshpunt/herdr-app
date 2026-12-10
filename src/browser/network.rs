//! A second, fail-closed network boundary for untrusted live pages.
//! WebView2 can send a navigation request before NavigationStarting is cancelled.
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
        ICoreWebView2_22,
    },
    WebResourceRequestedEventHandler, take_pwstr,
};
use windows::{
    Win32::System::Com::IStream,
    core::{Interface, PWSTR, w},
};
use wry::WebViewExtWindows;

fn allowed_request(method: &str, uri: &str, origin: &str) -> bool {
    method == "GET"
        && (super::live_protocol::resource(uri, origin).is_some()
            || url::Url::parse(uri).is_ok_and(|url| matches!(url.scheme(), "data" | "blob")))
}

/// Install before initiating navigation; any registration error aborts creation.
pub(super) fn install(view: &wry::WebView, origin: String) -> windows::core::Result<()> {
    let webview = view.webview();
    let environment = view.environment();
    // SAFETY: all objects belong to this foreground thread. The response has no
    // body and can be reused for denied requests throughout this view's life.
    let blocked = unsafe {
        environment.CreateWebResourceResponse(
            None::<&IStream>,
            403,
            w!("Forbidden"),
            w!("Cache-Control: no-store\r\n"),
        )?
    };
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let allowed = (|| -> windows::core::Result<bool> {
            // SAFETY: invoked by WebView2 on the view's owning thread.
            let request = unsafe { args.Request()? };
            let mut raw = PWSTR::null();
            unsafe { request.Uri(&mut raw)? };
            let uri = take_pwstr(raw);

            let mut raw = PWSTR::null();
            unsafe { request.Method(&mut raw)? };
            let method = take_pwstr(raw);
            Ok(allowed_request(&method, &uri, &origin))
        })()
        .unwrap_or(false);
        if !allowed {
            // SAFETY: the response belongs to the same WebView2 environment.
            unsafe {
                args.SetResponse(&blocked)?;
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: registration occurs on the owning thread before navigation.
    unsafe {
        webview.add_WebResourceRequested(&handler, &mut token)?;
        if let Ok(v22) = webview.cast::<ICoreWebView2_22>() {
            v22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        } else {
            webview
                .AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_boundary_allows_only_packaged_live_page_resources() {
        let origin = "http://pierdr123.localhost";
        assert!(allowed_request(
            "GET",
            &format!("{origin}/index.html"),
            origin
        ));
        assert!(allowed_request(
            "GET",
            &format!("{origin}/assets/chart-4.5.1.umd.min.js"),
            origin
        ));
        assert!(allowed_request(
            "GET",
            &format!("{origin}/assets/beautiful-mermaid-1.1.3.mjs"),
            origin
        ));
        assert!(allowed_request(
            "GET",
            &format!("{origin}/assets/geist.ttf"),
            origin
        ));
        assert!(allowed_request(
            "GET",
            &format!("{origin}/assets/jetbrains-mono.ttf"),
            origin
        ));
        assert!(allowed_request("GET", "data:image/png;base64,AA==", origin));
        assert!(allowed_request(
            "GET",
            "blob:http://pierdr123.localhost/image",
            origin
        ));
        for (method, uri) in [
            ("GET", "https://cdn.jsdelivr.net/library.js"),
            ("GET", "https://unpkg.com/library.js"),
            ("GET", "https://cdnjs.cloudflare.com/library.js"),
            ("GET", "https://example.com/"),
            (
                "GET",
                "http://pierdr456.localhost/assets/chart-4.5.1.umd.min.js",
            ),
            ("GET", "http://pierdr123.localhost/assets/other.js"),
            (
                "GET",
                "http://pierdr123.localhost/assets/chart-4.5.1.umd.min.js?version=1",
            ),
            ("POST", "http://pierdr123.localhost/index.html"),
            (
                "POST",
                "http://pierdr123.localhost/assets/chart-4.5.1.umd.min.js",
            ),
            ("GET", "http://pierdr456.localhost/assets/geist.ttf"),
            ("GET", "http://pierdr123.localhost/assets/geist.ttf?other"),
            ("POST", "http://pierdr123.localhost/assets/geist.ttf"),
            ("GET", "not a url"),
        ] {
            assert!(!allowed_request(method, uri, origin), "{method} {uri}");
        }
    }
}
