//! `web`: URL → MineSkin → Mojang-signed `textures` property.
//!
//! Vanilla clients only render textures signed by Mojang, so arbitrary images must be
//! signed by uploading them through [MineSkin](https://mineskin.org). This module talks to
//! the **v2 API** (`https://api.mineskin.org/v2`):
//!
//! 1. `POST /v2/queue` (multipart: `file`, `name`, `visibility=unlisted`, optional `variant`)
//!    → `{"success":true,"job":{"id","status","eta"},"rateLimit":{...}}` (HTTP 200/202);
//! 2. `GET /v2/queue/{jobId}` about once per second until `job.status` is `completed`
//!    (then `job.result` is the skin UUID) or `failed`;
//! 3. `GET /v2/skins/{uuid}` → `skin.texture.data.{value,signature}`.
//!
//! Auth: `Authorization: Bearer <api key>`. 429 responses are retried after
//! `Retry-After` / `rateLimit.next.relative` (bounded), submissions are serialised and
//! spaced by `rateLimit.next.relative`. Whether the API accepts keyless requests was **not**
//! verified (the docs ask for a key).

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;

use super::{ParameterType, SkinProvider};
use crate::cache::{MAX_CACHE_SIZE, TtlCache};
use crate::config::{CacheConfig, names};
use crate::error::SkinError;
use crate::http::{Downloader, read_limited, retry_after, status_error};
use crate::property::Property;
use crate::ssrf::{check_url, domain_allowed};
use crate::value::SkinVariant;

const SKIN_NAME: &str = "skinrestorer-skin";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
/// Longest single wait we accept from a rate-limit hint before giving up.
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(20);
const MAX_SUBMIT_ATTEMPTS: u32 = 4;

#[derive(Debug, Deserialize, Default)]
struct CodeAndMessage {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct Next {
    #[serde(default)]
    relative: Option<i64>,
}

#[derive(Debug, Deserialize, Default)]
struct RateLimit {
    #[serde(default)]
    next: Option<Next>,
}

#[derive(Debug, Deserialize, Default)]
struct Job {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    result: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct ValueAndSignature {
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct TextureInfo {
    #[serde(default)]
    data: Option<ValueAndSignature>,
}

#[derive(Debug, Deserialize, Default)]
struct SkinInfo {
    #[serde(default)]
    texture: Option<TextureInfo>,
}

#[derive(Debug, Deserialize, Default)]
struct Envelope {
    #[serde(default)]
    success: Option<bool>,
    #[serde(default)]
    job: Option<Job>,
    #[serde(default)]
    skin: Option<SkinInfo>,
    #[serde(default)]
    errors: Vec<CodeAndMessage>,
    #[serde(default, rename = "rateLimit")]
    rate_limit: Option<RateLimit>,
}

impl Envelope {
    fn error_text(&self) -> String {
        match self.errors.first() {
            Some(e) => format!(
                "mineskin: {}{}",
                e.code.as_deref().unwrap_or("request_failed"),
                e.message.as_deref().map(|m| format!(": {m}")).unwrap_or_default()
            ),
            None => "mineskin: request failed".into(),
        }
    }

    fn next_relative(&self) -> Option<Duration> {
        let ms = self.rate_limit.as_ref()?.next.as_ref()?.relative?;
        (ms > 0).then(|| Duration::from_millis(ms as u64))
    }

    /// The signed property if this envelope already contains the finished skin.
    fn property(&self) -> Option<Property> {
        let data = self.skin.as_ref()?.texture.as_ref()?.data.as_ref()?;
        Some(Property::textures(data.value.clone()?, data.signature.clone()))
    }
}

struct Gate {
    next_allowed: Instant,
}

/// MineSkin v2 client: serialised submissions, bounded retry/backoff, job polling.
pub struct MineSkinClient {
    http: Client,
    base: String,
    api_key: Option<String>,
    gate: tokio::sync::Mutex<Gate>,
    poll_interval: Duration,
    max_polls: u32,
    overall: Duration,
}

impl MineSkinClient {
    pub fn new(http: Client, api_key: &str, request_timeout: Duration) -> Self {
        Self::with_base(http, api_key, request_timeout, "https://api.mineskin.org".into())
    }

    pub fn with_base(http: Client, api_key: &str, request_timeout: Duration, base: String) -> Self {
        let key = api_key.trim();
        Self {
            http,
            base,
            api_key: (!key.is_empty()).then(|| key.to_owned()),
            gate: tokio::sync::Mutex::new(Gate { next_allowed: Instant::now() }),
            poll_interval: Duration::from_secs(1),
            max_polls: 40,
            // Queue wait + generation can exceed one request timeout; bound the whole operation.
            overall: (request_timeout * 6).max(Duration::from_secs(45)),
        }
    }

    #[cfg(test)]
    fn fast(mut self) -> Self {
        self.poll_interval = Duration::from_millis(10);
        self.max_polls = 20;
        self.overall = Duration::from_secs(10);
        self
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let rb = rb.header(reqwest::header::ACCEPT, "application/json");
        match &self.api_key {
            Some(k) => rb.bearer_auth(k),
            None => rb,
        }
    }

    /// Upload a (validated) skin PNG and return the signed property.
    pub async fn generate(&self, png: Vec<u8>, variant: Option<SkinVariant>) -> Result<Property, SkinError> {
        match tokio::time::timeout(self.overall, self.generate_inner(png, variant)).await {
            Ok(r) => r,
            Err(_) => Err(SkinError::Timeout),
        }
    }

    async fn generate_inner(&self, png: Vec<u8>, variant: Option<SkinVariant>) -> Result<Property, SkinError> {
        let submitted = self.submit(&png, variant).await?;
        if let Some(p) = submitted.property() {
            return Ok(p);
        }
        let job = submitted.job.ok_or_else(|| SkinError::Http("mineskin: response has no job".into()))?;
        let id = job.id.clone().ok_or_else(|| SkinError::Http("mineskin: job has no id".into()))?;
        let mut state = job;
        for _ in 0..self.max_polls {
            match state.status.as_deref().map(str::to_ascii_lowercase).as_deref() {
                Some("completed") => {
                    let skin = state.result.clone().ok_or_else(|| SkinError::Http("mineskin: completed job has no result".into()))?;
                    return self.fetch_skin(&skin).await;
                }
                Some("failed") => return Err(SkinError::Provider("mineskin: skin generation failed".into())),
                _ => {}
            }
            tokio::time::sleep(self.poll_interval).await;
            let env = self.get_envelope(&format!("/v2/queue/{}", crate::provider::mojang::urlencode(&id))).await?;
            if let Some(p) = env.property() {
                return Ok(p);
            }
            if let Some(j) = env.job {
                state = j;
            }
        }
        Err(SkinError::Timeout)
    }

    async fn fetch_skin(&self, uuid: &str) -> Result<Property, SkinError> {
        let env = self.get_envelope(&format!("/v2/skins/{}", crate::provider::mojang::urlencode(uuid))).await?;
        env.property().ok_or_else(|| SkinError::Http("mineskin: skin has no texture data".into()))
    }

    /// GET with 429 handling.
    async fn get_envelope(&self, path: &str) -> Result<Envelope, SkinError> {
        let mut attempt = 0u32;
        loop {
            let resp = self.auth(self.http.get(format!("{}{path}", self.base))).send().await.map_err(SkinError::from_reqwest)?;
            let status = resp.status();
            let hint = retry_after(resp.headers());
            if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                let wait = hint.unwrap_or(Duration::from_secs(1 << attempt)).min(MAX_RATE_LIMIT_WAIT);
                tokio::time::sleep(wait).await;
                attempt += 1;
                continue;
            }
            return Self::parse(resp, hint).await;
        }
    }

    async fn parse(resp: reqwest::Response, hint: Option<Duration>) -> Result<Envelope, SkinError> {
        let status = resp.status();
        let body = read_limited(resp, MAX_RESPONSE_BYTES).await?;
        let env: Option<Envelope> = serde_json::from_slice(&body).ok();
        if status.is_success() {
            let env = env.ok_or_else(|| SkinError::Http("mineskin: unparsable response".into()))?;
            if env.success == Some(false) {
                return Err(SkinError::Provider(env.error_text()));
            }
            return Ok(env);
        }
        match (status, env) {
            (StatusCode::TOO_MANY_REQUESTS, _) => Err(SkinError::RateLimited { retry_after: hint }),
            (s, Some(env)) if s.is_client_error() && !env.errors.is_empty() => Err(SkinError::Provider(env.error_text())),
            (s, _) => Err(status_error(s, hint)),
        }
    }

    async fn submit(&self, png: &[u8], variant: Option<SkinVariant>) -> Result<Envelope, SkinError> {
        let boundary = format!("mcrs-{}", uuid::Uuid::new_v4().simple());
        let body = multipart_body(&boundary, png, variant);
        let mut attempt = 0u32;
        loop {
            let mut gate = self.gate.lock().await;
            let now = Instant::now();
            if gate.next_allowed > now {
                tokio::time::sleep(gate.next_allowed - now).await;
            }
            let resp = self
                .auth(self.http.post(format!("{}/v2/queue", self.base)))
                .header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
                .body(body.clone())
                .send()
                .await
                .map_err(SkinError::from_reqwest)?;
            let status = resp.status();
            let hint = retry_after(resp.headers());
            let result = Self::parse(resp, hint).await;
            match result {
                Ok(env) => {
                    if let Some(d) = env.next_relative() {
                        gate.next_allowed = Instant::now() + d.min(MAX_RATE_LIMIT_WAIT);
                    }
                    return Ok(env);
                }
                Err(SkinError::RateLimited { retry_after }) if status == StatusCode::TOO_MANY_REQUESTS => {
                    attempt += 1;
                    let wait = retry_after.unwrap_or(Duration::from_secs(1 << attempt.min(5)));
                    if attempt >= MAX_SUBMIT_ATTEMPTS || wait > MAX_RATE_LIMIT_WAIT {
                        return Err(SkinError::RateLimited { retry_after: Some(wait) });
                    }
                    gate.next_allowed = Instant::now() + wait;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// `multipart/form-data` with the PNG as `file` and the generation options as fields.
fn multipart_body(boundary: &str, png: &[u8], variant: Option<SkinVariant>) -> Vec<u8> {
    let mut out = Vec::with_capacity(png.len() + 512);
    let mut field = |name: &str, value: &str| {
        out.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    };
    field("name", SKIN_NAME);
    field("visibility", "unlisted");
    if let Some(v) = variant {
        field("variant", v.as_str());
    }
    out.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n")
            .as_bytes(),
    );
    out.extend_from_slice(png);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

/// The `web` provider: validate URL → download (SSRF-safe) → sign with MineSkin.
pub struct MineSkinProvider {
    downloader: Downloader,
    client: Arc<MineSkinClient>,
    allowed_domains: Vec<String>,
    cache: TtlCache<(String, Option<SkinVariant>), Option<Property>>,
}

impl MineSkinProvider {
    pub fn new(downloader: Downloader, client: Arc<MineSkinClient>, cache: CacheConfig, allowed_domains: Vec<String>) -> Self {
        Self { downloader, client, allowed_domains, cache: TtlCache::new(cache.ttl(), MAX_CACHE_SIZE) }
    }

    /// `MineskinSkinProvider.validate` + SSRF static checks.
    pub fn validate_url(&self, argument: &str) -> Result<Url, SkinError> {
        let url = Url::parse(argument.trim()).map_err(|_| SkinError::InvalidArgument("invalid url".into()))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(SkinError::InvalidArgument("only http(s) urls are allowed".into()));
        }
        let host = url.host_str().unwrap_or_default();
        if !self.allowed_domains.is_empty() && !domain_allowed(host, &self.allowed_domains) {
            return Err(SkinError::InvalidArgument(format!("domain '{host}' is not allowed")));
        }
        check_url(&url)?;
        Ok(url)
    }
}

#[async_trait]
impl SkinProvider for MineSkinProvider {
    fn name(&self) -> &'static str {
        names::WEB
    }
    fn parameter_type(&self) -> ParameterType {
        ParameterType::Url
    }
    fn argument_name(&self) -> &'static str {
        "url"
    }
    fn has_variant_support(&self) -> bool {
        true
    }

    async fn fetch(&self, argument: &str, variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
        let url = self.validate_url(argument)?;
        let key = (url.as_str().to_owned(), variant);
        self.cache
            .get_or_load(key, || async {
                let png = self.downloader.fetch_png(&url).await?;
                self.client.generate(png, variant).await.map(Some)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpSettings;
    use crate::png::test_png;
    use crate::provider::mojang::tests::serve;
    use crate::ssrf::GuardedResolver;
    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode as S};
    use axum::routing::{get, post};
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Seen {
        submissions: AtomicUsize,
        polls: AtomicUsize,
        auth: Mutex<Vec<Option<String>>>,
        bodies: Mutex<Vec<Vec<u8>>>,
    }

    fn client(base: &str, key: &str) -> MineSkinClient {
        MineSkinClient::with_base(Client::new(), key, Duration::from_secs(5), base.into()).fast()
    }

    type MockState = (Arc<Seen>, Option<(u16, &'static str)>);

    fn mock(seen: Arc<Seen>, first_submit_status: Option<(u16, &'static str)>) -> Router {
        async fn submit(State((seen, first)): State<MockState>, headers: HeaderMap, body: Bytes) -> axum::response::Response {
            use axum::response::IntoResponse;
            let n = seen.submissions.fetch_add(1, Ordering::SeqCst);
            seen.auth.lock().push(headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned));
            seen.bodies.lock().push(body.to_vec());
            if n == 0
                && let Some((code, retry)) = first
            {
                return (
                    S::from_u16(code).unwrap(),
                    [("retry-after", retry)],
                    r#"{"success":false,"errors":[{"code":"rate_limit","message":"slow down"}]}"#,
                )
                    .into_response();
            }
            (S::ACCEPTED, r#"{"success":true,"job":{"id":"job1","status":"waiting"},"rateLimit":{"next":{"relative":10}}}"#).into_response()
        }
        async fn job(State((seen, _)): State<MockState>, Path(id): Path<String>) -> String {
            assert_eq!(id, "job1");
            let n = seen.polls.fetch_add(1, Ordering::SeqCst);
            if n < 2 {
                r#"{"success":true,"job":{"id":"job1","status":"processing"}}"#.into()
            } else {
                r#"{"success":true,"job":{"id":"job1","status":"completed","result":"skin-uuid"}}"#.into()
            }
        }
        async fn skin(Path(id): Path<String>) -> String {
            assert_eq!(id, "skin-uuid");
            r#"{"success":true,"skin":{"uuid":"skin-uuid","texture":{"data":{"value":"dmFsdWU=","signature":"c2ln"},"url":{"skin":"http://x"}}}}"#.into()
        }
        Router::new()
            .route("/v2/queue", post(submit))
            .route("/v2/queue/{id}", get(job))
            .route("/v2/skins/{id}", get(skin))
            .with_state((seen, first_submit_status))
    }

    #[tokio::test]
    async fn queue_flow_polls_then_loads_the_skin() {
        let seen = Arc::new(Seen::default());
        let base = serve(mock(seen.clone(), None)).await;
        let png = test_png(64, 64);
        let prop = client(&base, "msk_testkey").generate(png.clone(), Some(SkinVariant::Slim)).await.unwrap();
        assert_eq!((prop.name.as_str(), prop.value.as_str(), prop.signature.as_deref()), ("textures", "dmFsdWU=", Some("c2ln")));
        assert_eq!(seen.polls.load(Ordering::SeqCst), 3);
        assert_eq!(seen.auth.lock()[0].as_deref(), Some("Bearer msk_testkey"));
        let body = String::from_utf8_lossy(&seen.bodies.lock()[0]).into_owned();
        for needle in [
            "name=\"name\"",
            SKIN_NAME,
            "name=\"visibility\"",
            "unlisted",
            "name=\"variant\"",
            "slim",
            "name=\"file\"; filename=\"skin.png\"",
            "image/png",
        ] {
            assert!(body.contains(needle), "multipart body lacks {needle}");
        }
        assert!(seen.bodies.lock()[0].windows(png.len()).any(|w| w == png.as_slice()), "PNG bytes are in the body");
    }

    #[tokio::test]
    async fn anonymous_requests_send_no_authorization_header() {
        let seen = Arc::new(Seen::default());
        let base = serve(mock(seen.clone(), None)).await;
        client(&base, "  ").generate(test_png(64, 32), None).await.unwrap();
        assert_eq!(seen.auth.lock()[0], None);
        let body = String::from_utf8_lossy(&seen.bodies.lock()[0]).into_owned();
        assert!(!body.contains("name=\"variant\""), "auto variant omits the field");
    }

    #[tokio::test]
    async fn retries_after_429_with_retry_after() {
        let seen = Arc::new(Seen::default());
        let base = serve(mock(seen.clone(), Some((429, "1")))).await;
        let started = Instant::now();
        client(&base, "k").generate(test_png(64, 64), None).await.unwrap();
        assert_eq!(seen.submissions.load(Ordering::SeqCst), 2);
        assert!(started.elapsed() >= Duration::from_millis(900), "honoured Retry-After");
    }

    #[tokio::test]
    async fn gives_up_when_the_wait_is_too_long() {
        let seen = Arc::new(Seen::default());
        let base = serve(mock(seen.clone(), Some((429, "600")))).await;
        match client(&base, "k").generate(test_png(64, 64), None).await {
            Err(SkinError::RateLimited { retry_after: Some(d) }) => assert_eq!(d, Duration::from_secs(600)),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(seen.submissions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn api_errors_and_failed_jobs_surface() {
        let app = Router::new().route(
            "/v2/queue",
            post(|| async {
                (S::BAD_REQUEST, r#"{"success":false,"errors":[{"code":"invalid_image","message":"Invalid image dimensions"}]}"#)
            }),
        );
        let base = serve(app).await;
        match client(&base, "k").generate(test_png(64, 64), None).await {
            Err(SkinError::Provider(m)) => assert!(m.contains("invalid_image") && m.contains("dimensions"), "{m}"),
            other => panic!("unexpected {other:?}"),
        }
        let app = Router::new()
            .route("/v2/queue", post(|| async { (S::ACCEPTED, r#"{"success":true,"job":{"id":"j","status":"waiting"}}"#) }))
            .route("/v2/queue/{id}", get(|| async { r#"{"success":true,"job":{"id":"j","status":"FAILED"}}"# }));
        let base = serve(app).await;
        assert!(matches!(client(&base, "k").generate(test_png(64, 64), None).await, Err(SkinError::Provider(_))));
        let app = Router::new().route("/v2/queue", post(|| async { S::BAD_GATEWAY }));
        let base = serve(app).await;
        assert!(matches!(client(&base, "k").generate(test_png(64, 64), None).await, Err(SkinError::Http(_))));
    }

    #[tokio::test]
    async fn immediate_skin_in_submit_response_is_used() {
        let app = Router::new()
            .route("/v2/queue", post(|| async { r#"{"success":true,"skin":{"texture":{"data":{"value":"aQ==","signature":"cw=="}}}}"# }));
        let base = serve(app).await;
        let p = client(&base, "k").generate(test_png(64, 64), None).await.unwrap();
        assert_eq!(p.value, "aQ==");
    }

    fn web_provider(mineskin: Arc<MineSkinClient>, allowed: Vec<String>, host: &str) -> MineSkinProvider {
        let downloader = Downloader::with_resolver(&HttpSettings::default(), GuardedResolver::pinned_loopback(host)).unwrap();
        MineSkinProvider::new(downloader, mineskin, CacheConfig::new(true, 60), allowed)
    }

    #[tokio::test]
    async fn web_provider_downloads_validates_signs_and_caches() {
        let seen = Arc::new(Seen::default());
        let ms_base = serve(mock(seen.clone(), None)).await;
        let png = test_png(64, 64);
        let img_hits = Arc::new(AtomicUsize::new(0));
        let hits = img_hits.clone();
        let images = serve(Router::new().route(
            "/skin.png",
            get(move || {
                hits.fetch_add(1, Ordering::SeqCst);
                let png = png.clone();
                async move { png }
            }),
        ))
        .await;
        let port = images.rsplit(':').next().unwrap().to_owned();
        let host = "images.test-host.example";
        let provider = web_provider(Arc::new(client(&ms_base, "k")), vec![], host);
        let url = format!("http://{host}:{port}/skin.png");
        let a = provider.fetch(&url, Some(SkinVariant::Classic)).await.unwrap().unwrap();
        let b = provider.fetch(&url, Some(SkinVariant::Classic)).await.unwrap().unwrap();
        assert_eq!(a, b);
        assert_eq!(img_hits.load(Ordering::SeqCst), 1, "second call served from cache");
        assert_eq!(seen.submissions.load(Ordering::SeqCst), 1);
        // a different variant is a different cache key
        provider.fetch(&url, Some(SkinVariant::Slim)).await.unwrap();
        assert_eq!(seen.submissions.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn web_provider_rejects_bad_urls_before_any_request() {
        let provider =
            web_provider(Arc::new(client("http://127.0.0.1:1", "k")), vec!["*.imgur.com".into(), "example.org".into()], "x.example");
        for (url, why) in [
            ("not a url", "invalid url"),
            ("ftp://i.imgur.com/a.png", "scheme"),
            ("file:///etc/passwd", "scheme"),
            ("https://evil.example.net/a.png", "allow-list"),
            ("https://imgur.com/a.png", "wildcard does not match the apex"),
        ] {
            assert!(matches!(provider.fetch(url, None).await, Err(SkinError::InvalidArgument(_))), "{url} ({why})");
        }
        // allow-list passes, SSRF guard still applies
        let open = web_provider(Arc::new(client("http://127.0.0.1:1", "k")), vec![], "x.example");
        for url in [
            "http://127.0.0.1/a.png",
            "http://169.254.169.254/a.png",
            "http://[::1]/a.png",
            "http://localhost/a.png",
            "https://u:p@example.com/a.png",
        ] {
            assert!(matches!(open.fetch(url, None).await, Err(SkinError::InvalidArgument(_))), "{url}");
        }
    }

    #[test]
    fn multipart_framing() {
        let body = multipart_body("B", b"PNGDATA", Some(SkinVariant::Classic));
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("--B\r\n"));
        assert!(text.ends_with("\r\n--B--\r\n"));
        assert_eq!(text.matches("--B\r\n").count(), 4);
    }
}
