//! Server logging (how to collect logs: docs/logging.md).
//!
//! * console + `logs/latest.log`: the vanilla log4j2 layout `[HH:MM:SS] [thread/LEVEL]: message`
//!   (vanilla: `log4j2.xml` in com.mojang:logging). latest.log is rolled to
//!   `logs/YYYY-MM-DD-N.log.gz` on startup and at midnight (OnStartupTriggeringPolicy +
//!   TimeBasedTriggeringPolicy).
//! * `logs/debug.log`: `[YYYY-MM-DD HH:MM:SS.mmm] [thread/LEVEL] [target]: message`, its own
//!   level, rolled by size to `debug-N.log.gz`.
//! * a ring of recent lines for crash reports (`crash`), and a per-callsite rate limit for
//!   repeated warnings/errors (first N per window, then one summary line).
//!
//! Levels come from `[logging]` in mcrs.toml (`config`) and `MCRS_LOG` / `MCRS_DEBUG_LOG`.

pub mod config;
pub mod crash;
pub mod redact;
pub mod rotate;
pub mod sysinfo;

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, Layer};

pub use config::LoggingConfig;

/// Lines kept in memory for crash reports.
pub const RING_LINES: usize = 500;

/// Build information baked in by build.rs.
pub const GIT_COMMIT: &str = env!("MCRS_GIT_COMMIT");
pub const RUSTC_VERSION: &str = env!("MCRS_RUSTC_VERSION");
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn build_profile() -> &'static str {
    if cfg!(debug_assertions) { "debug" } else { "release" }
}

pub fn panic_strategy() -> &'static str {
    if cfg!(panic = "abort") { "abort" } else { "unwind" }
}

/// `mcrs 0.1.0 (commit abc123, release, Minecraft 26.3, protocol 777)` — also `mcrs --version`.
pub fn version_line() -> String {
    format!(
        "mcrs {VERSION} (commit {GIT_COMMIT}, {} build, {RUSTC_VERSION}; Minecraft {}, protocol {}, data version {})",
        build_profile(),
        mc_data::GAME_VERSION,
        mc_data::PROTOCOL_VERSION,
        mc_data::WORLD_VERSION
    )
}

thread_local! {
    /// Set while this thread is inside the logger (a panic there must not re-enter it).
    static IN_LOGGER: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn in_logger() -> bool {
    IN_LOGGER.with(|c| c.get())
}

struct Ring {
    lines: VecDeque<String>,
}

/// Per-callsite limiter: `limit` events per `window`, then suppressed; the count of suppressed
/// events is reported when the window ends.
struct Limiter {
    limit: u32,
    window: Duration,
    sites: HashMap<tracing::callsite::Identifier, Site>,
    last_sweep: Instant,
}

struct Site {
    start: Instant,
    count: u32,
    suppressed: u64,
    level: Level,
    target: &'static str,
    sample: String,
}

enum Verdict {
    Log,
    /// log this one, then say that further ones are suppressed
    LogLast,
    Drop,
}

impl Limiter {
    fn check(&mut self, meta: &'static Metadata<'static>, msg: &str, now: Instant) -> (Verdict, Vec<String>) {
        let mut summaries = Vec::new();
        if now.duration_since(self.last_sweep) >= Duration::from_secs(1) {
            self.last_sweep = now;
            let window = self.window;
            self.sites.retain(|_, s| {
                if now.duration_since(s.start) < window {
                    return true;
                }
                if s.suppressed > 0 {
                    summaries.push(summary(s, window));
                }
                false
            });
        }
        if self.limit == 0 {
            return (Verdict::Log, summaries);
        }
        let window = self.window;
        let site = self.sites.entry(meta.callsite()).or_insert_with(|| Site {
            start: now,
            count: 0,
            suppressed: 0,
            level: *meta.level(),
            target: meta.target(),
            sample: String::new(),
        });
        if now.duration_since(site.start) >= window {
            if site.suppressed > 0 {
                summaries.push(summary(site, window));
            }
            site.start = now;
            site.count = 0;
            site.suppressed = 0;
        }
        site.count += 1;
        let v = if site.count < self.limit {
            Verdict::Log
        } else if site.count == self.limit {
            site.sample = msg.chars().take(200).collect();
            Verdict::LogLast
        } else {
            site.suppressed += 1;
            Verdict::Drop
        };
        (v, summaries)
    }

    fn drain(&mut self) -> Vec<String> {
        let window = self.window;
        self.sites.drain().filter(|(_, s)| s.suppressed > 0).map(|(_, s)| summary(&s, window)).collect()
    }
}

fn summary(s: &Site, window: Duration) -> String {
    format!(
        "Suppressed {} more {} message(s) like \"{}\" from {} in the last {}s",
        s.suppressed,
        s.level,
        s.sample,
        s.target,
        window.as_secs().max(1)
    )
}

pub(crate) struct Inner {
    filters: config::Filters,
    max: LevelFilter,
    console: bool,
    latest: Mutex<Option<rotate::DailyFile>>,
    debug: Mutex<Option<rotate::SizeFile>>,
    ring: Mutex<Ring>,
    limiter: Mutex<Limiter>,
    logs_dir: PathBuf,
}

static LOGGER: OnceLock<Arc<Inner>> = OnceLock::new();

/// The installed logger (None before `init`, or in tests that don't install one).
pub(crate) fn logger() -> Option<&'static Arc<Inner>> {
    LOGGER.get()
}

static SLOWEST_TICK: Mutex<Option<(f64, String)>> = Mutex::new(None);

/// Remember the phase breakdown of a slow tick (the slowest since the last report wins).
pub fn note_slow_tick(total_ms: f64, breakdown: String) {
    let mut s = SLOWEST_TICK.lock();
    if s.as_ref().is_none_or(|(ms, _)| total_ms > *ms) {
        *s = Some((total_ms, breakdown));
    }
}

/// The slowest tick noted since the last call (for the "Can't keep up!" warning).
pub fn take_slowest_tick() -> Option<String> {
    SLOWEST_TICK.lock().take().map(|(_, b)| b)
}

/// Recent log lines (oldest first), detailed layout.
pub fn recent_lines(n: usize) -> Vec<String> {
    let Some(l) = logger() else { return Vec::new() };
    let Some(r) = l.ring.try_lock_for(Duration::from_millis(500)) else { return vec!["(log ring busy)".into()] };
    r.lines.iter().skip(r.lines.len().saturating_sub(n)).cloned().collect()
}

/// Where `latest.log` / `debug.log` live (None before `init`).
pub fn logs_dir() -> Option<PathBuf> {
    logger().map(|l| l.logs_dir.clone())
}

/// Write out pending rate-limit summaries and fsync the files (shutdown, crash).
pub fn flush() {
    let Some(l) = logger() else { return };
    let summaries = l.limiter.try_lock_for(Duration::from_millis(500)).map(|mut x| x.drain()).unwrap_or_default();
    let now = chrono::Local::now();
    for s in summaries {
        l.emit(Level::WARN, "mcrs::logging", &thread_name(), &s, now, true, true, true);
    }
    if let Some(mut f) = l.latest.try_lock_for(Duration::from_secs(1))
        && let Some(f) = f.as_mut()
    {
        f.sync();
    }
    if let Some(mut f) = l.debug.try_lock_for(Duration::from_secs(1))
        && let Some(f) = f.as_mut()
    {
        f.sync();
    }
    let _ = std::io::stdout().flush();
}

pub fn thread_name() -> String {
    let t = std::thread::current();
    match t.name() {
        Some(n) => n.to_owned(),
        None => format!("{:?}", t.id()).replace("ThreadId(", "Thread-").replace(')', ""),
    }
}

/// vanilla PatternLayout `[%d{HH:mm:ss}] [%t/%level]: %msg%n`
pub fn vanilla_line(now: &chrono::DateTime<chrono::Local>, thread: &str, level: Level, msg: &str) -> String {
    format!("[{}] [{thread}/{level}]: {msg}\n", now.format("%H:%M:%S"))
}

/// debug.log layout: date + milliseconds and the module target.
pub fn detailed_line(now: &chrono::DateTime<chrono::Local>, thread: &str, level: Level, target: &str, msg: &str) -> String {
    format!("[{}] [{thread}/{level}] [{target}]: {msg}\n", now.format("%Y-%m-%d %H:%M:%S%.3f"))
}

impl Inner {
    fn wants(&self, target: &str, level: &Level) -> bool {
        self.filters.console.would_enable(target, level)
            || self.filters.file.would_enable(target, level)
            || self.filters.debug.as_ref().is_some_and(|d| d.would_enable(target, level))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        &self,
        level: Level,
        target: &str,
        thread: &str,
        msg: &str,
        now: chrono::DateTime<chrono::Local>,
        to_console: bool,
        to_file: bool,
        to_debug: bool,
    ) {
        if to_console || to_file {
            let line = vanilla_line(&now, thread, level, msg);
            if to_console && self.console {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(line.as_bytes());
                let _ = out.flush();
            }
            if to_file && let Some(f) = self.latest.lock().as_mut() {
                f.write(&now, line.as_bytes());
            }
        }
        let detailed = detailed_line(&now, thread, level, target, msg);
        if to_debug && let Some(f) = self.debug.lock().as_mut() {
            f.write(detailed.as_bytes());
        }
        if to_file || to_debug {
            let mut r = self.ring.lock();
            if r.lines.len() >= RING_LINES {
                r.lines.pop_front();
            }
            r.lines.push_back(detailed.trim_end().to_owned());
        }
    }

    fn on_event(&self, event: &Event<'_>) {
        use tracing_log::NormalizeEvent;
        let normalized = event.normalized_metadata();
        let meta = normalized.as_ref().unwrap_or_else(|| event.metadata());
        let level = *meta.level();
        let target = meta.target();
        let to_console = self.filters.console.would_enable(target, &level);
        let to_file = self.filters.file.would_enable(target, &level);
        let to_debug = self.filters.debug.as_ref().is_some_and(|d| d.would_enable(target, &level));
        if !(to_console || to_file || to_debug) {
            return;
        }
        let mut v = MsgVisitor::default();
        event.record(&mut v);
        let msg = v.finish();
        let now_i = Instant::now();
        let now = chrono::Local::now();
        let thread = thread_name();
        let mut verdict = Verdict::Log;
        if level <= Level::WARN {
            let (v, summaries) = self.limiter.lock().check(event.metadata(), &msg, now_i);
            verdict = v;
            for s in summaries {
                self.emit(Level::WARN, "mcrs::logging", &thread, &s, now, true, true, true);
            }
        } else if let Some(mut l) = self.limiter.try_lock() {
            // sweep finished windows now and then even when only info lines are logged
            if now_i.duration_since(l.last_sweep) >= Duration::from_secs(5) {
                let window = l.window;
                l.last_sweep = now_i;
                let mut summaries = Vec::new();
                l.sites.retain(|_, s| {
                    if now_i.duration_since(s.start) < window {
                        return true;
                    }
                    if s.suppressed > 0 {
                        summaries.push(summary(s, window));
                    }
                    false
                });
                drop(l);
                for s in summaries {
                    self.emit(Level::WARN, "mcrs::logging", &thread, &s, now, true, true, true);
                }
            }
        }
        match verdict {
            Verdict::Drop => {}
            Verdict::Log => self.emit(level, target, &thread, &msg, now, to_console, to_file, to_debug),
            Verdict::LogLast => {
                self.emit(level, target, &thread, &msg, now, to_console, to_file, to_debug);
                let window = self.limiter.lock().window.as_secs();
                let note = format!("(repeated messages from {target} are suppressed for the next {window}s; a summary follows)");
                self.emit(level, "mcrs::logging", &thread, &note, now, to_console, to_file, to_debug);
            }
        }
    }
}

/// Collects the `message` field plus any other fields as ` key=value`.
#[derive(Default)]
struct MsgVisitor {
    msg: String,
    fields: String,
}

impl MsgVisitor {
    fn finish(self) -> String {
        if self.fields.is_empty() { self.msg } else { format!("{}{}", self.msg, self.fields) }
    }
}

impl Visit for MsgVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.msg.push_str(value);
        } else if !field.name().starts_with("log.") {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.msg, "{value:?}");
        } else if !field.name().starts_with("log.") {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

/// The tracing layer that feeds every output.
pub struct McrsLayer {
    inner: Arc<Inner>,
}

impl<S: Subscriber> Layer<S> for McrsLayer {
    fn register_callsite(&self, m: &'static Metadata<'static>) -> tracing::subscriber::Interest {
        // log-crate records arrive through one callsite per level with their real target only
        // on the event, so they are filtered per event
        if m.is_event() && (m.target() == "log" || self.inner.wants(m.target(), m.level())) {
            tracing::subscriber::Interest::always()
        } else if m.is_event() && m.fields().field("log.target").is_some() {
            tracing::subscriber::Interest::sometimes()
        } else {
            tracing::subscriber::Interest::never()
        }
    }

    fn enabled(&self, m: &Metadata<'_>, _: Context<'_, S>) -> bool {
        m.is_event() && (m.fields().field("log.target").is_some() || self.inner.wants(m.target(), m.level()))
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(self.inner.max)
    }

    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if in_logger() {
            return;
        }
        IN_LOGGER.with(|c| c.set(true));
        self.inner.on_event(event);
        IN_LOGGER.with(|c| c.set(false));
    }
}

/// Handle returned by [`init`]: what was set up, for the startup summary.
#[derive(Debug)]
pub struct LogSetup {
    pub config: LoggingConfig,
    pub warnings: Vec<String>,
    pub latest_log: Option<PathBuf>,
    pub debug_log: Option<PathBuf>,
    /// archive written by the startup rotation
    pub rotated: Option<PathBuf>,
}

/// Install the subscriber: console + `<dir>/logs/latest.log` + `<dir>/logs/debug.log`.
/// Safe to call once; later calls return the setup without reinstalling.
pub fn init(dir: &Path) -> LogSetup {
    let (mut cfg, mut warnings) = LoggingConfig::load(dir);
    cfg.apply_env(std::env::var("MCRS_LOG").ok(), std::env::var("MCRS_DEBUG_LOG").ok());
    init_with(dir, cfg, std::mem::take(&mut warnings), true)
}

pub fn init_with(dir: &Path, cfg: LoggingConfig, mut warnings: Vec<String>, console: bool) -> LogSetup {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filters = cfg.filters(&mut warnings);
    let logs = dir.join("logs");
    let mut setup = LogSetup { config: cfg.clone(), warnings: Vec::new(), latest_log: None, debug_log: None, rotated: None };
    if let Err(e) = std::fs::create_dir_all(&logs) {
        warnings.push(format!("cannot create {}: {e}; logging to the console only", logs.display()));
    }
    let latest = match rotate::DailyFile::open(&logs, cfg.archive_max_files) {
        Ok((f, rotated)) => {
            setup.latest_log = Some(f.path().to_path_buf());
            setup.rotated = rotated;
            Some(f)
        }
        Err(e) => {
            eprintln!("mcrs: WARNING: cannot open/rotate {}: {e} — logging to the console only", logs.join("latest.log").display());
            warnings.push(format!("cannot open {}: {e}", logs.join("latest.log").display()));
            None
        }
    };
    let debug = if filters.debug.is_some() {
        match rotate::SizeFile::open(&logs, "debug", cfg.debug_max_size_mb << 20, cfg.debug_max_files) {
            Ok(f) => {
                setup.debug_log = Some(f.path().to_path_buf());
                Some(f)
            }
            Err(e) => {
                eprintln!("mcrs: WARNING: cannot open {}: {e}", logs.join("debug.log").display());
                warnings.push(format!("cannot open {}: {e}", logs.join("debug.log").display()));
                None
            }
        }
    } else {
        None
    };
    let inner = Arc::new(Inner {
        max: filters.max_level(),
        filters,
        console,
        latest: Mutex::new(latest),
        debug: Mutex::new(debug),
        ring: Mutex::new(Ring { lines: VecDeque::with_capacity(RING_LINES) }),
        limiter: Mutex::new(Limiter {
            limit: cfg.repeat_limit,
            window: Duration::from_secs(cfg.repeat_window_secs),
            sites: HashMap::new(),
            last_sweep: Instant::now(),
        }),
        logs_dir: logs,
    });
    if LOGGER.set(inner.clone()).is_ok() {
        let _ = tracing_subscriber::registry().with(McrsLayer { inner }).try_init();
    }
    for w in &warnings {
        tracing::warn!("{w}");
    }
    setup.warnings = warnings;
    setup
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> &'static Metadata<'static> {
        struct Cs;
        static CS: Cs = Cs;
        static META: Metadata<'static> = tracing::metadata!(
            name: "test",
            target: "mc_server::test",
            level: Level::WARN,
            fields: &[],
            callsite: &CS,
            kind: tracing::metadata::Kind::EVENT
        );
        impl tracing::Callsite for Cs {
            fn set_interest(&self, _: tracing::subscriber::Interest) {}
            fn metadata(&self) -> &Metadata<'_> {
                &META
            }
        }
        &META
    }

    #[test]
    fn line_layouts() {
        let t = chrono::Local::now();
        let l = vanilla_line(&t, "Server thread", Level::INFO, "Done (1.234s)! For help, type \"help\"");
        let re = regex_lite_vanilla(&l);
        assert!(re, "{l}");
        let d = detailed_line(&t, "mcrs-net", Level::DEBUG, "mc_server::net", "x");
        assert!(d.starts_with('[') && d.contains("] [mcrs-net/DEBUG] [mc_server::net]: x\n"), "{d}");
        assert_eq!(&d[11..12], " ");
        assert_eq!(&d[20..21], ".", "milliseconds: {d}");
    }

    /// `[HH:MM:SS] [thread/LEVEL]: msg` checked by hand (no regex dependency here).
    fn regex_lite_vanilla(l: &str) -> bool {
        let b = l.as_bytes();
        b.len() > 13
            && b[0] == b'['
            && b[3] == b':'
            && b[6] == b':'
            && &l[9..12] == "] ["
            && l[1..9].chars().filter(|c| c.is_ascii_digit()).count() == 6
            && l.contains("/INFO]: ")
            && l.ends_with('\n')
    }

    #[test]
    fn limiter_first_n_then_summary() {
        let mut l = Limiter { limit: 3, window: Duration::from_secs(60), sites: HashMap::new(), last_sweep: Instant::now() };
        let t0 = Instant::now();
        let m = meta();
        let mut logged = 0;
        let mut last = 0;
        for i in 0..10 {
            let (v, s) = l.check(m, "Failed to save chunk", t0 + Duration::from_millis(i));
            assert!(s.is_empty());
            match v {
                Verdict::Log => logged += 1,
                Verdict::LogLast => last += 1,
                Verdict::Drop => {}
            }
        }
        assert_eq!((logged, last), (2, 1));
        // the window ends: next event (after the sweep interval) reports the suppressed count
        let (v, s) = l.check(m, "Failed to save chunk", t0 + Duration::from_secs(61));
        assert!(matches!(v, Verdict::Log));
        assert_eq!(s.len(), 1, "{s:?}");
        assert!(s[0].contains("Suppressed 7 more WARN") && s[0].contains("Failed to save chunk"), "{}", s[0]);
        // drain at shutdown
        for i in 0..5 {
            l.check(m, "again", t0 + Duration::from_secs(62) + Duration::from_millis(i));
        }
        let d = l.drain();
        assert_eq!(d.len(), 1);
        assert!(d[0].contains("Suppressed 3 more"), "{}", d[0]);
    }
}
