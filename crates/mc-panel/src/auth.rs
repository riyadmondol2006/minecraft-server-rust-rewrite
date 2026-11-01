//! Authentication primitives: argon2id passwords, sessions, CSRF tokens, TOTP 2FA with replay
//! protection, recovery codes, login throttling/lockout and API tokens.

use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use parking_lot::Mutex;
use rand::RngCore;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db::{Db, now};
use crate::rbac::Role;

pub const SESSION_COOKIE: &str = "mcrs_session";
/// Sessions expire after this much inactivity…
pub const SESSION_IDLE_SECS: i64 = 12 * 3600;
/// …and unconditionally after this long.
pub const SESSION_MAX_SECS: i64 = 7 * 24 * 3600;
/// A login that still needs its 2FA step must finish within this window.
pub const MFA_PENDING_SECS: i64 = 300;
pub const MAX_FAILED_LOGINS: i64 = 5;
pub const LOCKOUT_SECS: i64 = 15 * 60;

fn argon2() -> Argon2<'static> {
    // OWASP 2023 baseline for argon2id: m=19 MiB, t=2, p=1.
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(19 * 1024, 2, 1, None).expect("static params"))
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    argon2()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hash failed: {e}"))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(h) => argon2().verify_password(password.as_bytes(), &h).is_ok(),
        Err(_) => false,
    }
}

/// A dummy hash so unknown usernames take the same time as wrong passwords.
pub fn dummy_verify(password: &str) {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let h = DUMMY.get_or_init(|| hash_password("dummy-password-for-timing").unwrap_or_default());
    let _ = verify_password(password, h);
}

pub fn validate_password(pw: &str) -> Result<(), String> {
    let n = pw.chars().count();
    if n < 10 {
        return Err("password must be at least 10 characters".into());
    }
    if pw.len() > 512 {
        return Err("password too long".into());
    }
    Ok(())
}

pub fn validate_username(name: &str) -> Result<(), String> {
    if name.len() < 2 || name.len() > 32 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.') {
        return Err("username must be 2-32 characters: letters, digits, _ - .".into());
    }
    Ok(())
}

pub fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn ct_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

#[derive(Clone, Debug, Serialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub role: Role,
    pub totp_enabled: bool,
    pub disabled: bool,
    pub created_at: i64,
}

pub fn row_to_user(r: &rusqlite::Row) -> rusqlite::Result<User> {
    let role: String = r.get("role")?;
    Ok(User {
        id: r.get("id")?,
        username: r.get("username")?,
        role: Role::parse(&role).unwrap_or(Role::Viewer),
        totp_enabled: r.get::<_, i64>("totp_enabled")? != 0,
        disabled: r.get::<_, i64>("disabled")? != 0,
        created_at: r.get("created_at")?,
    })
}

pub fn get_user(db: &Db, id: i64) -> Option<User> {
    db.with(|c| c.query_row("SELECT * FROM users WHERE id=?1", [id], row_to_user).optional()).ok().flatten()
}

pub fn user_count(db: &Db) -> i64 {
    db.with(|c| c.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))).unwrap_or(0)
}

pub fn create_user(db: &Db, username: &str, password: &str, role: Role) -> anyhow::Result<i64> {
    validate_username(username).map_err(anyhow::Error::msg)?;
    validate_password(password).map_err(anyhow::Error::msg)?;
    let hash = hash_password(password)?;
    let t = now();
    let id = db.with(|c| {
        c.execute(
            "INSERT INTO users(username,password_hash,role,created_at,password_changed_at) VALUES(?1,?2,?3,?4,?4)",
            params![username, hash, role.as_str(), t],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    Ok(id)
}

pub enum LoginResult {
    Ok(User),
    NeedsTotp(User),
    Invalid,
    Locked(i64),
    Disabled,
}

/// Check a username/password, applying the per-account lockout.
pub fn check_credentials(db: &Db, username: &str, password: &str) -> LoginResult {
    let row = db
        .with(|c| {
            c.query_row(
                "SELECT *, password_hash, locked_until, failed_logins FROM users WHERE username=?1",
                [username],
                |r| Ok((row_to_user(r)?, r.get::<_, String>("password_hash")?, r.get::<_, i64>("locked_until")?)),
            )
            .optional()
        })
        .ok()
        .flatten();
    let Some((user, hash, locked_until)) = row else {
        dummy_verify(password);
        return LoginResult::Invalid;
    };
    let t = now();
    if locked_until > t {
        dummy_verify(password);
        return LoginResult::Locked(locked_until - t);
    }
    if !verify_password(password, &hash) {
        let _ = db.with(|c| {
            c.execute(
                "UPDATE users SET
                   locked_until = CASE WHEN failed_logins + 1 >= ?2 THEN ?3 ELSE locked_until END,
                   failed_logins = CASE WHEN failed_logins + 1 >= ?2 THEN 0 ELSE failed_logins + 1 END
                 WHERE id = ?1",
                params![user.id, MAX_FAILED_LOGINS, t + LOCKOUT_SECS],
            )
        });
        return LoginResult::Invalid;
    }
    if user.disabled {
        return LoginResult::Disabled;
    }
    let _ = db.with(|c| c.execute("UPDATE users SET failed_logins=0 WHERE id=?1", [user.id]));
    if user.totp_enabled { LoginResult::NeedsTotp(user) } else { LoginResult::Ok(user) }
}

// ---------------------------------------------------------------------------------------------
// Sessions

pub struct NewSession {
    pub token: String,
    pub csrf: String,
}

pub fn create_session(db: &Db, user_id: i64, ip: &str, ua: &str, mfa_pending: bool) -> anyhow::Result<NewSession> {
    let token = random_token(32);
    let csrf = random_token(32);
    let t = now();
    let expires = if mfa_pending { t + MFA_PENDING_SECS } else { t + SESSION_MAX_SECS };
    let ua: String = ua.chars().take(256).collect();
    db.with(|c| {
        c.execute(
            "INSERT INTO sessions(id_hash,user_id,csrf,created_at,last_seen,expires_at,ip,user_agent,mfa_pending)
             VALUES(?1,?2,?3,?4,?4,?5,?6,?7,?8)",
            params![sha256_hex(&token), user_id, csrf, t, expires, ip, ua, mfa_pending as i64],
        )
    })?;
    Ok(NewSession { token, csrf })
}

#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub id_hash: String,
    pub user: User,
    pub csrf: String,
    pub mfa_pending: bool,
}

pub fn lookup_session(db: &Db, token: &str) -> Option<SessionInfo> {
    let id_hash = sha256_hex(token);
    let t = now();
    let res = db
        .with(|c| {
            c.query_row(
                "SELECT s.csrf, s.mfa_pending, s.last_seen, s.expires_at, u.* FROM sessions s JOIN users u ON u.id = s.user_id
                 WHERE s.id_hash = ?1",
                [&id_hash],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        row_to_user(r)?,
                    ))
                },
            )
            .optional()
        })
        .ok()
        .flatten()?;
    let (csrf, mfa_pending, last_seen, expires_at, user) = res;
    let idle_limit = if mfa_pending { MFA_PENDING_SECS } else { SESSION_IDLE_SECS };
    if expires_at <= t || last_seen + idle_limit <= t || user.disabled {
        let _ = db.with(|c| c.execute("DELETE FROM sessions WHERE id_hash=?1", [&id_hash]));
        return None;
    }
    if t - last_seen > 30 {
        let _ = db.with(|c| c.execute("UPDATE sessions SET last_seen=?2 WHERE id_hash=?1", params![&id_hash, t]));
    }
    Some(SessionInfo { id_hash, user, csrf, mfa_pending })
}

pub fn complete_mfa(db: &Db, id_hash: &str) {
    let t = now();
    let _ = db.with(|c| {
        c.execute(
            "UPDATE sessions SET mfa_pending=0, expires_at=?2, last_seen=?3 WHERE id_hash=?1",
            params![id_hash, t + SESSION_MAX_SECS, t],
        )
    });
}

pub fn delete_session(db: &Db, id_hash: &str) {
    let _ = db.with(|c| c.execute("DELETE FROM sessions WHERE id_hash=?1", [id_hash]));
}

pub fn delete_user_sessions(db: &Db, user_id: i64, except: Option<&str>) {
    let _ = db.with(|c| {
        c.execute("DELETE FROM sessions WHERE user_id=?1 AND id_hash != ?2", params![user_id, except.unwrap_or("")])
    });
}

pub fn purge_expired(db: &Db) {
    let t = now();
    let _ = db.with(|c| {
        c.execute(
            "DELETE FROM sessions WHERE expires_at <= ?1 OR (mfa_pending=1 AND last_seen + ?2 <= ?1) OR last_seen + ?3 <= ?1",
            params![t, MFA_PENDING_SECS, SESSION_IDLE_SECS],
        )
    });
}

// ---------------------------------------------------------------------------------------------
// TOTP (RFC 6238, SHA-1, 6 digits, 30 s, ±1 step) with single-use steps.

pub fn new_totp_secret() -> String {
    let mut b = [0u8; 20];
    rand::rngs::OsRng.fill_bytes(&mut b);
    base32_encode(&b)
}

fn base32_encode(data: &[u8]) -> String {
    const A: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(A[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(A[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf: u32 = 0;
    let mut bits = 0;
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return None,
        } as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

fn totp_for(secret_b32: &str) -> Option<totp_rs::Totp> {
    let bytes = base32_decode(secret_b32)?;
    totp_rs::Builder::new().with_secret(bytes).build().ok()
}

/// Check a code; returns the matched time step.
pub fn totp_check(secret_b32: &str, code: &str, unix: u64) -> Option<u64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    totp_for(secret_b32)?.check(&code, unix)
}

pub fn totp_generate(secret_b32: &str, unix: u64) -> Option<String> {
    Some(totp_for(secret_b32)?.generate(unix).to_string())
}

pub fn otpauth_url(secret_b32: &str, username: &str, issuer: &str) -> String {
    let enc = |s: &str| -> String {
        s.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect()
    };
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits=6&period=30",
        enc(issuer),
        enc(username),
        secret_b32,
        enc(issuer)
    )
}

pub fn qr_svg(data: &str) -> String {
    match qrcode::QrCode::new(data.as_bytes()) {
        Ok(code) => code
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(200, 200)
            .dark_color(qrcode::render::svg::Color("#000000"))
            .light_color(qrcode::render::svg::Color("#ffffff"))
            .build(),
        Err(_) => String::new(),
    }
}

/// Verify a TOTP code for a user and consume its step (prevents replay within the window).
pub fn verify_user_totp(db: &Db, user_id: i64, code: &str) -> bool {
    let row = db
        .with(|c| {
            c.query_row("SELECT totp_secret, totp_last_step FROM users WHERE id=?1", [user_id], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
            })
        })
        .ok();
    let Some((Some(secret), last_step)) = row else { return false };
    let Some(step) = totp_check(&secret, code, now() as u64) else { return false };
    if step as i64 <= last_step {
        return false;
    }
    db.with(|c| {
        c.execute("UPDATE users SET totp_last_step=?2 WHERE id=?1 AND totp_last_step < ?2", params![user_id, step as i64])
    })
    .map(|n| n == 1)
    .unwrap_or(false)
}

/// Generate 10 recovery codes; returns (plain codes, JSON of hashes).
pub fn new_recovery_codes() -> (Vec<String>, String) {
    let codes: Vec<String> = (0..10)
        .map(|_| {
            let mut b = [0u8; 5];
            rand::rngs::OsRng.fill_bytes(&mut b);
            let s = base32_encode(&b).to_ascii_lowercase();
            format!("{}-{}", &s[..4], &s[4..8])
        })
        .collect();
    let hashes: Vec<String> = codes.iter().map(|c| sha256_hex(c)).collect();
    (codes, serde_json::to_string(&hashes).unwrap_or_else(|_| "[]".into()))
}

/// Consume a recovery code (single use).
pub fn use_recovery_code(db: &Db, user_id: i64, code: &str) -> bool {
    let code = code.trim().to_ascii_lowercase();
    let h = sha256_hex(&code);
    let Ok(json) = db.with(|c| c.query_row("SELECT recovery_codes FROM users WHERE id=?1", [user_id], |r| r.get::<_, String>(0))) else {
        return false;
    };
    let mut hashes: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
    let Some(pos) = hashes.iter().position(|x| ct_eq(x, &h)) else { return false };
    hashes.remove(pos);
    let new = serde_json::to_string(&hashes).unwrap_or_else(|_| "[]".into());
    db.with(|c| c.execute("UPDATE users SET recovery_codes=?2 WHERE id=?1", params![user_id, new])).is_ok()
}

// ---------------------------------------------------------------------------------------------
// API tokens: "mcp_<random>"; only the SHA-256 is stored.

pub fn create_api_token(db: &Db, user_id: i64, name: &str, read_only: bool, expires_at: Option<i64>) -> anyhow::Result<(i64, String)> {
    let token = format!("mcp_{}", random_token(30));
    let prefix: String = token.chars().take(10).collect();
    let id = db.with(|c| {
        c.execute(
            "INSERT INTO api_tokens(user_id,name,token_hash,prefix,read_only,created_at,expires_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![user_id, name, sha256_hex(&token), prefix, read_only as i64, now(), expires_at],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    Ok((id, token))
}

pub struct TokenAuth {
    pub user: User,
    pub token_id: i64,
    pub read_only: bool,
}

pub fn lookup_api_token(db: &Db, token: &str) -> Option<TokenAuth> {
    if !token.starts_with("mcp_") || token.len() > 128 {
        return None;
    }
    let h = sha256_hex(token);
    let t = now();
    let (token_id, read_only, expires, user) = db
        .with(|c| {
            c.query_row(
                "SELECT t.id, t.read_only, t.expires_at, u.* FROM api_tokens t JOIN users u ON u.id=t.user_id WHERE t.token_hash=?1",
                [&h],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0, r.get::<_, Option<i64>>(2)?, row_to_user(r)?)),
            )
            .optional()
        })
        .ok()
        .flatten()?;
    if expires.is_some_and(|e| e <= t) || user.disabled {
        return None;
    }
    let _ = db.with(|c| c.execute("UPDATE api_tokens SET last_used=?2 WHERE id=?1", params![token_id, t]));
    Some(TokenAuth { user, token_id, read_only })
}

// ---------------------------------------------------------------------------------------------
// Per-IP login throttle (in addition to per-account lockout).

pub struct RateLimiter {
    inner: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    window: Duration,
    max: u32,
}

impl RateLimiter {
    pub fn new(max: u32, window: Duration) -> Self {
        RateLimiter { inner: Mutex::new(HashMap::new()), window, max }
    }

    /// Record an attempt; returns false if the IP exceeded the limit (retry-after seconds).
    pub fn check(&self, ip: IpAddr) -> Result<(), u64> {
        let mut m = self.inner.lock();
        let now = Instant::now();
        if m.len() > 10_000 {
            m.retain(|_, (start, _)| now.duration_since(*start) < self.window);
        }
        let e = m.entry(ip).or_insert((now, 0));
        if now.duration_since(e.0) >= self.window {
            *e = (now, 0);
        }
        e.1 += 1;
        if e.1 > self.max {
            return Err(self.window.saturating_sub(now.duration_since(e.0)).as_secs().max(1));
        }
        Ok(())
    }

    pub fn reset(&self, ip: IpAddr) {
        self.inner.lock().remove(&ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "not a hash"));
    }

    #[test]
    fn base32_and_totp_rfc6238() {
        // RFC 6238 appendix B SHA-1 seed "12345678901234567890", 8-digit vectors truncated to 6.
        let secret = base32_encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode(&secret).unwrap(), b"12345678901234567890");
        assert_eq!(totp_generate(&secret, 59).unwrap(), "287082");
        assert_eq!(totp_generate(&secret, 1111111109).unwrap(), "081804");
        assert_eq!(totp_check(&secret, "287082", 59), Some(1));
        assert_eq!(totp_check(&secret, "287 082", 59 + 30), Some(1));
        assert_eq!(totp_check(&secret, "287082", 59 + 120), None);
        assert_eq!(totp_check(&secret, "abc", 59), None);
    }

    #[test]
    fn lockout_sessions_tokens_recovery() {
        let db = Db::open_in_memory().unwrap();
        let id = create_user(&db, "alice", "a-very-long-password", Role::Owner).unwrap();
        assert!(create_user(&db, "bob", "short", Role::Viewer).is_err());
        assert!(matches!(check_credentials(&db, "alice", "a-very-long-password"), LoginResult::Ok(_)));
        assert!(matches!(check_credentials(&db, "nobody", "x"), LoginResult::Invalid));
        for _ in 0..MAX_FAILED_LOGINS {
            assert!(matches!(check_credentials(&db, "alice", "bad"), LoginResult::Invalid));
        }
        // Locked now, even with the right password.
        assert!(matches!(check_credentials(&db, "alice", "a-very-long-password"), LoginResult::Locked(_)));

        let s = create_session(&db, id, "127.0.0.1", "test", false).unwrap();
        let info = lookup_session(&db, &s.token).unwrap();
        assert_eq!(info.user.username, "alice");
        assert_eq!(info.csrf, s.csrf);
        assert!(lookup_session(&db, "forged").is_none());
        delete_session(&db, &info.id_hash);
        assert!(lookup_session(&db, &s.token).is_none());

        let (_, tok) = create_api_token(&db, id, "ci", true, None).unwrap();
        let ta = lookup_api_token(&db, &tok).unwrap();
        assert!(ta.read_only);
        assert!(lookup_api_token(&db, "mcp_nope").is_none());

        let (codes, json) = new_recovery_codes();
        db.with(|c| c.execute("UPDATE users SET recovery_codes=?2 WHERE id=?1", params![id, json])).unwrap();
        assert!(use_recovery_code(&db, id, &codes[3].to_uppercase()));
        assert!(!use_recovery_code(&db, id, &codes[3]), "recovery codes are single-use");
    }

    #[test]
    fn totp_replay_rejected() {
        let db = Db::open_in_memory().unwrap();
        let id = create_user(&db, "carol", "a-very-long-password", Role::Admin).unwrap();
        let secret = new_totp_secret();
        db.with(|c| c.execute("UPDATE users SET totp_secret=?2, totp_enabled=1 WHERE id=?1", params![id, secret])).unwrap();
        let code = totp_generate(&secret, now() as u64).unwrap();
        assert!(verify_user_totp(&db, id, &code));
        assert!(!verify_user_totp(&db, id, &code), "same code must not be accepted twice");
    }

    #[test]
    fn ip_rate_limit() {
        let rl = RateLimiter::new(3, Duration::from_secs(60));
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        assert!(rl.check(ip).is_ok());
        assert!(rl.check(ip).is_ok());
        assert!(rl.check(ip).is_ok());
        assert!(rl.check(ip).is_err());
        assert!(rl.check("10.0.0.2".parse().unwrap()).is_ok());
    }
}
