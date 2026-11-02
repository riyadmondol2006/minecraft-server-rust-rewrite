//! One-click diagnostic bundle (zip) for an instance: logs, crash reports, panel log excerpt,
//! redacted configs, versions, system info and a metrics snapshot. Every text file is scrubbed
//! of the secret *values* found in the configs (defence in depth on top of key-based
//! redaction). Size-capped; only regular files directly inside the known directories are read
//! (no symlinks). docs/logging.md.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

pub const REDACTED: &str = "<redacted>";
/// per included file (the tail is kept)
pub const MAX_FILE: u64 = 16 << 20;
/// all included text together
pub const MAX_TOTAL: u64 = 96 << 20;
pub const MAX_ARCHIVED_LOGS: usize = 5;
pub const MAX_CRASH_REPORTS: usize = 10;

type Entries = Vec<(String, String)>;
type AddFn<'a> = dyn FnMut(String, String, bool, &mut Entries) + 'a;

pub fn is_secret_key(key: &str) -> bool {
    let k = key.trim().trim_matches('"').to_ascii_lowercase().replace(['-', '.'], "_");
    if k.ends_with("sha1") || k.ends_with("_id") {
        return false;
    }
    ["password", "secret", "token", "api_key", "apikey", "private_key", "credential", "webhook"].iter().any(|s| k.contains(s))
        || k == "key"
        || k.ends_with("_key")
}

fn strip_url_credentials(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut rest = v;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(['/', ' ', '"', '\'']).unwrap_or(tail.len());
        let auth = &tail[..end];
        match auth.rfind('@') {
            Some(at) => {
                out.push_str(REDACTED);
                out.push_str(&auth[at..]);
            }
            None => out.push_str(auth),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Key-based redaction of `key=value` / `key = "value"` lines (properties and TOML).
pub fn redact_config(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let t = line.trim_start();
        let sep = if t.starts_with('#') || t.starts_with('!') || t.starts_with('[') { None } else { line.find('=') };
        match sep {
            Some(i) if is_secret_key(&line[..i]) && !line[i + 1..].trim().is_empty() => {
                out.push_str(&line[..=i]);
                out.push_str(if line[i + 1..].trim_start().starts_with('"') { " \"<redacted>\"" } else { REDACTED });
            }
            Some(i) => {
                out.push_str(&line[..=i]);
                out.push_str(&strip_url_credentials(&line[i + 1..]));
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Secret values in config texts (≥ 4 chars), longest first.
pub fn secret_values(texts: &[&str]) -> Vec<String> {
    let mut v = Vec::new();
    for text in texts {
        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with('#') || t.starts_with('[') {
                continue;
            }
            if let Some(i) = line.find('=') {
                let val = line[i + 1..].split(" #").next().unwrap_or("").trim().trim_matches('"').trim();
                if is_secret_key(&line[..i]) && val.len() >= 4 {
                    v.push(val.to_owned());
                }
            }
        }
    }
    v.sort_by_key(|s| std::cmp::Reverse(s.len()));
    v.dedup();
    v
}

pub fn scrub(text: &str, secrets: &[String]) -> String {
    let mut t = text.to_owned();
    for s in secrets {
        if t.contains(s.as_str()) {
            t = t.replace(s.as_str(), REDACTED);
        }
    }
    t
}

/// Regular files (not symlinks) directly in `dir` matching `pred`, newest first.
fn files_in(dir: &Path, pred: impl Fn(&str) -> bool) -> Vec<(String, PathBuf, i64)> {
    let mut v: Vec<(String, PathBuf, i64)> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if !pred(&n) {
                        return None;
                    }
                    let t = e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
                    Some((n, e.path(), t))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(b.0.cmp(&a.0)));
    v
}

/// Read a (possibly gzipped) text file, keeping at most the last `cap` bytes.
pub fn read_text_tail(p: &Path, cap: u64) -> io::Result<(String, bool)> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags_nofollow().open(p)?;
    let mut buf = Vec::new();
    let truncated;
    if p.to_string_lossy().ends_with(".gz") {
        // keep a sliding window of the decompressed tail (bounded memory)
        let mut d = flate2::read::MultiGzDecoder::new(f);
        let mut chunk = vec![0u8; 64 << 10];
        let mut total = 0u64;
        loop {
            let n = d.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() as u64 > cap * 2 {
                let cut = buf.len() - cap as usize;
                buf.drain(..cut);
            }
            if total > 1 << 30 {
                break; // bomb guard
            }
        }
        truncated = total > cap;
        if buf.len() as u64 > cap {
            let cut = buf.len() - cap as usize;
            buf.drain(..cut);
        }
    } else {
        use io::Seek;
        let len = f.metadata()?.len();
        let mut f = f;
        truncated = len > cap;
        if truncated {
            f.seek(io::SeekFrom::Start(len - cap))?;
        }
        f.take(cap).read_to_end(&mut buf)?;
    }
    Ok((String::from_utf8_lossy(&buf).into_owned(), truncated))
}

trait NoFollow {
    fn custom_flags_nofollow(&mut self) -> &mut Self;
}

impl NoFollow for std::fs::OpenOptions {
    fn custom_flags_nofollow(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NOFOLLOW)
    }
}

pub struct BundleInput {
    pub instance_id: String,
    pub instance_dir: PathBuf,
    /// the panel's console capture directory of this instance
    pub console_dir: PathBuf,
    /// `<data-dir>/logs` (panel.log)
    pub panel_log_dir: Option<PathBuf>,
    /// versions, status, system, metrics … (written as info.json, scrubbed too)
    pub info: Value,
    /// secrets known to the panel (e.g. webhook URLs), scrubbed as well
    pub extra_secrets: Vec<String>,
}

pub const README: &str = "mcrs diagnostic bundle
======================

Created by mcrs-panel for sending to the developers. Secrets are removed: values of keys such as
management-server-secret, rcon.password, the MineSkin api_key and any *password/secret/token/key
are replaced by <redacted> in the configs, and the same values are scrubbed from every other file.
Resource-pack hashes and ordinary settings are kept. Player names and IP addresses that appear in
the server logs are NOT removed (as in the logs themselves) — check before posting publicly.

Contents
  info.json                 panel + server versions/commit, instance status, last exit,
                            OS / CPU / RAM / disk, recent metrics snapshot
  config/server.properties  redacted
  config/mcrs.toml          redacted (mcrs instances)
  logs/latest.log           current server log (vanilla format)
  logs/<date>-N.log         the most recent rotated server logs (decompressed)
  logs/debug.log, debug-N.log   detailed mcrs debug logs (module, thread, ms timestamps)
  crash-reports/            the newest crash reports
  panel/console.log         the panel's capture of the server console (tail)
  panel/panel-excerpt.log   panel.log lines about this instance plus all panel warnings/errors
  MANIFEST.txt              every file with its size and whether it was truncated (tail kept)

Large files keep only their last 16 MiB; the whole bundle reads at most 96 MiB of text.
";

/// Build the zip in memory. Returns the bytes and the manifest lines.
pub fn build(input: &BundleInput) -> io::Result<(Vec<u8>, Vec<String>)> {
    let dir = &input.instance_dir;
    let props = std::fs::read_to_string(dir.join("server.properties")).unwrap_or_default();
    let toml = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap_or_default();
    let mut secrets = secret_values(&[&props, &toml]);
    secrets.extend(input.extra_secrets.iter().filter(|s| s.len() >= 4).cloned());
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.dedup();

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut manifest = Vec::new();
    let mut total = 0u64;
    let mut add = |name: String, text: String, truncated: bool, entries: &mut Vec<(String, String)>| {
        let text = scrub(&text, &secrets);
        manifest.push(format!("{name}\t{} bytes{}", text.len(), if truncated { "\t(truncated: last 16 MiB)" } else { "" }));
        entries.push((name, text));
    };
    let mut add_file = |name: String, p: &Path, entries: &mut Entries, add: &mut AddFn<'_>| {
        if total >= MAX_TOTAL {
            return;
        }
        let cap = MAX_FILE.min(MAX_TOTAL - total);
        if let Ok((t, tr)) = read_text_tail(p, cap) {
            total += t.len() as u64;
            add(name, t, tr, entries);
        }
    };

    add("README.txt".into(), README.into(), false, &mut entries);
    add("info.json".into(), serde_json::to_string_pretty(&input.info).unwrap_or_default(), false, &mut entries);
    if !props.is_empty() {
        add("config/server.properties".into(), redact_config(&props), false, &mut entries);
    }
    if !toml.is_empty() {
        add("config/mcrs.toml".into(), redact_config(&toml), false, &mut entries);
    }
    let logs = dir.join("logs");
    if logs.join("latest.log").is_file() {
        add_file("logs/latest.log".into(), &logs.join("latest.log"), &mut entries, &mut add);
    }
    let is_archive = |n: &str| n.len() > 11 && n.as_bytes()[4] == b'-' && n.ends_with(".log.gz") && !n.starts_with("debug");
    for (n, p, _) in files_in(&logs, is_archive).into_iter().take(MAX_ARCHIVED_LOGS) {
        add_file(format!("logs/{}", n.trim_end_matches(".gz")), &p, &mut entries, &mut add);
    }
    let is_debug = |n: &str| n == "debug.log" || (n.starts_with("debug-") && n.ends_with(".log.gz"));
    for (n, p, _) in files_in(&logs, is_debug) {
        add_file(format!("logs/{}", n.trim_end_matches(".gz")), &p, &mut entries, &mut add);
    }
    for (n, p, _) in files_in(&dir.join("crash-reports"), |n| n.ends_with(".txt")).into_iter().take(MAX_CRASH_REPORTS) {
        add_file(format!("crash-reports/{n}"), &p, &mut entries, &mut add);
    }
    if input.console_dir.join("console.log").is_file()
        && let Ok((t, tr)) = read_text_tail(&input.console_dir.join("console.log"), 2 << 20)
    {
        add("panel/console.log".into(), t, tr, &mut entries);
    }
    if let Some(pl) = &input.panel_log_dir
        && let Ok((t, _)) = read_text_tail(&pl.join("panel.log"), 8 << 20)
    {
        let id = &input.instance_id;
        let lines: Vec<&str> = t
            .lines()
            .filter(|l| l.contains(id.as_str()) || l.contains(" WARN ") || l.contains(" ERROR ") || l.contains("mcrs-panel "))
            .collect();
        let keep = &lines[lines.len().saturating_sub(5000)..];
        add("panel/panel-excerpt.log".into(), keep.join("\n") + "\n", lines.len() > keep.len(), &mut entries);
    }
    let manifest_text = manifest.join("\n") + "\n";

    let mut out = io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
        for (name, text) in entries.iter().chain(std::iter::once(&("MANIFEST.txt".to_string(), manifest_text.clone()))) {
            z.start_file(name.as_str(), opts).map_err(io::Error::other)?;
            z.write_all(text.as_bytes())?;
        }
        z.finish().map_err(io::Error::other)?;
    }
    Ok((out.into_inner(), manifest))
}

/// Host facts for info.json.
pub fn system_info(dir: &Path) -> Value {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let kb = |text: &str, key: &str| -> Option<u64> {
        text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok()).map(|k| k * 1024)
    };
    let mem = read("/proc/meminfo");
    let disk = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(dir.as_os_str().as_bytes()).ok().and_then(|c| {
            let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: valid C string and zeroed out-struct
            (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| {
                serde_json::json!({"free_bytes": s.f_bavail as u64 * s.f_frsize as u64, "total_bytes": s.f_blocks as u64 * s.f_frsize as u64})
            })
        })
    };
    serde_json::json!({
        "os": format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
        "kernel": read("/proc/sys/kernel/osrelease").trim(),
        "distribution": read("/etc/os-release").lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())),
        "cpu_model": read("/proc/cpuinfo").lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim() == "model name").map(|(_, v)| v.trim().to_string())),
        "logical_cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        "mem_total_bytes": kb(&mem, "MemTotal"),
        "mem_available_bytes": kb(&mem, "MemAvailable"),
        "load_avg": read("/proc/loadavg").trim(),
        "instance_disk": disk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const MGMT: &str = "BUNDLEMARK-mgmt-Zq8rT2vLx9KpW4nB7cYd1Fh6";
    const RCON: &str = "BUNDLEMARK-rcon-S3cr3t";
    const MSK: &str = "BUNDLEMARK_msk_live_9f8e7d6c5b4a3210";
    const KEYSTORE: &str = "BUNDLEMARK-keystore-pw";
    const WEBHOOK: &str = "https://discord.com/api/webhooks/123/BUNDLEMARK-webhook";

    fn gz(p: &Path, s: &str) {
        let mut e = flate2::write::GzEncoder::new(std::fs::File::create(p).unwrap(), flate2::Compression::default());
        e.write_all(s.as_bytes()).unwrap();
        e.finish().unwrap();
    }

    #[test]
    fn bundle_contents_and_no_secret_anywhere() {
        let d = tempfile::tempdir().unwrap();
        let inst = d.path().join("inst");
        let logs = inst.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(inst.join("crash-reports")).unwrap();
        std::fs::write(
            inst.join("server.properties"),
            format!("#Minecraft server properties\nmanagement-server-secret={MGMT}\nrcon.password={RCON}\nmanagement-server-tls-keystore-password={KEYSTORE}\nresource-pack-sha1=0123456789abcdef0123456789abcdef01234567\nresource-pack=https://bob:{RCON}@cdn.example.com/p.zip\nmotd=Hello\n"),
        )
        .unwrap();
        std::fs::write(
            inst.join("mcrs.toml"),
            format!("[logging]\nfile-level = \"info\"\n[skins.providers.mineskin]\napi_key = \"{MSK}\" # key\n"),
        )
        .unwrap();
        // secrets that leaked into logs must be scrubbed too
        std::fs::write(
            logs.join("latest.log"),
            format!("[12:00:00] [Server thread/INFO]: Done (1.0s)!\n[12:00:01] [mcrs-net/WARN]: bad auth {MGMT}\n"),
        )
        .unwrap();
        gz(&logs.join("2026-11-01-1.log.gz"), &format!("[11:00:00] [Server thread/INFO]: old {RCON}\n"));
        std::fs::write(logs.join("debug.log"), format!("[2026-11-02 12:00:00.123] [Server thread/DEBUG] [mc_server::x]: key {MSK}\n"))
            .unwrap();
        gz(&logs.join("debug-1.log.gz"), "[2026-11-02 11:00:00.001] [Server thread/DEBUG] [mc_server::x]: older\n");
        std::fs::write(
            inst.join("crash-reports/crash-2026-11-02_12.00.00-server.txt"),
            format!("---- Minecraft Crash Report ----\nDescription: x\n{KEYSTORE}\n"),
        )
        .unwrap();
        // a symlinked "log" pointing outside must not be read
        std::fs::write(d.path().join("outside.txt"), "OUTSIDE-FILE").unwrap();
        std::os::unix::fs::symlink(d.path().join("outside.txt"), logs.join("debug-2.log.gz")).unwrap();
        let console = d.path().join("console");
        std::fs::create_dir_all(&console).unwrap();
        std::fs::write(console.join("console.log"), format!("[out] secret {RCON}\n")).unwrap();
        let pl = d.path().join("panel-logs");
        std::fs::create_dir_all(&pl).unwrap();
        std::fs::write(
            pl.join("panel.log"),
            format!(
                "2026 INFO mc_panel: inst started pid 5\n2026 INFO mc_panel: lobby started\n2026 ERROR mc_panel: webhook {WEBHOOK} failed\n"
            ),
        )
        .unwrap();
        let input = BundleInput {
            instance_id: "inst".into(),
            instance_dir: inst.clone(),
            console_dir: console,
            panel_log_dir: Some(pl),
            info: serde_json::json!({"note": format!("secret in info {MGMT}")}),
            extra_secrets: vec![WEBHOOK.into()],
        };
        let (zip_bytes, manifest) = build(&input).unwrap();
        let mut z = zip::ZipArchive::new(io::Cursor::new(&zip_bytes)).unwrap();
        let mut names = Vec::new();
        let mut all = String::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            names.push(f.name().unwrap().to_string());
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            all.push_str(&s);
        }
        for want in [
            "README.txt",
            "info.json",
            "config/server.properties",
            "config/mcrs.toml",
            "logs/latest.log",
            "logs/2026-11-01-1.log",
            "logs/debug.log",
            "logs/debug-1.log",
            "crash-reports/crash-2026-11-02_12.00.00-server.txt",
            "panel/console.log",
            "panel/panel-excerpt.log",
            "MANIFEST.txt",
        ] {
            assert!(names.iter().any(|n| n == want), "missing {want}: {names:?}");
        }
        assert!(!all.contains("BUNDLEMARK"), "a secret marker leaked into the bundle");
        assert!(!all.contains("OUTSIDE-FILE"), "followed a symlink");
        assert!(all.contains("resource-pack-sha1=0123456789abcdef0123456789abcdef01234567"));
        assert!(all.contains("motd=Hello") && all.contains("Done (1.0s)!") && all.contains("older"));
        assert!(all.contains("inst started") && !all.contains("lobby started"), "excerpt is filtered");
        assert!(manifest.len() >= 10);
    }

    #[test]
    fn tail_cap() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("big.log");
        std::fs::write(&p, "a".repeat(1000) + "END").unwrap();
        let (t, tr) = read_text_tail(&p, 10).unwrap();
        assert!(tr && t.ends_with("END") && t.len() == 10);
        gz(&d.path().join("big.log.gz"), &("b".repeat(300_000) + "END"));
        let (t, tr) = read_text_tail(&d.path().join("big.log.gz"), 100).unwrap();
        assert!(tr && t.ends_with("END") && t.len() == 100);
    }
}
