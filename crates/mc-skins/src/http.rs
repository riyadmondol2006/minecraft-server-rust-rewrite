//! HTTP plumbing: client construction, error mapping, and the SSRF-safe image downloader.

use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, Proxy, StatusCode, Url, redirect};

use crate::config::RequestConfig;
use crate::error::SkinError;
use crate::png::{MAX_SKIN_BYTES, validate_skin_png};
use crate::ssrf::{GuardedResolver, check_url};

/// Maximum redirect hops followed by the downloader.
const MAX_REDIRECTS: usize = 3;

/// Build a client, trusting the system certificate store; if that cannot be used (no
/// `ca-certificates` installed: minimal VPS/LXC/container images), fall back to the bundled
/// Mozilla root set instead of failing (the server and panel refused to start there).
pub fn build_client(make: impl Fn() -> reqwest::ClientBuilder) -> reqwest::Result<Client> {
    match make().build() {
        Ok(c) => Ok(c),
        Err(e) => {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                tracing::warn!(
                    "system TLS certificate store unavailable ({e}); using the bundled Mozilla root certificates (install the ca-certificates package to use the system store)"
                )
            });
            let roots = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c).ok());
            make().tls_certs_only(roots).build()
        }
    }
}

/// Request settings shared by all providers (`[skins.request]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpSettings {
    pub timeout: Duration,
    pub user_agent: String,
    pub proxy: Option<(String, u16)>,
}

impl HttpSettings {
    pub fn from_config(cfg: &RequestConfig) -> Self {
        Self { timeout: cfg.timeout_duration(), user_agent: cfg.effective_user_agent(), proxy: cfg.parsed_proxy() }
    }
}

impl Default for HttpSettings {
    fn default() -> Self {
        Self::from_config(&RequestConfig::default())
    }
}

fn proxy_for(settings: &HttpSettings) -> Result<Option<Proxy>, SkinError> {
    match &settings.proxy {
        None => Ok(None),
        Some((host, port)) => {
            let url = if host.contains(':') && !host.starts_with('[') {
                format!("http://[{host}]:{port}")
            } else {
                format!("http://{host}:{port}")
            };
            Proxy::all(url).map(Some).map_err(|e| SkinError::Http(format!("invalid proxy: {e}")))
        }
    }
}

/// Client for the fixed, trusted API endpoints (Mojang, Ely.by, MineSkin).
pub fn build_api_client(settings: &HttpSettings) -> Result<Client, SkinError> {
    let proxy = proxy_for(settings)?;
    build_client(|| {
        let mut b = Client::builder()
            .user_agent(settings.user_agent.clone())
            .timeout(settings.timeout)
            .connect_timeout(settings.timeout)
            .redirect(redirect::Policy::limited(3));
        if let Some(p) = proxy.clone() {
            b = b.proxy(p);
        }
        b
    })
    .map_err(|e| SkinError::Http(format!("cannot build HTTP client: {e}")))
}

/// Map a non-success status to an error (`WebUtils.throwOnClientErrors` + 5xx check).
pub fn status_error(status: StatusCode, retry_after: Option<Duration>) -> SkinError {
    match status.as_u16() {
        400 => SkinError::Http("bad request".into()),
        401 => SkinError::Http("unauthorized".into()),
        403 => SkinError::Http("forbidden".into()),
        404 => SkinError::NotFound("not found".into()),
        405 => SkinError::Http("method not allowed".into()),
        408 => SkinError::Timeout,
        429 => SkinError::RateLimited { retry_after },
        s if s >= 500 => SkinError::Http(format!("server error {s}")),
        s => SkinError::Http(format!("unexpected status code {s}")),
    }
}

/// `Retry-After` in seconds (HTTP-date form is not used by these APIs).
pub fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim().parse::<u64>().ok().map(|s| Duration::from_secs(s.min(3600)))
}

/// Read a response body but never more than `limit` bytes.
pub async fn read_limited(mut resp: reqwest::Response, limit: usize) -> Result<Vec<u8>, SkinError> {
    if resp.content_length().is_some_and(|l| l > limit as u64) {
        return Err(SkinError::InvalidArgument(format!("response is larger than {limit} bytes")));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(SkinError::from_reqwest)? {
        if out.len() + chunk.len() > limit {
            return Err(SkinError::InvalidArgument(format!("response is larger than {limit} bytes")));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Downloads skin images from user-supplied URLs without being usable as an SSRF proxy.
///
/// * http/https only, no credentials, no literal private addresses / local names;
/// * every DNS answer is validated by [`GuardedResolver`] (the validated address is the one
///   connected to, so DNS rebinding cannot swap in a private address);
/// * redirects (max 3) are re-validated hop by hop;
/// * at most 1 MiB is read, the result must be a valid 64×64 / 64×32 PNG.
///
/// With an explicit `request.proxy` the *proxy* resolves and connects, so the DNS answer cannot
/// be pinned; the host is still resolved and validated beforehand (best effort).
#[derive(Clone)]
pub struct Downloader {
    client: Client,
    resolver: GuardedResolver,
    via_proxy: bool,
}

impl Downloader {
    pub fn new(settings: &HttpSettings) -> Result<Self, SkinError> {
        Self::with_resolver(settings, GuardedResolver::new())
    }

    pub(crate) fn with_resolver(settings: &HttpSettings, resolver: GuardedResolver) -> Result<Self, SkinError> {
        let via_proxy = settings.proxy.is_some();
        let proxy = proxy_for(settings)?;
        let client = build_client(|| {
            let policy = redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    return attempt.error("too many redirects");
                }
                match check_url(attempt.url()) {
                    Ok(()) => attempt.follow(),
                    Err(e) => attempt.error(e),
                }
            });
            let mut b = Client::builder()
                .user_agent(settings.user_agent.clone())
                .timeout(settings.timeout)
                .connect_timeout(settings.timeout)
                .redirect(policy)
                .dns_resolver(Arc::new(resolver.clone()))
                .no_proxy();
            if let Some(p) = proxy.clone() {
                b = b.proxy(p);
            }
            b
        })
        .map_err(|e| SkinError::Http(format!("cannot build HTTP client: {e}")))?;
        Ok(Self { client, resolver, via_proxy })
    }

    /// Fetch and validate a skin PNG.
    pub async fn fetch_png(&self, url: &Url) -> Result<Vec<u8>, SkinError> {
        check_url(url)?;
        if self.via_proxy
            && let Some(url::Host::Domain(d)) = url.host()
        {
            self.resolver.resolve_checked(d, url.port_or_known_default().unwrap_or(80)).await?;
        }
        let resp = self.client.get(url.clone()).send().await.map_err(map_send_error)?;
        if !resp.status().is_success() {
            return Err(status_error(resp.status(), retry_after(resp.headers())));
        }
        let bytes = read_limited(resp, MAX_SKIN_BYTES).await?;
        validate_skin_png(&bytes)?;
        Ok(bytes)
    }
}

/// A redirect or DNS refusal from our own guard travels inside the reqwest error chain.
fn map_send_error(e: reqwest::Error) -> SkinError {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&e);
    while let Some(err) = source {
        if let Some(SkinError::InvalidArgument(m)) = err.downcast_ref::<SkinError>() {
            return SkinError::InvalidArgument(m.clone());
        }
        source = err.source();
    }
    SkinError::from_reqwest(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_client_falls_back_to_bundled_roots() {
        // fails without `tls_certs_only` (like a missing system store), works with it: the
        // fallback path must produce a client instead of an error
        assert!(Client::builder().tls_danger_accept_invalid_hostnames(true).build().is_err());
        assert!(build_client(|| Client::builder().tls_danger_accept_invalid_hostnames(true)).is_ok());
        assert!(!webpki_root_certs::TLS_SERVER_ROOT_CERTS.is_empty());
    }
    use crate::png::test_png;
    use axum::Router;
    use axum::http::{HeaderValue, StatusCode as AxStatus, header};
    use axum::routing::get;
    use std::net::SocketAddr;

    pub(crate) async fn serve(app: Router) -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    fn test_downloader() -> Downloader {
        Downloader::with_resolver(&HttpSettings::default(), GuardedResolver::pinned_loopback(TEST_HOST)).unwrap()
    }

    // The literal-address check (`check_url`) rejects 127.0.0.1, so tests reach the local
    // server through a host *name* that resolves to loopback via the exempted resolver.
    const TEST_HOST: &str = "skins.test-host.example";

    fn local_url(addr: SocketAddr, path: &str) -> Url {
        Url::parse(&format!("http://{TEST_HOST}:{}{path}", addr.port())).unwrap()
    }

    #[test]
    fn status_mapping() {
        assert!(matches!(status_error(StatusCode::NOT_FOUND, None), SkinError::NotFound(_)));
        assert!(matches!(
            status_error(StatusCode::TOO_MANY_REQUESTS, Some(Duration::from_secs(3))),
            SkinError::RateLimited { retry_after: Some(_) }
        ));
        assert!(matches!(status_error(StatusCode::BAD_GATEWAY, None), SkinError::Http(m) if m.contains("502")));
    }

    #[tokio::test]
    async fn literal_private_urls_never_connect() {
        let d = Downloader::new(&HttpSettings::default()).unwrap();
        for u in [
            "http://127.0.0.1:9/a.png",
            "http://[::1]:9/a.png",
            "http://169.254.169.254/",
            "http://10.1.1.1/",
            "file:///etc/passwd",
            "http://localhost:9/",
        ] {
            let e = d.fetch_png(&Url::parse(u).unwrap()).await.unwrap_err();
            assert!(matches!(e, SkinError::InvalidArgument(_)), "{u}: {e:?}");
        }
    }

    #[tokio::test]
    async fn downloads_valid_png_and_enforces_limits() {
        let png = test_png(64, 64);
        let big = vec![0u8; MAX_SKIN_BYTES + 10];
        let app = Router::new()
            .route(
                "/ok.png",
                get({
                    let png = png.clone();
                    move || {
                        let png = png.clone();
                        async move { png }
                    }
                }),
            )
            .route(
                "/big.png",
                get(move || {
                    let big = big.clone();
                    async move { big }
                }),
            )
            .route("/html", get(|| async { "<html>nope</html>" }))
            .route("/wrong-size.png", get(|| async { test_png(128, 128) }))
            .route("/missing", get(|| async { AxStatus::NOT_FOUND }))
            .route("/limited", get(|| async { (AxStatus::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, HeaderValue::from_static("7"))]) }));
        let addr = serve(app).await;
        let d = test_downloader();
        assert_eq!(d.fetch_png(&local_url(addr, "/ok.png")).await.unwrap(), png);
        assert!(matches!(d.fetch_png(&local_url(addr, "/big.png")).await, Err(SkinError::InvalidArgument(_))));
        assert!(matches!(d.fetch_png(&local_url(addr, "/html")).await, Err(SkinError::InvalidArgument(_))));
        assert!(matches!(d.fetch_png(&local_url(addr, "/wrong-size.png")).await, Err(SkinError::InvalidArgument(_))));
        assert!(matches!(d.fetch_png(&local_url(addr, "/missing")).await, Err(SkinError::NotFound(_))));
        assert!(matches!(
            d.fetch_png(&local_url(addr, "/limited")).await,
            Err(SkinError::RateLimited { retry_after: Some(r) }) if r == Duration::from_secs(7)
        ));
    }

    #[tokio::test]
    async fn redirects_to_private_addresses_are_refused() {
        let png = test_png(64, 64);
        let app = Router::new()
            .route(
                "/ok.png",
                get({
                    let png = png.clone();
                    move || {
                        let png = png.clone();
                        async move { png }
                    }
                }),
            )
            .route("/to-metadata", get(|| async { (AxStatus::FOUND, [(header::LOCATION, "http://169.254.169.254/latest/meta-data")]) }))
            .route("/to-loopback", get(|| async { (AxStatus::FOUND, [(header::LOCATION, "http://127.0.0.1:1/x.png")]) }))
            .route("/to-v6", get(|| async { (AxStatus::MOVED_PERMANENTLY, [(header::LOCATION, "http://[::ffff:10.0.0.1]/x.png")]) }))
            .route("/to-file", get(|| async { (AxStatus::FOUND, [(header::LOCATION, "file:///etc/passwd")]) }))
            .route("/loop", get(|| async { (AxStatus::FOUND, [(header::LOCATION, "/loop")]) }))
            .route("/hop1", get(|| async { (AxStatus::FOUND, [(header::LOCATION, "/ok.png")]) }));
        let addr = serve(app).await;
        let d = test_downloader();
        for p in ["/to-metadata", "/to-loopback", "/to-v6", "/to-file"] {
            let e = d.fetch_png(&local_url(addr, p)).await.unwrap_err();
            assert!(matches!(e, SkinError::InvalidArgument(_) | SkinError::Http(_)), "{p}: {e:?}");
        }
        assert!(d.fetch_png(&local_url(addr, "/loop")).await.is_err(), "redirect loops are bounded");
        // a harmless same-host redirect is followed
        assert_eq!(d.fetch_png(&local_url(addr, "/hop1")).await.unwrap(), png);
    }
}
