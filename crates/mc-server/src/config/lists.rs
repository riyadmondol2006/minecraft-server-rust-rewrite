//! Vanilla JSON user lists (`StoredUserList` and friends): ops.json, whitelist.json,
//! banned-players.json, banned-ips.json, usercache.json.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// vanilla: BanListEntry.DATE_FORMAT ("yyyy-MM-dd HH:mm:ss Z")
pub const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S %z";
pub const EXPIRES_NEVER: &str = "forever";

pub fn now_string() -> String {
    chrono::Local::now().format(DATE_FORMAT).to_string()
}

/// Parse a vanilla date; `None` for "forever" or unparsable values.
pub fn parse_date(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_str(s, DATE_FORMAT).ok()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpEntry {
    pub uuid: String,
    pub name: String,
    pub level: i32,
    #[serde(rename = "bypassesPlayerLimit", default)]
    pub bypasses_player_limit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhitelistEntry {
    pub uuid: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerBan {
    pub uuid: String,
    pub name: String,
    #[serde(default = "now_string")]
    pub created: String,
    #[serde(default = "unknown_source")]
    pub source: String,
    #[serde(default = "forever")]
    pub expires: String,
    #[serde(default = "default_reason")]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpBan {
    pub ip: String,
    #[serde(default = "now_string")]
    pub created: String,
    #[serde(default = "unknown_source")]
    pub source: String,
    #[serde(default = "forever")]
    pub expires: String,
    #[serde(default = "default_reason")]
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserCacheEntry {
    pub uuid: String,
    pub name: String,
    #[serde(rename = "expiresOn")]
    pub expires_on: String,
}

fn unknown_source() -> String {
    "(Unknown)".into()
}
fn forever() -> String {
    EXPIRES_NEVER.into()
}
/// vanilla: BanListEntry default reason
fn default_reason() -> String {
    "Banned by an operator.".into()
}

pub trait Expiring {
    fn expires(&self) -> &str;
    /// vanilla: BanListEntry.hasExpired
    fn has_expired(&self) -> bool {
        match parse_date(self.expires()) {
            Some(d) => d < chrono::Local::now().fixed_offset(),
            None => false,
        }
    }
}
impl Expiring for PlayerBan {
    fn expires(&self) -> &str {
        &self.expires
    }
}
impl Expiring for IpBan {
    fn expires(&self) -> &str {
        &self.expires
    }
}

/// One JSON list file.
#[derive(Clone, Debug)]
pub struct UserList<T> {
    pub path: PathBuf,
    pub entries: Vec<T>,
}

impl<T: Serialize + for<'de> Deserialize<'de> + Clone> UserList<T> {
    /// Load; a missing file is an empty list, a malformed file is an error (like vanilla, which
    /// logs and keeps an empty list — we refuse to start so data is not overwritten).
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let entries = match std::fs::read(path) {
            Ok(b) if b.iter().all(|c| c.is_ascii_whitespace()) => Vec::new(),
            Ok(b) => serde_json::from_slice::<Vec<serde_json::Value>>(&b)
                .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?
                .into_iter()
                .filter_map(|v| serde_json::from_value::<T>(v).ok())
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(anyhow::anyhow!("{}: {e}", path.display())),
        };
        Ok(UserList { path: path.to_owned(), entries })
    }

    /// vanilla: StoredUserList.save (Gson pretty printing, 2-space indent)
    pub fn save(&self) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(&self.entries).unwrap_or_else(|_| "[]".into());
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.path)
    }
}

impl UserList<OpEntry> {
    pub fn get(&self, id: &Uuid) -> Option<&OpEntry> {
        let s = id.to_string();
        self.entries.iter().find(|e| e.uuid == s)
    }
    pub fn level(&self, id: &Uuid) -> i32 {
        self.get(id).map(|e| e.level).unwrap_or(0)
    }
    pub fn add(&mut self, id: &Uuid, name: &str, level: i32, bypass: bool) {
        self.remove(id);
        self.entries.push(OpEntry { uuid: id.to_string(), name: name.to_owned(), level, bypasses_player_limit: bypass });
    }
    pub fn remove(&mut self, id: &Uuid) -> bool {
        let s = id.to_string();
        let n = self.entries.len();
        self.entries.retain(|e| e.uuid != s);
        n != self.entries.len()
    }
}

impl UserList<WhitelistEntry> {
    pub fn contains(&self, id: &Uuid) -> bool {
        let s = id.to_string();
        self.entries.iter().any(|e| e.uuid == s)
    }
    pub fn add(&mut self, id: &Uuid, name: &str) -> bool {
        if self.contains(id) {
            return false;
        }
        self.entries.push(WhitelistEntry { uuid: id.to_string(), name: name.to_owned() });
        true
    }
    pub fn remove(&mut self, id: &Uuid) -> bool {
        let s = id.to_string();
        let n = self.entries.len();
        self.entries.retain(|e| e.uuid != s);
        n != self.entries.len()
    }
}

impl UserList<PlayerBan> {
    /// Active ban for `id` (expired bans are dropped like vanilla `removeExpired`).
    pub fn get(&mut self, id: &Uuid) -> Option<PlayerBan> {
        self.entries.retain(|e| !e.has_expired());
        let s = id.to_string();
        self.entries.iter().find(|e| e.uuid == s).cloned()
    }
    pub fn add(&mut self, ban: PlayerBan) {
        self.entries.retain(|e| e.uuid != ban.uuid);
        self.entries.push(ban);
    }
    pub fn remove(&mut self, id: &Uuid) -> bool {
        let s = id.to_string();
        let n = self.entries.len();
        self.entries.retain(|e| e.uuid != s);
        n != self.entries.len()
    }
}

impl UserList<IpBan> {
    pub fn get(&mut self, ip: &str) -> Option<IpBan> {
        self.entries.retain(|e| !e.has_expired());
        self.entries.iter().find(|e| e.ip == ip).cloned()
    }
    pub fn add(&mut self, ban: IpBan) {
        self.entries.retain(|e| e.ip != ban.ip);
        self.entries.push(ban);
    }
    pub fn remove(&mut self, ip: &str) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.ip != ip);
        n != self.entries.len()
    }
}

impl UserList<UserCacheEntry> {
    /// vanilla: CachedUserNameToIdResolver — entries expire one month after last use.
    pub fn touch(&mut self, id: &Uuid, name: &str) {
        let s = id.to_string();
        self.entries.retain(|e| e.uuid != s && !e.name.eq_ignore_ascii_case(name));
        let expires = (chrono::Local::now() + chrono::Months::new(1)).format(DATE_FORMAT).to_string();
        // Most recently used first, like vanilla's ordering by last access.
        self.entries.insert(0, UserCacheEntry { uuid: s, name: name.to_owned(), expires_on: expires });
        // vanilla keeps at most 1000 entries
        self.entries.truncate(1000);
    }
    pub fn by_name(&self, name: &str) -> Option<(Uuid, String)> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .and_then(|e| Uuid::parse_str(&e.uuid).ok().map(|u| (u, e.name.clone())))
    }
    /// vanilla saves usercache.json compactly (single line).
    pub fn save_compact(&self) -> std::io::Result<()> {
        let text = serde_json::to_string(&self.entries).unwrap_or_else(|_| "[]".into());
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// All persistent user lists of a server directory.
pub struct UserLists {
    pub ops: UserList<OpEntry>,
    pub whitelist: UserList<WhitelistEntry>,
    pub banned_players: UserList<PlayerBan>,
    pub banned_ips: UserList<IpBan>,
    pub usercache: UserList<UserCacheEntry>,
}

impl UserLists {
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        Ok(UserLists {
            ops: UserList::load(&dir.join("ops.json"))?,
            whitelist: UserList::load(&dir.join("whitelist.json"))?,
            banned_players: UserList::load(&dir.join("banned-players.json"))?,
            banned_ips: UserList::load(&dir.join("banned-ips.json"))?,
            usercache: UserList::load(&dir.join("usercache.json"))?,
        })
    }
    /// Create any missing files (vanilla writes all lists on startup).
    pub fn save_all(&self) -> std::io::Result<()> {
        self.ops.save()?;
        self.whitelist.save()?;
        self.banned_players.save()?;
        self.banned_ips.save()?;
        self.usercache.save_compact()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_formats_parse() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("ops.json"),
            r#"[{"uuid":"cee18e75-a268-3767-b969-7cb228c4d603","name":"Capture","level":4,"bypassesPlayerLimit":false}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("usercache.json"),
            r#"[{"uuid":"cee18e75-a268-3767-b969-7cb228c4d603","name":"Capture","expiresOn":"2026-12-01 23:20:05 +0600"}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("banned-players.json"),
            r#"[{"uuid":"3f0ca0c8-9f16-3b87-92fb-b626b9a1bb99","name":"Probe","created":"2026-11-01 23:00:00 +0600","source":"Server","expires":"forever","reason":"Banned by an operator."}]"#,
        )
        .unwrap();
        let mut l = UserLists::load(dir.path()).unwrap();
        let id = Uuid::parse_str("cee18e75-a268-3767-b969-7cb228c4d603").unwrap();
        assert_eq!(l.ops.level(&id), 4);
        assert_eq!(l.usercache.by_name("capture").unwrap().0, id);
        let probe = Uuid::parse_str("3f0ca0c8-9f16-3b87-92fb-b626b9a1bb99").unwrap();
        assert!(l.banned_players.get(&probe).is_some());
        l.save_all().unwrap();
        let text = std::fs::read_to_string(dir.path().join("ops.json")).unwrap();
        assert!(text.contains("\"bypassesPlayerLimit\": false"));
        assert!(dir.path().join("whitelist.json").exists());
    }

    #[test]
    fn expiry() {
        let past = PlayerBan {
            uuid: Uuid::nil().to_string(),
            name: "x".into(),
            created: now_string(),
            source: "t".into(),
            expires: "2000-01-01 00:00:00 +0000".into(),
            reason: "r".into(),
        };
        assert!(past.has_expired());
        let never = PlayerBan { expires: EXPIRES_NEVER.into(), ..past };
        assert!(!never.has_expired());
    }
}
