//! Game profiles (authlib `GameProfile`) and their wire codec (vanilla `ByteBufCodecs.GAME_PROFILE`).

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::codec::{Decode, Encode, ProtoError, Reader, Result, WriteExt};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Property {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameProfile {
    pub id: Uuid,
    pub name: String,
    pub properties: Vec<Property>,
}

impl GameProfile {
    /// vanilla: UUIDUtil.createOfflineProfile
    pub fn offline(name: &str) -> Self {
        GameProfile { id: offline_uuid(name), name: name.to_owned(), properties: Vec::new() }
    }
}

/// vanilla: UUIDUtil.createOfflinePlayerUUID — Java `UUID.nameUUIDFromBytes` (MD5, version 3,
/// no namespace) of `"OfflinePlayer:" + name` in UTF-8.
pub fn offline_uuid(name: &str) -> Uuid {
    let mut h = Md5::new();
    h.update(b"OfflinePlayer:");
    h.update(name.as_bytes());
    let mut b: [u8; 16] = h.finalize().into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b)
}

/// vanilla: StringUtil.isValidPlayerName — at most 16 chars, every char in 33..=126.
pub fn is_valid_player_name(name: &str) -> bool {
    name.len() <= 16 && name.chars().all(|c| c > ' ' && c < '\u{7f}')
}

/// vanilla: ByteBufCodecs.GAME_PROFILE_PROPERTIES
pub fn write_properties(w: &mut Vec<u8>, props: &[Property]) {
    w.put_varint(props.len() as i32);
    for p in props {
        w.put_str(&p.name);
        w.put_str(&p.value);
        match &p.signature {
            Some(s) => {
                w.put_bool(true);
                w.put_str(s);
            }
            None => w.put_bool(false),
        }
    }
}

pub fn read_properties(r: &mut Reader<'_>) -> Result<Vec<Property>> {
    let n = r.count("profile properties", 16, 1)?;
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.string(64)?;
        let value = r.string(32767)?;
        let signature = if r.bool()? { Some(r.string(1024)?) } else { None };
        v.push(Property { name, value, signature });
    }
    Ok(v)
}

impl Encode for GameProfile {
    fn encode(&self, w: &mut Vec<u8>) {
        w.put_uuid(&self.id);
        w.put_str(&self.name);
        write_properties(w, &self.properties);
    }
}

impl Decode for GameProfile {
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let id = r.uuid()?;
        let name = r.string(16)?;
        let properties = read_properties(r)?;
        Ok(GameProfile { id, name, properties })
    }
}

/// Parse a dashed or undashed UUID string (as used in vanilla JSON files and Mojang APIs).
pub fn parse_uuid(s: &str) -> Result<Uuid> {
    Uuid::parse_str(s).map_err(|e| ProtoError::Other(format!("bad uuid {s:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_uuid_matches_vanilla() {
        // Captured from the official 26.3 server (login_finished for "Capture", offline mode).
        assert_eq!(offline_uuid("Capture").to_string(), "cee18e75-a268-3767-b969-7cb228c4d603");
        // Widely published value for "Notch".
        assert_eq!(offline_uuid("Notch").to_string(), "b50ad385-829d-3141-a216-7e7d7539ba7f");
    }

    #[test]
    fn profile_round_trip() {
        let p = GameProfile {
            id: offline_uuid("Steve"),
            name: "Steve".into(),
            properties: vec![Property { name: "textures".into(), value: "abc".into(), signature: Some("sig".into()) }],
        };
        let mut w = Vec::new();
        p.encode(&mut w);
        let mut r = Reader::new(&w);
        assert_eq!(GameProfile::decode(&mut r).unwrap(), p);
        assert!(r.is_empty());
    }

    #[test]
    fn names() {
        assert!(is_valid_player_name("Steve_01"));
        assert!(!is_valid_player_name("has space"));
        assert!(!is_valid_player_name("waytoolongname1234"));
        assert!(!is_valid_player_name("ümlaut"));
    }
}
