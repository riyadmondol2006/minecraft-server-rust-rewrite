//! Embedded single-page app (built by `npm run build` in `web/`, embedded by build.rs).

use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

const MISSING: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>mcrs-panel</title>
<meta name="viewport" content="width=device-width,initial-scale=1"></head>
<body><h1>mcrs-panel: frontend not built</h1>
<p>This binary was compiled without the web UI (<code>web/dist</code> was missing at build time).
The REST API under <code>/api/v1</code> works normally.</p>
<p>To build the UI: <code>cd web &amp;&amp; npm ci &amp;&amp; npm run build</code>, then rebuild with
<code>cargo build -p mc-panel --release</code>. See <code>docs/panel.md</code>.</p></body></html>"#;

pub fn has_frontend() -> bool {
    ASSETS.iter().any(|(p, _)| *p == "index.html")
}

fn find(path: &str) -> Option<&'static [u8]> {
    ASSETS.iter().find(|(p, _)| *p == path).map(|(_, d)| *d)
}

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if !has_frontend() {
        return ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], MISSING).into_response();
    }
    if let Some(data) = find(path).filter(|_| !path.is_empty()) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let mut r = (StatusCode::OK, data).into_response();
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_str(mime.as_ref()).unwrap_or(HeaderValue::from_static("application/octet-stream")),
        );
        // Vite emits content-hashed file names under assets/.
        let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        return r;
    }
    if path.starts_with("api/") || path.starts_with("assets/") {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    // SPA fallback.
    let mut r = (StatusCode::OK, find("index.html").unwrap_or_default()).into_response();
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    r
}
