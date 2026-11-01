//! Shared JSON shapes of Yggdrasil-style profile endpoints.

use serde::Deserialize;
use uuid::Uuid;

use crate::error::SkinError;
use crate::property::{Property, first_textures};

/// `{"id": "<undashed uuid>", "name": "..."}` (name → id lookups).
#[derive(Debug, Deserialize)]
pub struct NameAndId {
    pub id: String,
    #[allow(dead_code)]
    pub name: String,
}

impl NameAndId {
    pub fn uuid(&self) -> Result<Uuid, SkinError> {
        Uuid::parse_str(&self.id).map_err(|_| SkinError::Http("profile lookup returned an invalid id".into()))
    }
}

/// `{"id","name","properties":[{"name","value","signature"}]}`.
#[derive(Debug, Deserialize)]
pub struct ProfileWithProperties {
    #[allow(dead_code)]
    #[serde(default)]
    pub id: Option<String>,
    #[allow(dead_code)]
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub properties: Vec<Property>,
}

impl ProfileWithProperties {
    /// The signed textures property, if the profile has one.
    pub fn textures(&self) -> Option<Property> {
        first_textures(&self.properties).cloned()
    }
}

/// Maximum profile response we parse (real ones are ~2 KiB).
pub const MAX_PROFILE_BYTES: usize = 256 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_server_profile() {
        let body = r#"{"id":"069a79f444e94726a5befca90fc45e1f","name":"Notch","properties":[{"name":"textures","value":"dmFs","signature":"c2ln"}],"profileActions":[]}"#;
        let p: ProfileWithProperties = serde_json::from_str(body).unwrap();
        let t = p.textures().unwrap();
        assert_eq!((t.value.as_str(), t.signature.as_deref()), ("dmFs", Some("c2ln")));
        let none: ProfileWithProperties = serde_json::from_str(r#"{"id":"x","name":"y"}"#).unwrap();
        assert!(none.textures().is_none());
    }

    #[test]
    fn parses_undashed_uuid() {
        let n: NameAndId = serde_json::from_str(r#"{"id":"069a79f444e94726a5befca90fc45e1f","name":"Notch"}"#).unwrap();
        assert_eq!(n.uuid().unwrap().to_string(), "069a79f4-44e9-4726-a5be-fca90fc45e1f");
        let bad = NameAndId { id: "zz".into(), name: "n".into() };
        assert!(bad.uuid().is_err());
    }
}
