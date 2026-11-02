//! `mojang`: player name → UUID → signed `textures` from the session server.
//!
//! * name → UUID: `GET api.minecraftservices.com/minecraft/profile/lookup/name/{name}`,
//!   falling back to `GET api.mojang.com/users/profiles/minecraft/{name}` on failures;
//! * profile: `GET sessionserver.mojang.com/session/minecraft/profile/{undashed}?unsigned=false`.
//!
//! The session server allows roughly one profile request per UUID per minute, which is why
//! results are cached (60 s by default) and concurrent identical loads are collapsed. mcrs also
//! caches "no such profile" answers and stops calling an endpoint while it is rate limited
//! (HTTP 429, see [`Backoff`]), so neither makes a login wait for the network.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode};
use uuid::Uuid;

use super::profile::{MAX_PROFILE_BYTES, NameAndId, ProfileWithProperties};
use super::{ParameterType, SkinProvider, is_valid_player_name};
use crate::cache::{Backoff, Found, MAX_CACHE_SIZE, TtlCache};
use crate::config::{CacheConfig, names};
use crate::error::SkinError;
use crate::http::{read_limited, retry_after, status_error};
use crate::property::Property;
use crate::value::SkinVariant;

/// Base URLs (overridable for tests).
#[derive(Debug, Clone)]
pub struct MojangEndpoints {
    pub services: String,
    pub legacy: String,
    pub session: String,
}

impl Default for MojangEndpoints {
    fn default() -> Self {
        Self {
            services: "https://api.minecraftservices.com".into(),
            legacy: "https://api.mojang.com".into(),
            session: "https://sessionserver.mojang.com".into(),
        }
    }
}

pub struct MojangProvider {
    client: Client,
    endpoints: MojangEndpoints,
    uuids: TtlCache<String, Found<Uuid>>,
    skins: TtlCache<Uuid, Found<Option<Property>>>,
    backoff: Backoff,
}

impl MojangProvider {
    pub fn new(client: Client, cache: CacheConfig) -> Self {
        Self::with_endpoints(client, cache, MojangEndpoints::default())
    }

    pub fn with_endpoints(client: Client, cache: CacheConfig, endpoints: MojangEndpoints) -> Self {
        let ttl = cache.ttl();
        Self {
            client,
            endpoints,
            uuids: TtlCache::new(ttl, MAX_CACHE_SIZE),
            skins: TtlCache::new(ttl, MAX_CACHE_SIZE),
            backoff: Backoff::default(),
        }
    }

    /// GET `base` + `path`; `Ok(None)` for 204/404. Fails at once while `base` is rate limited.
    async fn get_json<T: serde::de::DeserializeOwned>(&self, base: &str, path: &str) -> Result<Option<T>, SkinError> {
        self.backoff.check(base)?;
        let url = format!("{base}{path}");
        let resp = self.client.get(&url).send().await.map_err(SkinError::from_reqwest)?;
        let status = resp.status();
        if status == StatusCode::NO_CONTENT || status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            let e = status_error(status, retry_after(resp.headers()));
            self.backoff.note(base, &e);
            return Err(e);
        }
        let body = read_limited(resp, MAX_PROFILE_BYTES).await?;
        serde_json::from_slice(&body).map(Some).map_err(|e| SkinError::Http(format!("unparsable response: {e}")))
    }

    async fn lookup_uuid(&self, name: &str) -> Result<Found<Uuid>, SkinError> {
        let encoded = urlencode(name);
        let primary = format!("/minecraft/profile/lookup/name/{encoded}");
        match self.get_json::<NameAndId>(&self.endpoints.services, &primary).await {
            Ok(Some(p)) => return p.uuid().map(Found::Yes),
            // A clean "no such player" is final.
            Ok(None) => return Ok(Found::Missing),
            Err(e) => tracing::debug!("profile lookup for {name} failed ({e}); trying the legacy endpoint"),
        }
        let legacy = format!("/users/profiles/minecraft/{encoded}");
        match self.get_json::<NameAndId>(&self.endpoints.legacy, &legacy).await? {
            Some(p) => p.uuid().map(Found::Yes),
            None => Ok(Found::Missing),
        }
    }

    async fn fetch_profile(&self, id: Uuid) -> Result<Found<Option<Property>>, SkinError> {
        let path = format!("/session/minecraft/profile/{}?unsigned=false", id.simple());
        match self.get_json::<ProfileWithProperties>(&self.endpoints.session, &path).await? {
            Some(p) => Ok(Found::Yes(p.textures())),
            None => Ok(Found::Missing),
        }
    }
}

/// Percent-encode a path segment (`URLEncoder` equivalent for player names).
pub(crate) fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[async_trait]
impl SkinProvider for MojangProvider {
    fn name(&self) -> &'static str {
        names::MOJANG
    }
    fn parameter_type(&self) -> ParameterType {
        ParameterType::Username
    }
    fn argument_name(&self) -> &'static str {
        "username"
    }
    fn has_variant_support(&self) -> bool {
        false
    }

    async fn fetch(&self, argument: &str, _variant: Option<SkinVariant>) -> Result<Option<Property>, SkinError> {
        if !is_valid_player_name(argument) {
            return Err(SkinError::InvalidArgument("invalid username".into()));
        }
        let key = argument.to_ascii_lowercase();
        let Found::Yes(id) = self.uuids.get_or_load(key, || self.lookup_uuid(argument)).await? else {
            return Err(SkinError::NotFound(format!("no profile with name {argument}")));
        };
        match self.skins.get_or_load(id, || self.fetch_profile(id)).await? {
            Found::Yes(textures) => Ok(textures),
            Found::Missing => Err(SkinError::NotFound(format!("no profile with uuid {id}"))),
        }
    }
}

/// Default request timeout when callers build their own client.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::Router;
    use axum::extract::Path;
    use axum::http::StatusCode as S;
    use axum::routing::get;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const NOTCH_ID: &str = "069a79f444e94726a5befca90fc45e1f";

    pub(crate) async fn serve(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn eps(base: &str) -> MojangEndpoints {
        MojangEndpoints { services: base.into(), legacy: format!("{base}/legacy"), session: base.into() }
    }

    fn client() -> Client {
        Client::builder().timeout(Duration::from_secs(5)).build().unwrap()
    }

    #[tokio::test]
    async fn resolves_name_then_profile_and_caches() {
        let lookups = Arc::new(AtomicUsize::new(0));
        let profiles = Arc::new(AtomicUsize::new(0));
        let (l, p) = (lookups.clone(), profiles.clone());
        let app = Router::new()
            .route(
                "/minecraft/profile/lookup/name/{name}",
                get(move |Path(name): Path<String>| {
                    l.fetch_add(1, Ordering::SeqCst);
                    async move {
                        if name.eq_ignore_ascii_case("notch") {
                            (S::OK, format!(r#"{{"id":"{NOTCH_ID}","name":"Notch"}}"#))
                        } else {
                            (S::NOT_FOUND, String::new())
                        }
                    }
                }),
            )
            .route(
                "/session/minecraft/profile/{id}",
                get(move |Path(id): Path<String>, axum::extract::RawQuery(q): axum::extract::RawQuery| {
                    p.fetch_add(1, Ordering::SeqCst);
                    async move {
                        assert_eq!(q.as_deref(), Some("unsigned=false"));
                        if id == NOTCH_ID {
                            (S::OK, r#"{"id":"069a79f444e94726a5befca90fc45e1f","name":"Notch","properties":[{"name":"textures","value":"dGV4","signature":"c2ln"}]}"#.to_string())
                        } else {
                            (S::NO_CONTENT, String::new())
                        }
                    }
                }),
            );
        let base = serve(app).await;
        let provider = MojangProvider::with_endpoints(client(), CacheConfig::new(true, 60), eps(&base));
        let got = provider.fetch("Notch", None).await.unwrap().unwrap();
        assert_eq!((got.name.as_str(), got.value.as_str(), got.signature.as_deref()), ("textures", "dGV4", Some("c2ln")));
        // cached (also case-insensitively)
        assert_eq!(provider.fetch("NOTCH", None).await.unwrap().unwrap(), got);
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert_eq!(profiles.load(Ordering::SeqCst), 1);
        // unknown player: not found, and the 404 is cached too (no second request)
        assert!(matches!(provider.fetch("nobody", None).await, Err(SkinError::NotFound(_))));
        assert!(matches!(provider.fetch("Nobody", None).await, Err(SkinError::NotFound(_))));
        assert_eq!(lookups.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn falls_back_to_legacy_endpoint_on_failure() {
        let app = Router::new()
            .route("/minecraft/profile/lookup/name/{name}", get(|| async { S::SERVICE_UNAVAILABLE }))
            .route("/legacy/users/profiles/minecraft/{name}", get(|| async { format!(r#"{{"id":"{NOTCH_ID}","name":"Notch"}}"#) }))
            .route("/session/minecraft/profile/{id}", get(|| async { r#"{"id":"x","name":"Notch","properties":[]}"#.to_string() }));
        let base = serve(app).await;
        let provider = MojangProvider::with_endpoints(client(), CacheConfig::new(true, 60), eps(&base));
        // profile without textures = Ok(None) (default skin)
        assert_eq!(provider.fetch("Notch", None).await.unwrap(), None);
    }

    #[tokio::test]
    async fn rate_limit_and_errors_surface() {
        let sessions = Arc::new(AtomicUsize::new(0));
        let s2 = sessions.clone();
        let app = Router::new()
            .route("/minecraft/profile/lookup/name/{name}", get(|| async { format!(r#"{{"id":"{NOTCH_ID}","name":"Notch"}}"#) }))
            .route(
                "/session/minecraft/profile/{id}",
                get(move || {
                    s2.fetch_add(1, Ordering::SeqCst);
                    async { (S::TOO_MANY_REQUESTS, [("retry-after", "30")], "") }
                }),
            );
        let base = serve(app).await;
        let provider = MojangProvider::with_endpoints(client(), CacheConfig::new(true, 60), eps(&base));
        match provider.fetch("Notch", None).await {
            Err(SkinError::RateLimited { retry_after: Some(d) }) => assert_eq!(d, Duration::from_secs(30)),
            other => panic!("unexpected {other:?}"),
        }
        // backing off: fails at once without another request
        let t = std::time::Instant::now();
        assert!(matches!(provider.fetch("Notch", None).await, Err(SkinError::RateLimited { retry_after: Some(_) })));
        assert!(t.elapsed() < Duration::from_millis(100));
        assert_eq!(sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn rejects_invalid_names_without_network() {
        let provider = MojangProvider::with_endpoints(client(), CacheConfig::default(), eps("http://127.0.0.1:1"));
        for bad in ["", "a b", "way_too_long_player_name", "naïve"] {
            assert!(matches!(provider.fetch(bad, None).await, Err(SkinError::InvalidArgument(_))), "{bad}");
        }
    }

    #[test]
    fn path_like_names_are_encoded_not_interpreted() {
        // Vanilla accepts any printable name; it must never alter the request path.
        assert_eq!(urlencode("a/../b"), "a%2F..%2Fb");
        assert_eq!(urlencode("x?y#z"), "x%3Fy%23z");
    }

    #[test]
    fn url_encoding() {
        assert_eq!(urlencode("Notch_1"), "Notch_1");
        assert_eq!(urlencode("a b/c?"), "a%20b%2Fc%3F");
    }
}
