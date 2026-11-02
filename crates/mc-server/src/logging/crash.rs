//! Panic hook → vanilla-style crash report (`crash-reports/crash-YYYY-MM-DD_HH.MM.SS-server.txt`,
//! vanilla: CrashReport.getFriendlyReport / MinecraftServer.runServer catch block).
//!
//! Every panic is logged with its backtrace. A *fatal* panic (release builds use
//! `panic = "abort"`, so every panic is fatal there; in unwind builds a panic outside the tokio
//! network threads) also writes a crash report and, when the panicking thread is not the tick
//! thread, asks the healthy tick thread to save the world (bounded wait) before the process
//! dies. A panic *on* the tick thread cannot be followed by a safe save (the game state is
//! mid-mutation); the report says so and the last save on disk stays authoritative.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use parking_lot::Mutex;

use super::redact;
use super::sysinfo::{SystemInfo, gib, mib};

/// Name of the authoritative tick thread (vanilla's thread name, also in log lines).
pub const SERVER_THREAD: &str = "Server thread";

type SaveFn = Box<dyn Fn(Duration) -> Result<(), String> + Send + Sync>;
type StatusFn = Box<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

struct CrashCtx {
    dir: PathBuf,
    save: Mutex<Option<SaveFn>>,
    status: Mutex<Option<StatusFn>>,
    non_fatal_reports: AtomicU32,
    handling: AtomicBool,
    started: std::time::Instant,
}

static CTX: OnceLock<CrashCtx> = OnceLock::new();

/// Install the panic hook; `dir` = server directory (crash-reports/ is created inside).
pub fn install(dir: &Path) {
    if CTX
        .set(CrashCtx {
            dir: dir.to_path_buf(),
            save: Mutex::new(None),
            status: Mutex::new(None),
            non_fatal_reports: AtomicU32::new(0),
            handling: AtomicBool::new(false),
            started: std::time::Instant::now(),
        })
        .is_err()
    {
        return;
    }
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        handle_panic(info);
        if super::logger().is_none() {
            default(info);
        }
    }));
}

/// Register the emergency save (sends a save to the tick thread and waits up to the timeout).
pub fn set_emergency_save(f: impl Fn(Duration) -> Result<(), String> + Send + Sync + 'static) {
    if let Some(c) = CTX.get() {
        *c.save.lock() = Some(Box::new(f));
    }
}

/// Extra "System Details" lines (players, loaded chunks, ...), read at crash time.
pub fn set_status(f: impl Fn() -> Vec<(String, String)> + Send + Sync + 'static) {
    if let Some(c) = CTX.get() {
        *c.status.lock() = Some(Box::new(f));
    }
}

fn payload_str(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "Box<dyn Any>".into()
    }
}

pub fn is_fatal(thread: &str) -> bool {
    cfg!(panic = "abort") || !thread.starts_with("mcrs-net")
}

fn handle_panic(info: &std::panic::PanicHookInfo<'_>) {
    let thread = super::thread_name();
    let message = payload_str(info.payload());
    let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_else(|| "<unknown>".into());
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let fatal = is_fatal(&thread);
    let reentrant = super::in_logger() || CTX.get().is_some_and(|c| c.handling.swap(true, Ordering::SeqCst) && fatal);
    let exception = format!("mcrs panic: {message}\n\tat {location}\n\tthread: {thread}\nstack backtrace:\n{backtrace}");
    if reentrant || super::logger().is_none() {
        eprintln!("[{thread}] panicked: {exception}");
        if reentrant {
            return;
        }
    }
    let Some(ctx) = CTX.get() else { return };
    if fatal {
        tracing::error!("Encountered an unexpected exception\n{exception}");
    } else {
        tracing::error!("Unexpected panic in thread '{thread}' (the server keeps running)\n{exception}");
        if ctx.non_fatal_reports.fetch_add(1, Ordering::Relaxed) >= 5 {
            return;
        }
    }
    let mut save_note = String::new();
    if fatal {
        if thread == SERVER_THREAD {
            save_note =
                "not saved: the panic happened on the tick thread, whose state cannot be saved safely; the last save on disk is kept"
                    .into();
        } else if let Some(save) = ctx.save.lock().as_ref() {
            tracing::error!("Saving the world before exiting (panic outside the tick thread)");
            save_note = match save(Duration::from_secs(60)) {
                Ok(()) => "saved by the tick thread after the panic".into(),
                Err(e) => format!("emergency save failed: {e}"),
            };
            tracing::error!("Emergency save: {save_note}");
        } else {
            save_note = "not saved: the server had not finished starting".into();
        }
    }
    let description = if !fatal {
        "Unexpected panic in a network task (server kept running)"
    } else if thread == SERVER_THREAD {
        "Exception in server tick loop"
    } else {
        "Unexpected panic (server stopped)"
    };
    let status = ctx.status.lock().as_ref().map(|f| f()).unwrap_or_default();
    let report = build_report(&ctx.dir, description, &exception, &thread, &location, &save_note, &status, ctx.started.elapsed());
    match write_report(&ctx.dir, &report) {
        Ok(p) => tracing::error!("This crash report has been saved to: {}", p.display()),
        Err(e) => tracing::error!("We were unable to save this crash report to disk. ({e})"),
    }
    super::flush();
    if !fatal {
        ctx.handling.store(false, Ordering::SeqCst);
    } else if thread != SERVER_THREAD && cfg!(panic = "unwind") {
        // same outcome as the release build (panic = "abort"): a fatal panic ends the process;
        // a Server-thread panic unwinds to main, which exits with code 1
        super::rotate::wait_idle();
        std::process::exit(1);
    }
}

const NUGGETS: &[&str] = &[
    "Who set us up the TNT?",
    "Everything's going to plan. No, really, that was supposed to happen.",
    "Uh... Did I do that?",
    "Oops.",
    "Why did you do that?",
    "I feel sad now :(",
    "My bad.",
    "I let you down. Sorry :(",
    "But it works on my machine.",
];

fn read_redacted(path: &Path, toml: bool) -> String {
    match std::fs::read_to_string(path) {
        Ok(t) if toml => redact::redact_toml(&t),
        Ok(t) => redact::redact_properties(&t),
        Err(_) => "(not present)\n".into(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_report(
    dir: &Path,
    description: &str,
    exception: &str,
    thread: &str,
    location: &str,
    save_note: &str,
    status: &[(String, String)],
    uptime: Duration,
) -> String {
    let now = chrono::Local::now();
    let nanos = now.timestamp_subsec_nanos() as usize;
    let mut b = String::new();
    let _ = writeln!(b, "---- Minecraft Crash Report ----\n// {}\n", NUGGETS[nanos % NUGGETS.len()]);
    let _ = writeln!(b, "Time: {}", now.format("%Y-%m-%d %H:%M:%S"));
    let _ = write!(b, "Description: {description}\n\n{exception}\n\n");
    b.push_str("A detailed walkthrough of the error, its code path and all known details is as follows:\n");
    b.push_str(&"-".repeat(87));
    b.push_str("\n\n-- Head --\n");
    let _ = write!(b, "Thread: {thread}\nStacktrace:\n\tat {location}\n\n");
    b.push_str("-- mcrs --\nDetails:\n");
    let _ = writeln!(b, "\tVersion: {}", super::version_line());
    let _ = writeln!(b, "\tGit Commit: {}", super::GIT_COMMIT);
    let _ = writeln!(b, "\tPanic Strategy: {}", super::panic_strategy());
    let _ = writeln!(b, "\tUptime: {}s", uptime.as_secs());
    if !save_note.is_empty() {
        let _ = writeln!(b, "\tWorld Save: {save_note}");
    }
    b.push_str("\n-- server.properties (secrets redacted) --\n");
    let props = std::fs::read_to_string(dir.join("server.properties")).unwrap_or_default();
    let toml = std::fs::read_to_string(dir.join("mcrs.toml")).unwrap_or_default();
    let secrets = redact::secret_values(&props, &toml);
    b.push_str(&read_redacted(&dir.join("server.properties"), false));
    b.push_str("\n-- mcrs.toml (secrets redacted) --\n");
    b.push_str(&read_redacted(&dir.join("mcrs.toml"), true));
    b.push_str("\n-- Recent log (last 200 lines) --\n");
    for l in super::recent_lines(200) {
        b.push_str(&redact::scrub(&l, &secrets));
        b.push('\n');
    }
    let s = SystemInfo::collect();
    b.push_str("\n-- System Details --\nDetails:");
    let mut d = |k: &str, v: String| {
        let _ = write!(b, "\n\t{k}: {v}");
    };
    d("Minecraft Version", mc_data::GAME_VERSION.into());
    d("Minecraft Version ID", mc_data::GAME_VERSION.into());
    d("Operating System", s.os.clone());
    d("Operating System Version", s.distro.clone().unwrap_or_else(|| "unknown".into()));
    d("Java Version", "none (mcrs is a native Rust server; no Java runtime is used)".into());
    d(
        "Memory",
        format!(
            "process RSS {} (peak {}), host {} total / {} available",
            s.process_rss.map(mib).unwrap_or_else(|| "?".into()),
            s.process_peak_rss.map(mib).unwrap_or_else(|| "?".into()),
            s.mem_total.map(gib).unwrap_or_else(|| "?".into()),
            s.mem_available.map(gib).unwrap_or_else(|| "?".into())
        ),
    );
    d("CPUs", s.logical_cpus.to_string());
    d("Processor Name", s.cpu_model.clone().unwrap_or_else(|| "unknown".into()));
    d("Threads", s.process_threads.map(|t| t.to_string()).unwrap_or_else(|| "?".into()));
    if let Some((free, total)) = super::sysinfo::disk_space(dir) {
        d("Disk", format!("{} free of {}", gib(free), gib(total)));
    }
    for (k, v) in status {
        d(k, v.clone());
    }
    d("Is Modded", "Yes: mcrs (Rust reimplementation of the dedicated server, brand \"mcrs\")".into());
    d("Type", "Dedicated Server (mcrs)".into());
    b.push('\n');
    b
}

/// Write to `crash-reports/crash-<time>-server.txt` (unique name if the second is taken).
pub fn write_report(dir: &Path, report: &str) -> std::io::Result<PathBuf> {
    let reports = dir.join("crash-reports");
    std::fs::create_dir_all(&reports)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H.%M.%S").to_string();
    let mut path = reports.join(format!("crash-{stamp}-server.txt"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = reports.join(format!("crash-{stamp}-{n}-server.txt"));
    }
    std::fs::write(&path, report)?;
    Ok(std::path::absolute(&path).unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_shape_and_redaction() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("server.properties"), "management-server-secret=CRASHSECRET-7f3a9c2e41b8\nmotd=hi\n").unwrap();
        std::fs::write(d.path().join("mcrs.toml"), "[skins.providers.mineskin]\napi_key = \"msk_CRASHKEY_00112233\"\n").unwrap();
        let ex = "mcrs panic: boom\n\tat src/x.rs:1:1\n\tthread: Server thread\nstack backtrace:\n   0: x";
        let r = build_report(
            d.path(),
            "Exception in server tick loop",
            ex,
            SERVER_THREAD,
            "src/x.rs:1:1",
            "not saved",
            &[("Player Count".into(), "0 / 20".into())],
            Duration::from_secs(5),
        );
        assert!(r.starts_with("---- Minecraft Crash Report ----\n// "));
        assert!(r.contains("\nDescription: Exception in server tick loop\n\nmcrs panic: boom\n"));
        assert!(r.contains("-- System Details --\nDetails:\n\tMinecraft Version: 26.3"));
        assert!(r.contains("\tPlayer Count: 0 / 20") && r.contains("Git Commit: "));
        assert!(!r.contains("CRASHSECRET") && !r.contains("msk_CRASHKEY"), "{r}");
        let p = write_report(d.path(), &r).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("crash-") && name.ends_with("-server.txt") && name.len() == "crash-2026-11-02_19.35.30-server.txt".len(),
            "{name}"
        );
        let p2 = write_report(d.path(), &r).unwrap();
        assert_ne!(p, p2);
    }
}
