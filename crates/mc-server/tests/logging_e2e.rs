//! Logging & diagnostics against the real `mcrs` binary: vanilla `latest.log` layout and startup
//! rotation, `debug.log`, no secrets in any log, crash reports for a tick-thread panic and for a
//! panic elsewhere (with the emergency save). Ports 25941-25944. Needs `server.jar` at the repo
//! root (vanilla data).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MGMT_SECRET: &str = "LOGTESTsecretZq8rT2vLx9KpW4nB7cYd1Fh6";
const RCON_PW: &str = "LOGTEST-rcon-S3cr3t-Pa55";
const MINESKIN: &str = "msk_LOGTEST_9f8e7d6c5b4a3210fedcba98";

fn jar() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../server.jar");
    p.exists().then_some(p)
}

fn setup(dir: &Path, port: u16, mgmt: u16) {
    std::fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    std::fs::write(
        dir.join("server.properties"),
        format!(
            "online-mode=false\nserver-port={port}\nview-distance=3\nsimulation-distance=3\nlevel-type=minecraft\\:flat\n\
             management-server-enabled=true\nmanagement-server-host=127.0.0.1\nmanagement-server-port={mgmt}\n\
             management-server-tls-enabled=false\nmanagement-server-secret={MGMT_SECRET}\nrcon.password={RCON_PW}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("mcrs.toml"),
        format!("[logging]\ndebug-level = \"debug\"\n\n[skins.providers.mineskin]\napi_key = \"{MINESKIN}\"\n"),
    )
    .unwrap();
}

/// Run mcrs until it exits; `stop_after_done` sends `stop` once "Done (" appears.
fn run(dir: &Path, jar: &Path, env: &[(&str, &str)], stop_after_done: bool) -> (std::process::ExitStatus, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mcrs"));
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .args(["--vanilla"])
        .arg(jar)
        .args(["--threads", "2", "nogui"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcrs");
    let mut stdin = child.stdin.take().unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        use std::io::BufRead;
        let mut all = String::new();
        for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
            all.push_str(&l);
            all.push('\n');
            let _ = tx.send(l);
        }
        all
    });
    let end = Instant::now() + Duration::from_secs(120);
    let mut stopped = false;
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            let out = reader.join().unwrap();
            return (st, out);
        }
        if Instant::now() > end {
            let _ = child.kill();
            panic!("mcrs did not exit in time");
        }
        if let Ok(l) = rx.recv_timeout(Duration::from_millis(200))
            && stop_after_done
            && !stopped
            && l.contains("Done (")
        {
            writeln!(stdin, "say logging e2e").unwrap();
            writeln!(stdin, "stop").unwrap();
            stdin.flush().unwrap();
            stopped = true;
        }
    }
}

fn assert_no_secrets(what: &str, text: &str) {
    for s in [MGMT_SECRET, RCON_PW, MINESKIN] {
        assert!(!text.contains(s), "{what} contains the secret {s}");
    }
}

/// `[HH:MM:SS] [thread/LEVEL]: msg` — the shape of the official server's latest.log.
fn vanilla_shape(l: &str) -> bool {
    let b = l.as_bytes();
    b.len() > 14
        && b[0] == b'['
        && b[3] == b':'
        && b[6] == b':'
        && &l[9..11] == "] "
        && b[11] == b'['
        && l[1..9].chars().filter(char::is_ascii_digit).count() == 6
        && l.find("]: ").is_some_and(|i| {
            let tl = &l[12..i];
            tl.rsplit_once('/').is_some_and(|(t, lv)| !t.is_empty() && ["INFO", "WARN", "ERROR", "DEBUG", "TRACE"].contains(&lv))
        })
}

#[test]
fn latest_log_debug_log_rotation_and_crash_reports() {
    let Some(jar) = jar() else {
        eprintln!("skipping: no server.jar at the repo root");
        return;
    };
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    setup(dir, 25941, 25942);
    // a previous session's log must be archived (vanilla), not truncated
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    std::fs::write(dir.join("logs/latest.log"), "[10:00:00] [Server thread/INFO]: previous session\n").unwrap();

    // 1. normal start/stop
    let (st, stdout) = run(dir, &jar, &[], true);
    assert!(st.success(), "{st:?}\n{stdout}");
    let latest = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap();
    for l in latest.lines() {
        assert!(vanilla_shape(l) || l.starts_with(' ') || l.starts_with('\t') || !l.starts_with('['), "not vanilla-shaped: {l:?}");
    }
    assert!(latest.lines().any(|l| l.ends_with("[Server thread/INFO]: Starting minecraft server version 26.3")), "{latest}");
    assert!(latest.contains("[Server thread/INFO]: Done ("), "{latest}");
    assert!(latest.contains("[Server thread/INFO]: mcrs ") && latest.contains("commit "), "build line");
    assert!(latest.contains("System: ") && latest.contains("Java: not used"), "system line");
    assert!(latest.contains("[Server thread/INFO]: Stopping server"));
    assert!(latest.contains("[Server] logging e2e"), "console say");
    assert_eq!(
        stdout.lines().filter(|l| vanilla_shape(l)).count(),
        latest.lines().filter(|l| vanilla_shape(l)).count(),
        "console = latest.log"
    );
    let archives: Vec<String> = std::fs::read_dir(dir.join("logs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".log.gz") && !n.starts_with("debug"))
        .collect();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert_eq!(archives, vec![format!("{today}-1.log.gz")], "previous session archived");
    let debug = std::fs::read_to_string(dir.join("logs/debug.log")).unwrap();
    assert!(debug.lines().any(|l| l.contains("/DEBUG] [mc_server")), "debug lines with module targets");
    assert!(debug.lines().all(|l| !l.starts_with('[') || l.as_bytes().get(20) == Some(&b'.')), "ms timestamps");
    assert!(debug.contains("server.properties (secrets redacted)"));
    assert_no_secrets("latest.log", &latest);
    assert_no_secrets("debug.log", &debug);
    assert_no_secrets("stdout", &stdout);

    // 2. panic on the tick thread → crash report, exit code 1
    let (st, stdout) = run(dir, &jar, &[("MCRS_TEST_CRASH", "tick")], false);
    assert!(!st.success());
    let latest = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap();
    assert!(latest.contains("[Server thread/ERROR]: Encountered an unexpected exception"), "{latest}");
    assert!(latest.contains("[Server thread/ERROR]: This crash report has been saved to: "), "{latest}");
    let reports: Vec<PathBuf> = std::fs::read_dir(dir.join("crash-reports")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(reports.len(), 1);
    let r = std::fs::read_to_string(&reports[0]).unwrap();
    assert!(r.starts_with("---- Minecraft Crash Report ----"));
    assert!(r.contains("Description: Exception in server tick loop\n\nmcrs panic: MCRS_TEST_CRASH=tick"), "{r}");
    assert!(r.contains("-- Recent log (last 200 lines) --") && r.contains("Starting minecraft server version"));
    assert!(r.contains("World Save: not saved"), "{r}");
    assert!(r.contains("management-server-secret=<redacted>") && r.contains("api_key = \"<redacted>\""));
    assert_no_secrets("crash report", &r);
    assert_no_secrets("stdout", &stdout);

    // 3. panic outside the tick thread → emergency save by the healthy tick thread
    let (st, _) = run(dir, &jar, &[("MCRS_TEST_CRASH", "worker")], false);
    assert!(!st.success());
    let latest = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap();
    assert!(latest.contains("[mcrs-test-crash/ERROR]: Encountered an unexpected exception"), "{latest}");
    assert!(latest.contains("Saved the game"), "emergency save ran:\n{latest}");
    let mut reports: Vec<PathBuf> = std::fs::read_dir(dir.join("crash-reports")).unwrap().flatten().map(|e| e.path()).collect();
    reports.sort();
    assert_eq!(reports.len(), 2);
    let r = std::fs::read_to_string(reports.iter().find(|p| std::fs::read_to_string(p).unwrap().contains("worker")).unwrap()).unwrap();
    assert!(r.contains("Description: Unexpected panic (server stopped)") && r.contains("World Save: saved by the tick thread"), "{r}");
    // three runs → two archived sessions for today (+ the first session's)
    let n = std::fs::read_dir(dir.join("logs")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&today)).count();
    assert_eq!(n, 3);
    // keep a copy for docs/inspection
    let keep = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../run/logging/e2e-sample");
    let _ = std::fs::create_dir_all(&keep);
    let _ = std::fs::copy(dir.join("logs/latest.log"), keep.join("latest.log"));
    let _ = std::fs::copy(&reports[0], keep.join("crash-report.txt"));
}
