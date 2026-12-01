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

fn allowed_request(uri: &str, document: &str) -> bool {
    if uri == document {
        return true;
    }
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    if matches!(url.scheme(), "data" | "blob") {
        return true;
    }
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some("cdn.jsdelivr.net" | "unpkg.com" | "cdnjs.cloudflare.com")
        )
}

/// Install before initiating navigation; any registration error aborts creation.
pub(super) fn install(view: &wry::WebView, document: String) -> windows::core::Result<()> {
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
            unsafe {
                request.Uri(&mut raw)?;
            }
            Ok(allowed_request(&take_pwstr(raw), &document))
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
    fn network_boundary_allows_only_document_and_fixed_https_cdns() {
        let doc = "http://pierdr123.localhost/index.html";
        assert!(allowed_request(doc, doc));
        assert!(allowed_request("https://cdn.jsdelivr.net/lib.js", doc));
        assert!(allowed_request("https://unpkg.com/package", doc));
        assert!(allowed_request("data:image/png;base64,AA==", doc));
        for uri in [
            "http://127.0.0.1:18764/meta-refresh",
            "http://192.168.0.251:18764/x",
            "https://example.com/",
            "https://cdn.jsdelivr.net.evil.example/a",
            "https://cdn.jsdelivr.net:444/a",
            "https://user@unpkg.com/a",
            "http://unpkg.com/a",
            "not a url",
        ] {
            assert!(!allowed_request(uri, doc), "{uri}");
        }
    }
}
