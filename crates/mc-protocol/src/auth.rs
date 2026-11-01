//! Mojang session server client (authlib `YggdrasilMinecraftSessionService.hasJoinedServer`).

use std::net::IpAddr;
use std::time::Duration;

use serde::Deserialize;

use crate::profile::{GameProfile, Property, parse_uuid};

pub const SESSION_HOST: &str = "https://sessionserver.mojang.com";

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// vanilla: AuthenticationUnavailableException → "authservers_down"
    #[error("authentication servers unavailable: {0}")]
    Unavailable(String),
}

#[derive(Deserialize)]
struct HasJoinedResponse {
    id: String,
    name: String,
    #[serde(default)]
    properties: Vec<Property>,
}

/// Session server client. Cheap to clone.
#[derive(Clone)]
pub struct SessionService {
    client: reqwest::Client,
    base: String,
}

impl SessionService {
    pub fn new() -> Result<Self, AuthError> {
        Self::with_base(SESSION_HOST)
    }
    pub fn with_base(base: &str) -> Result<Self, AuthError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!("mcrs/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| AuthError::Unavailable(e.to_string()))?;
        Ok(SessionService { client, base: base.trim_end_matches('/').to_owned() })
    }

    /// `GET /session/minecraft/hasJoined?username=..&serverId=..[&ip=..]`.
    /// `Ok(None)` = the session is not valid (vanilla: "unverified_username").
    pub async fn has_joined(
        &self,
        username: &str,
        server_hash: &str,
        ip: Option<IpAddr>,
    ) -> Result<Option<GameProfile>, AuthError> {
        let mut query: Vec<(&str, String)> =
            vec![("username", username.to_owned()), ("serverId", server_hash.to_owned())];
        if let Some(ip) = ip {
            query.push(("ip", ip.to_string()));
        }
        let qs: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", percent_encode(v))).collect();
        let url = format!("{}/session/minecraft/hasJoined?{}", self.base, qs.join("&"));
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| AuthError::Unavailable(e.to_string()))?;
        let status = resp.status();
        if status.as_u16() == 204 || status.as_u16() == 404 {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(AuthError::Unavailable(format!("HTTP {status}")));
        }
        let bytes = resp.bytes().await.map_err(|e| AuthError::Unavailable(e.to_string()))?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let body: HasJoinedResponse =
            serde_json::from_slice(&bytes).map_err(|e| AuthError::Unavailable(format!("bad response: {e}")))?;
        let id = parse_uuid(&body.id).map_err(|e| AuthError::Unavailable(e.to_string()))?;
        Ok(Some(GameProfile { id, name: body.name, properties: body.properties }))
    }
}

/// RFC 3986 percent-encoding of a query value.
fn percent_encode(s: &str) -> String {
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
