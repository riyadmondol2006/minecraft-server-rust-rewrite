//! Secret redaction for crash reports and diagnostics (server.properties, mcrs.toml).

pub const REDACTED: &str = "<redacted>";

/// Is this config key a secret? (`management-server-secret`, `rcon.password`, MineSkin
/// `api_key`, anything named like a password/secret/token/key — not `*-sha1` hashes.)
pub fn is_secret_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase().replace(['-', '.'], "_");
    if k.ends_with("sha1") || k.ends_with("_id") {
        return false;
    }
    ["password", "secret", "token", "api_key", "apikey", "private_key", "credential"].iter().any(|s| k.contains(s))
        || k == "key"
        || k.ends_with("_key")
}

/// Remove `user:pass@` from URLs in a value.
pub fn strip_url_credentials(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(['/', ' ', '"', '\'']).unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority.rfind('@') {
            Some(at) => {
                out.push_str(REDACTED);
                out.push('@');
                out.push_str(&authority[at + 1..]);
            }
            None => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// `server.properties` text with secret values replaced (comments and order kept).
pub fn redact_properties(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('#') || t.starts_with('!') {
            out.push_str(line);
        } else if let Some(i) = line.find(['=', ':']) {
            let key = line[..i].trim();
            let val = &line[i + 1..];
            if is_secret_key(key) && !val.trim().is_empty() {
                out.push_str(&line[..=i]);
                out.push_str(REDACTED);
            } else {
                out.push_str(&line[..=i]);
                out.push_str(&strip_url_credentials(val));
            }
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// `mcrs.toml` text with secret values replaced, line based so comments stay (`key = "…"`).
pub fn redact_toml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let t = line.trim_start();
        if !t.starts_with('#')
            && !t.starts_with('[')
            && let Some(i) = line.find('=')
        {
            let key = line[..i].trim().trim_matches('"');
            if is_secret_key(key) {
                out.push_str(&line[..=i]);
                out.push_str(" \"");
                out.push_str(REDACTED);
                out.push_str("\"\n");
                continue;
            }
            out.push_str(&line[..=i]);
            out.push_str(&strip_url_credentials(&line[i + 1..]));
            out.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Secret values found in the two config files (to scrub them from any other text).
pub fn secret_values(properties: &str, toml_text: &str) -> Vec<String> {
    let mut v = Vec::new();
    for line in properties.lines().chain(toml_text.lines()) {
        let t = line.trim_start();
        if t.starts_with('#') || t.starts_with('[') {
            continue;
        }
        if let Some(i) = line.find(['=', ':']) {
            let key = line[..i].trim().trim_matches('"');
            let val = line[i + 1..].trim().trim_matches('"').trim();
            if is_secret_key(key) && val.len() >= 4 {
                v.push(val.to_owned());
            }
        }
    }
    v.sort_by_key(|s| std::cmp::Reverse(s.len()));
    v.dedup();
    v
}

/// Replace every occurrence of the given secrets.
pub fn scrub(text: &str, secrets: &[String]) -> String {
    let mut t = text.to_owned();
    for s in secrets {
        if !s.is_empty() && t.contains(s.as_str()) {
            t = t.replace(s.as_str(), REDACTED);
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPS: &str = "#Minecraft server properties\nmanagement-server-secret=Zq8rT2vLx9KpW4nB7cYd1Fh6Jm3Ns5Gu0Ae\nrcon.password=S3cr3t-Rc0n-Pa55\nresource-pack=https://user:hunter2pw@cdn.example.com/pack.zip\nresource-pack-sha1=0123456789abcdef0123456789abcdef01234567\nmotd=A Minecraft Server\nserver-port=25565\n";
    const TOML: &str = "[skins.providers.mineskin]\napi_key = \"msk_live_9f8e7d6c5b4a3210fedcba9876543210\" # MineSkin\nenabled = true\n[threads]\nio-threads = 2\n";

    #[test]
    fn no_secret_survives() {
        let p = redact_properties(PROPS);
        let t = redact_toml(TOML);
        for s in ["Zq8rT2vLx9KpW4nB7cYd1Fh6Jm3Ns5Gu0Ae", "S3cr3t-Rc0n-Pa55", "hunter2pw", "msk_live_9f8e7d6c5b4a3210fedcba9876543210"] {
            assert!(!p.contains(s) && !t.contains(s), "{s} leaked:\n{p}\n{t}");
        }
        assert!(p.contains("resource-pack-sha1=0123456789abcdef0123456789abcdef01234567"), "hashes are kept");
        assert!(p.contains("motd=A Minecraft Server") && p.contains("cdn.example.com/pack.zip"));
        assert!(t.contains("io-threads = 2") && t.contains("enabled = true"));
        let secrets = secret_values(PROPS, TOML);
        assert_eq!(secrets.len(), 3, "{secrets:?}");
        let log = "[12:00:00] [Server thread/INFO]: auth with Zq8rT2vLx9KpW4nB7cYd1Fh6Jm3Ns5Gu0Ae and S3cr3t-Rc0n-Pa55";
        let s = scrub(log, &secrets);
        assert!(!s.contains("Zq8rT2") && !s.contains("S3cr3t") && s.contains(REDACTED));
    }

    #[test]
    fn secret_keys() {
        for k in ["management-server-secret", "rcon.password", "api_key", "token", "webhook_token", "private-key"] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in ["resource-pack-sha1", "resource-pack-id", "server-port", "motd", "keep-inventory"] {
            assert!(!is_secret_key(k), "{k}");
        }
    }
}
