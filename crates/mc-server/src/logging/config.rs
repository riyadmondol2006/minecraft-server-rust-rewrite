//! `[logging]` in `mcrs.toml` (spec: docs/mcrs-toml.md) plus the `MCRS_LOG` / `MCRS_DEBUG_LOG`
//! environment overrides. Read before anything else is logged, so problems are collected as
//! warnings and logged once the subscriber exists.

use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;

use serde::Deserialize;
use tracing_subscriber::filter::{LevelFilter, Targets};

/// Dependencies that are far too chatty at debug level for `debug.log`.
const QUIET_DEPS: &str = "tokio=info,tokio_util=info,tungstenite=info,tokio_tungstenite=info,mio=info,rustls=info,\
rustls_platform_verifier=info,reqwest=info,hyper=info,hyper_util=info,h2=info,want=info,rayon_core=info";

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct LoggingConfig {
    /// filter for the console (stdout): a level or a directive list (`info,mc_server::net=debug`)
    pub console_level: String,
    /// filter for `logs/latest.log`
    pub file_level: String,
    /// write `logs/debug.log`
    pub debug_file: bool,
    /// filter for `logs/debug.log`
    pub debug_level: String,
    /// rotate `debug.log` when it reaches this size (MiB, 1-1024)
    pub debug_max_size_mb: u64,
    /// rotated `debug-N.log.gz` files kept (1-100)
    pub debug_max_files: u32,
    /// `YYYY-MM-DD-N.log.gz` archives kept; 0 = keep all (vanilla)
    pub archive_max_files: u32,
    /// identical-callsite warnings/errors logged per window before they are summarized (0 = off)
    pub repeat_limit: u32,
    /// rate-limit window in seconds
    pub repeat_window_secs: u64,
    /// per-module levels applied to every output, e.g. `"mc_server::chunk" = "debug"`
    pub modules: BTreeMap<String, String>,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        LoggingConfig {
            console_level: "info".into(),
            file_level: "info".into(),
            debug_file: true,
            debug_level: "debug".into(),
            debug_max_size_mb: 32,
            debug_max_files: 5,
            archive_max_files: 0,
            repeat_limit: 10,
            repeat_window_secs: 60,
            modules: BTreeMap::new(),
        }
    }
}

const KNOWN_KEYS: &[&str] = &[
    "console-level",
    "file-level",
    "debug-file",
    "debug-level",
    "debug-max-size-mb",
    "debug-max-files",
    "archive-max-files",
    "repeat-limit",
    "repeat-window-secs",
    "modules",
];

/// Parsed per-output filters.
#[derive(Clone, Debug)]
pub struct Filters {
    pub console: Targets,
    pub file: Targets,
    pub debug: Option<Targets>,
}

impl Filters {
    /// Most verbose level any output wants (the global max level hint).
    pub fn max_level(&self) -> LevelFilter {
        let mut m = max_of(&self.console).max(max_of(&self.file));
        if let Some(d) = &self.debug {
            m = m.max(max_of(d));
        }
        m
    }
}

fn max_of(t: &Targets) -> LevelFilter {
    let mut m = t.default_level().unwrap_or(LevelFilter::OFF);
    for (_, l) in t.iter() {
        m = m.max(l);
    }
    m
}

impl LoggingConfig {
    /// Read `[logging]` from `<dir>/mcrs.toml`. Never fails: problems become warnings and the
    /// affected keys keep their defaults.
    pub fn load(dir: &Path) -> (LoggingConfig, Vec<String>) {
        let mut warnings = Vec::new();
        let text = match std::fs::read_to_string(dir.join("mcrs.toml")) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (LoggingConfig::default(), warnings),
            Err(e) => {
                warnings.push(format!("mcrs.toml: cannot read ({e}); using default logging settings"));
                return (LoggingConfig::default(), warnings);
            }
        };
        let (c, w) = Self::parse(&text);
        warnings.extend(w);
        (c, warnings)
    }

    pub fn parse(text: &str) -> (LoggingConfig, Vec<String>) {
        let mut warnings = Vec::new();
        let table: toml::Table = match toml::from_str(text) {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("mcrs.toml: {e}; using default logging settings"));
                return (LoggingConfig::default(), warnings);
            }
        };
        let Some(v) = table.get("logging") else { return (LoggingConfig::default(), warnings) };
        let Some(t) = v.as_table() else {
            warnings.push("mcrs.toml: [logging] must be a table; using defaults".into());
            return (LoggingConfig::default(), warnings);
        };
        for k in t.keys() {
            if !KNOWN_KEYS.contains(&k.as_str()) {
                warnings.push(format!("mcrs.toml: unknown key logging.{k} ignored"));
            }
        }
        let mut c: LoggingConfig = match t.clone().try_into() {
            Ok(c) => c,
            Err(e) => {
                warnings.push(format!("mcrs.toml: [logging]: {e}; using default logging settings"));
                return (LoggingConfig::default(), warnings);
            }
        };
        c.clamp(&mut warnings);
        (c, warnings)
    }

    fn clamp(&mut self, w: &mut Vec<String>) {
        let mut clamp = |name: &str, v: u64, lo: u64, hi: u64| -> u64 {
            if v < lo || v > hi {
                w.push(format!("mcrs.toml: logging.{name}={v} out of range {lo}..={hi}; clamping"));
            }
            v.clamp(lo, hi)
        };
        self.debug_max_size_mb = clamp("debug-max-size-mb", self.debug_max_size_mb, 1, 1024);
        self.debug_max_files = clamp("debug-max-files", self.debug_max_files as u64, 1, 100) as u32;
        self.archive_max_files = clamp("archive-max-files", self.archive_max_files as u64, 0, 100_000) as u32;
        self.repeat_limit = clamp("repeat-limit", self.repeat_limit as u64, 0, 100_000) as u32;
        self.repeat_window_secs = clamp("repeat-window-secs", self.repeat_window_secs, 1, 86_400);
    }

    /// `MCRS_LOG` replaces the console and latest.log filters (as before `[logging]` existed);
    /// `MCRS_DEBUG_LOG` replaces the debug.log filter (`off` disables the file).
    pub fn apply_env(&mut self, mcrs_log: Option<String>, mcrs_debug_log: Option<String>) {
        if let Some(v) = mcrs_log.filter(|v| !v.trim().is_empty()) {
            self.console_level = v.clone();
            self.file_level = v;
        }
        if let Some(v) = mcrs_debug_log.filter(|v| !v.trim().is_empty()) {
            if v.trim().eq_ignore_ascii_case("off") {
                self.debug_file = false;
            } else {
                self.debug_level = v;
            }
        }
    }

    /// Build the three filters. An invalid directive falls back to that output's default and
    /// adds a warning.
    pub fn filters(&self, warnings: &mut Vec<String>) -> Filters {
        for (m, l) in &self.modules {
            if Targets::from_str(&format!("{m}={l}")).is_err() || m.is_empty() {
                warnings.push(format!("mcrs.toml: logging.modules: invalid entry \"{m}\" = \"{l}\" ignored"));
            }
        }
        let valid_modules: String = self
            .modules
            .iter()
            .filter(|(m, l)| !m.is_empty() && Targets::from_str(&format!("{m}={l}")).is_ok())
            .map(|(m, l)| format!(",{m}={l}"))
            .collect();
        let build = |name: &str, base: &str, extra: &str, default: &str, w: &mut Vec<String>| -> Targets {
            // a bare word must be a level ("loud" would otherwise mean "target loud, all levels")
            let bad_word = base.split(',').map(str::trim).find(|p| !p.is_empty() && !p.contains('=') && LevelFilter::from_str(p).is_err());
            if let Some(b) = bad_word {
                w.push(format!("logging.{name} \"{base}\" is invalid (unknown level {b}); using \"{default}\""));
                return Targets::from_str(&format!("{default}{extra}{valid_modules}"))
                    .unwrap_or_else(|_| Targets::new().with_default(LevelFilter::INFO));
            }
            match Targets::from_str(&format!("{base}{extra}{valid_modules}")) {
                Ok(t) => t,
                Err(e) => {
                    w.push(format!("logging.{name} \"{base}\" is invalid ({e}); using \"{default}\""));
                    Targets::from_str(&format!("{default}{extra}{valid_modules}"))
                        .unwrap_or_else(|_| Targets::new().with_default(LevelFilter::INFO))
                }
            }
        };
        let console = build("console-level", self.console_level.trim(), "", "info", warnings);
        let file = build("file-level", self.file_level.trim(), "", "info", warnings);
        let debug = self.debug_file.then(|| build("debug-level", self.debug_level.trim(), &format!(",{QUIET_DEPS}"), "debug", warnings));
        Filters { console, file, debug }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::Level;

    #[test]
    fn defaults_and_overrides() {
        let (c, w) = LoggingConfig::parse("[threads]\nio-threads = 2\n");
        assert!(w.is_empty());
        assert_eq!(c, LoggingConfig::default());
        let (c, w) = LoggingConfig::parse(
            "[logging]\nconsole-level = \"warn\"\ndebug-level = \"trace\"\ndebug-max-files = 500\nbogus = 1\n[logging.modules]\n\"mc_server::chunk\" = \"debug\"\n",
        );
        assert_eq!(c.console_level, "warn");
        assert_eq!(c.debug_max_files, 100, "clamped");
        assert!(w.iter().any(|w| w.contains("bogus")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("debug-max-files")), "{w:?}");
        let mut w = Vec::new();
        let f = c.filters(&mut w);
        assert!(w.is_empty(), "{w:?}");
        assert!(!f.console.would_enable("mc_server::game", &Level::INFO));
        assert!(f.console.would_enable("mc_server::game", &Level::WARN));
        assert!(f.console.would_enable("mc_server::chunk::drive", &Level::DEBUG), "module override applies everywhere");
        assert!(f.file.would_enable("mc_server::game", &Level::INFO));
        let d = f.debug.as_ref().unwrap();
        assert!(d.would_enable("mc_server::game", &Level::TRACE));
        assert!(!d.would_enable("tokio_tungstenite::compat", &Level::DEBUG), "noisy deps capped");
        assert_eq!(f.max_level(), LevelFilter::TRACE);
    }

    #[test]
    fn env_and_invalid_levels() {
        let mut c = LoggingConfig::default();
        c.apply_env(Some("info,mc_server=debug".into()), Some("off".into()));
        assert!(!c.debug_file);
        let mut w = Vec::new();
        let f = c.filters(&mut w);
        assert!(f.console.would_enable("mc_server::x", &Level::DEBUG));
        assert!(f.debug.is_none());
        let (c, _) = LoggingConfig::parse("[logging]\nfile-level = \"loud\"\n[logging.modules]\n\"a\" = \"nope\"\n");
        let mut w = Vec::new();
        let f = c.filters(&mut w);
        assert!(w.iter().any(|m| m.contains("file-level")), "{w:?}");
        assert!(w.iter().any(|m| m.contains("logging.modules")), "{w:?}");
        assert!(f.file.would_enable("x", &Level::INFO) && !f.file.would_enable("x", &Level::DEBUG));
        let (_, w) = LoggingConfig::parse("[logging]\ndebug-file = \"yes\"\n");
        assert!(w.iter().any(|m| m.contains("[logging]")), "{w:?}");
    }
}
