//! Player lists while the server is stopped: direct editing of the vanilla JSON files
//! (`whitelist.json`, `ops.json`, `banned-players.json`, `banned-ips.json`). Entries are exposed
//! in the same shape the management protocol uses, so the UI does not care which path is used.
//! vanilla: server/players/{UserWhiteList,ServerOpList,UserBanList,IpBanList}{,Entry}, BanListEntry.

use std::path::Path;

use md5::{Digest, Md5};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Allowlist,
    Operators,
    Bans,
    IpBans,
}

impl ListKind {
    pub fn parse(s: &str) -> Option<ListKind> {
        Some(match s {
            "allowlist" => ListKind::Allowlist,
            "operators" => ListKind::Operators,
            "bans" => ListKind::Bans,
            "ip_bans" => ListKind::IpBans,
            _ => return None,
        })
    }
    pub fn file(self) -> &'static str {
        match self {
            ListKind::Allowlist => "whitelist.json",
            ListKind::Operators => "ops.json",
            ListKind::Bans => "banned-players.json",
            ListKind::IpBans => "banned-ips.json",
        }
    }
    /// Management-protocol method prefix.
    pub fn rpc(self) -> &'static str {
        match self {
            ListKind::Allowlist => "minecraft:allowlist",
            ListKind::Operators => "minecraft:operators",
            ListKind::Bans => "minecraft:bans",
            ListKind::IpBans => "minecraft:ip_bans",
        }
    }
}

/// `UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(UTF_8))`.
/// `true` when the instance's server.properties sets `online-mode=false`.
pub fn is_offline_mode(dir: &std::path::Path) -> bool {
    let props = std::fs::read(dir.join("server.properties"))
        .map(|b| crate::properties::PropertiesFile::parse(&crate::instance::decode_properties(&b)))
        .unwrap_or_default();
    props.get("online-mode").is_some_and(|v| v.eq_ignore_ascii_case("false"))
}

/// Management-protocol player reference for a name. In offline mode the server would otherwise
/// resolve the name at Mojang and store the *online* UUID, which an offline player never has
/// (allowlist/ops/bans would not match), so the offline UUID is sent explicitly, like vanilla
/// computes it for offline logins.
pub fn player_ref(dir: &std::path::Path, name: &str) -> serde_json::Value {
    if is_offline_mode(dir) {
        serde_json::json!({"id": offline_uuid(name).to_string(), "name": name})
    } else {
        serde_json::json!({"name": name})
    }
}

pub fn offline_uuid(name: &str) -> uuid::Uuid {
    let d = Md5::digest(format!("OfflinePlayer:{name}").as_bytes());
    let mut b: [u8; 16] = d.into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b)
}

pub fn valid_player_name(n: &str) -> bool {
    // vanilla StringUtil.isValidPlayerName: length <= 16, chars 0x21..=0x7E.
    !n.is_empty() && n.len() <= 16 && n.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn read_json(dir: &Path, file: &str) -> Vec<Value> {
    std::fs::read(dir.join(file))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

fn write_json(dir: &Path, file: &str, v: &[Value]) -> std::io::Result<()> {
    let s = serde_json::to_string_pretty(v).unwrap_or_else(|_| "[]".into());
    crate::fsutil::write_atomic(&dir.join(file), s.as_bytes())
}

/// Entries in management-protocol shape.
pub fn list(dir: &Path, kind: ListKind) -> Vec<Value> {
    read_json(dir, kind.file())
        .into_iter()
        .map(|e| {
            let player = json!({"id": e["uuid"], "name": e["name"]});
            match kind {
                ListKind::Allowlist => player,
                ListKind::Operators => json!({"player": player, "permissionLevel": e["level"], "bypassesPlayerLimit": e["bypassesPlayerLimit"]}),
                ListKind::Bans => json!({"player": player, "reason": e["reason"], "source": e["source"], "expires": e["expires"], "created": e["created"]}),
                ListKind::IpBans => json!({"ip": e["ip"], "reason": e["reason"], "source": e["source"], "expires": e["expires"], "created": e["created"]}),
            }
        })
        .collect()
}

/// Resolve a player name to (uuid, canonical name) while the server is stopped.
pub async fn resolve(dir: &Path, http: &reqwest::Client, name: &str) -> Result<(String, String), String> {
    if !valid_player_name(name) {
        return Err("invalid player name".into());
    }
    for e in read_json(dir, "usercache.json") {
        if e["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))
            && let Some(u) = e["uuid"].as_str()
        {
            return Ok((u.to_string(), e["name"].as_str().unwrap_or(name).to_string()));
        }
    }
    let props = std::fs::read(dir.join("server.properties"))
        .map(|b| crate::properties::PropertiesFile::parse(&crate::instance::decode_properties(&b)))
        .unwrap_or_default();
    if props.get("online-mode").is_some_and(|v| v.eq_ignore_ascii_case("false")) {
        return Ok((offline_uuid(name).to_string(), name.to_string()));
    }
    // Online mode: same lookup the server performs (Mojang profile API).
    let url = format!("https://api.mojang.com/users/profiles/minecraft/{name}");
    let r = http.get(&url).timeout(std::time::Duration::from_secs(10)).send().await.map_err(|e| format!("Mojang lookup failed: {e}"))?;
    if r.status() == reqwest::StatusCode::NOT_FOUND || r.status() == reqwest::StatusCode::NO_CONTENT {
        return Err(format!("no Minecraft account named {name}"));
    }
    let v: Value = r.json().await.map_err(|e| format!("Mojang lookup failed: {e}"))?;
    let id = v["id"].as_str().ok_or("Mojang lookup returned no id")?;
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| "Mojang lookup returned an invalid id")?;
    Ok((uuid.to_string(), v["name"].as_str().unwrap_or(name).to_string()))
}

fn vanilla_date() -> String {
    // vanilla BanListEntry.DATE_FORMAT "yyyy-MM-dd HH:mm:ss Z"
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S %z").to_string()
}

pub struct AddOptions {
    pub reason: Option<String>,
    pub expires: Option<String>,
    pub level: Option<i64>,
    pub bypass: Option<bool>,
    pub source: String,
}

pub fn add_player(dir: &Path, kind: ListKind, uuid: &str, name: &str, o: &AddOptions) -> std::io::Result<()> {
    let mut v = read_json(dir, kind.file());
    v.retain(|e| !(e["uuid"].as_str().is_some_and(|u| u.eq_ignore_ascii_case(uuid))));
    let e = match kind {
        ListKind::Allowlist => json!({"uuid": uuid, "name": name}),
        ListKind::Operators => {
            json!({"uuid": uuid, "name": name, "level": o.level.unwrap_or(4).clamp(0, 4), "bypassesPlayerLimit": o.bypass.unwrap_or(false)})
        }
        ListKind::Bans => json!({
            "uuid": uuid, "name": name, "created": vanilla_date(), "source": o.source,
            "expires": o.expires.clone().unwrap_or_else(|| "forever".into()),
            "reason": o.reason.clone().unwrap_or_else(|| "Banned by an operator.".into()),
        }),
        ListKind::IpBans => unreachable!("use add_ip"),
    };
    v.push(e);
    write_json(dir, kind.file(), &v)
}

pub fn add_ip(dir: &Path, ip: &str, o: &AddOptions) -> Result<(), String> {
    ip.parse::<std::net::IpAddr>().map_err(|_| "invalid IP address")?;
    let mut v = read_json(dir, ListKind::IpBans.file());
    v.retain(|e| e["ip"].as_str() != Some(ip));
    v.push(json!({
        "ip": ip, "created": vanilla_date(), "source": o.source,
        "expires": o.expires.clone().unwrap_or_else(|| "forever".into()),
        "reason": o.reason.clone().unwrap_or_else(|| "Banned by an operator.".into()),
    }));
    write_json(dir, ListKind::IpBans.file(), &v).map_err(|e| e.to_string())
}

/// Remove by uuid, name (case-insensitive) or IP.
pub fn remove(dir: &Path, kind: ListKind, key: &str) -> std::io::Result<bool> {
    let mut v = read_json(dir, kind.file());
    let before = v.len();
    v.retain(|e| {
        let m = |f: &str| e[f].as_str().is_some_and(|x| x.eq_ignore_ascii_case(key));
        !(m("uuid") || m("name") || m("ip"))
    });
    let changed = v.len() != before;
    if changed {
        write_json(dir, kind.file(), &v)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_ref_uses_offline_uuid_in_offline_mode() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("server.properties"), "online-mode=false\n").unwrap();
        let v = player_ref(dir.path(), "Notch");
        assert_eq!(v["id"], "b50ad385-829d-3141-a216-7e7d7539ba7f");
        std::fs::write(dir.path().join("server.properties"), "online-mode=true\n").unwrap();
        assert!(player_ref(dir.path(), "Notch").get("id").is_none());
    }

    #[test]
    fn offline_uuid_matches_java() {
        // UUID.nameUUIDFromBytes("OfflinePlayer:Notch".getBytes(UTF_8))
        assert_eq!(offline_uuid("Notch").to_string(), "b50ad385-829d-3141-a216-7e7d7539ba7f");
    }

    #[test]
    fn list_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let o = AddOptions { reason: None, expires: None, level: Some(3), bypass: None, source: "Panel".into() };
        add_player(d.path(), ListKind::Operators, "b50ad385-829d-3141-a216-7e7d7539ba7f", "Notch", &o).unwrap();
        add_player(d.path(), ListKind::Bans, "b50ad385-829d-3141-a216-7e7d7539ba7f", "Notch", &o).unwrap();
        add_ip(d.path(), "10.0.0.1", &o).unwrap();
        assert!(add_ip(d.path(), "not-ip", &o).is_err());
        let ops = list(d.path(), ListKind::Operators);
        assert_eq!(ops[0]["permissionLevel"], 3);
        assert_eq!(ops[0]["player"]["name"], "Notch");
        assert_eq!(list(d.path(), ListKind::Bans)[0]["expires"], "forever");
        assert!(remove(d.path(), ListKind::Operators, "notch").unwrap());
        assert!(list(d.path(), ListKind::Operators).is_empty());
        assert!(remove(d.path(), ListKind::IpBans, "10.0.0.1").unwrap());
        assert!(!valid_player_name("bad name"));
    }
}
