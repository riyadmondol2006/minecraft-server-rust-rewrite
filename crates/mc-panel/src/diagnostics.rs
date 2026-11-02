//! Error diagnostics: common crash/misconfiguration patterns in console output, and
//! `crash-reports/*.txt` summaries.

use std::path::Path;

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub id: &'static str,
    pub title: &'static str,
    pub severity: &'static str,
    pub hint: &'static str,
    pub example: String,
    pub count: usize,
}

struct Pattern {
    id: &'static str,
    needles: &'static [&'static str],
    title: &'static str,
    severity: &'static str,
    hint: &'static str,
}

const PATTERNS: &[Pattern] = &[
    Pattern {
        id: "oom",
        needles: &["java.lang.OutOfMemoryError", "memory allocation of", "Out of memory"],
        title: "Out of memory",
        severity: "critical",
        hint: "Increase -Xmx / the memory limit, or lower view-distance and simulation-distance.",
    },
    Pattern {
        id: "bind",
        needles: &["FAILED TO BIND TO PORT", "Address already in use", "Failed to bind"],
        title: "Port already in use",
        severity: "critical",
        hint: "Another process is using server-port (or the management port). Change server-port or stop the other server.",
    },
    Pattern {
        id: "eula",
        needles: &["You need to agree to the EULA"],
        title: "EULA not accepted",
        severity: "critical",
        hint: "Accept the Minecraft EULA in the instance settings (writes eula=true).",
    },
    Pattern {
        id: "java_version",
        needles: &["UnsupportedClassVersionError", "has been compiled by a more recent version of the Java Runtime"],
        title: "Java too old",
        severity: "critical",
        hint: "Minecraft 26.x needs Java 25 or newer. Point java_path at a newer JDK.",
    },
    Pattern {
        id: "jar_missing",
        needles: &["Unable to access jarfile", "Error: Invalid or corrupt jarfile"],
        title: "Server jar missing or corrupt",
        severity: "critical",
        hint: "Check the server_jar path in the instance settings.",
    },
    Pattern {
        id: "session_lock",
        needles: &["session.lock", "already locked", "LevelStorageException"],
        title: "World is locked by another process",
        severity: "critical",
        hint: "Another server is using this world folder; stop it or remove a stale session.lock while all servers are stopped.",
    },
    Pattern {
        id: "tick_crash",
        needles: &["Encountered an unexpected exception", "Exception in server tick loop"],
        title: "Exception in the server tick loop",
        severity: "critical",
        hint: "See the newest crash report under crash-reports/ for the stack trace.",
    },
    Pattern {
        id: "watchdog",
        needles: &["A single server tick took", "Considering it to be crashed, server will forcibly shutdown"],
        title: "Watchdog killed a stalled tick",
        severity: "critical",
        hint: "A tick took longer than max-tick-time. Look for heavy redstone/entities, or raise max-tick-time (-1 disables).",
    },
    Pattern {
        id: "level_read",
        needles: &["Failed to load level", "Failed to read level", "Exception reading", "Failed to load data for", "Couldn't load chunk"],
        title: "World data could not be read",
        severity: "warning",
        hint: "Possible corruption. Validate the world on the Worlds page and restore a backup if needed.",
    },
    Pattern {
        id: "overloaded",
        needles: &["Can't keep up! Is the server overloaded?"],
        title: "Server is overloaded",
        severity: "warning",
        hint: "Ticks are taking longer than 50 ms. Reduce view/simulation distance, entities, or add CPU.",
    },
    Pattern {
        id: "datapack",
        needles: &["Failed to load datapacks", "Errors in currently selected data packs"],
        title: "Data pack errors",
        severity: "warning",
        hint: "A data pack failed to load. Disable recently added packs on the Data packs page.",
    },
    Pattern {
        id: "mgmt_tls",
        needles: &["Failed to start management server", "management server"],
        title: "Management server problem",
        severity: "info",
        hint: "The panel needs the management server on localhost without TLS; it configures this automatically on start.",
    },
    Pattern {
        id: "spawn_fail",
        needles: &["failed to spawn:"],
        title: "Process could not be started",
        severity: "critical",
        hint: "Check java_path / binary path and permissions.",
    },
];

pub fn diagnose_lines(lines: &[String]) -> Vec<Finding> {
    let mut out: Vec<Finding> = Vec::new();
    for line in lines {
        for p in PATTERNS {
            if p.needles.iter().any(|n| line.contains(n)) {
                // The management-server pattern is broad; only count error lines.
                if p.id == "mgmt_tls" && !(line.contains("ERROR") || line.contains("WARN")) {
                    continue;
                }
                if let Some(f) = out.iter_mut().find(|f| f.id == p.id) {
                    f.count += 1;
                } else {
                    out.push(Finding {
                        id: p.id,
                        title: p.title,
                        severity: p.severity,
                        hint: p.hint,
                        example: line.chars().take(500).collect(),
                        count: 1,
                    });
                }
            }
        }
    }
    let rank = |s: &str| match s {
        "critical" => 0,
        "warning" => 1,
        _ => 2,
    };
    out.sort_by_key(|f| rank(f.severity));
    out
}

#[derive(Clone, Debug, Serialize)]
pub struct CrashReport {
    pub file: String,
    pub modified: i64,
    pub size: u64,
    pub description: Option<String>,
    pub exception: Option<String>,
}

pub fn crash_reports(instance_dir: &Path) -> Vec<CrashReport> {
    let dir = instance_dir.join("crash-reports");
    let mut v: Vec<CrashReport> = std::fs::read_dir(&dir)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let m = e.metadata().ok()?;
                    let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
                    let head = std::fs::read(e.path()).ok().map(|b| String::from_utf8_lossy(&b[..b.len().min(64 * 1024)]).into_owned());
                    let (description, exception) = head.as_deref().map(parse_crash_head).unwrap_or((None, None));
                    Some(CrashReport {
                        file: e.file_name().to_string_lossy().into_owned(),
                        modified,
                        size: m.len(),
                        description,
                        exception,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|r| std::cmp::Reverse(r.modified));
    v
}

fn parse_crash_head(s: &str) -> (Option<String>, Option<String>) {
    let mut desc = None;
    let mut exc = None;
    let mut lines = s.lines();
    while let Some(l) = lines.next() {
        if let Some(d) = l.strip_prefix("Description: ") {
            desc = Some(d.trim().to_string());
            // The exception line follows after a blank line.
            for l2 in lines.by_ref() {
                if !l2.trim().is_empty() {
                    exc = Some(l2.trim().chars().take(500).collect());
                    break;
                }
            }
            break;
        }
    }
    (desc, exc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_patterns() {
        let lines = vec![
            "[12:00:00] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2500ms or 50 ticks behind".to_string(),
            "[12:00:01] [Server thread/WARN]: Can't keep up! Is the server overloaded? Running 2100ms".to_string(),
            "java.lang.OutOfMemoryError: Java heap space".to_string(),
        ];
        let f = diagnose_lines(&lines);
        assert_eq!(f[0].id, "oom");
        assert_eq!(f.iter().find(|x| x.id == "overloaded").unwrap().count, 2);
    }

    #[test]
    fn crash_head() {
        let s = "---- Minecraft Crash Report ----\n// Oops\n\nTime: 2026-11-01\nDescription: Exception in server tick loop\n\njava.lang.NullPointerException: boom\n\tat x.y";
        let (d, e) = parse_crash_head(s);
        assert_eq!(d.as_deref(), Some("Exception in server tick loop"));
        assert_eq!(e.as_deref(), Some("java.lang.NullPointerException: boom"));
    }
}
