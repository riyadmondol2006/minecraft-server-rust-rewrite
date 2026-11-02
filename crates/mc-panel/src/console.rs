//! Per-instance console: bounded in-memory ring buffer, live broadcast and persistent rotated
//! log files (`<data>/console/<instance>/console.log`, rotated to `console-<ts>.log.gz`).

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::broadcast;

use crate::db::now_ms;

pub const RING_LINES: usize = 5000;
pub const MAX_LINE: usize = 16 * 1024;
/// Longest stdout line read at all (entity-data replies of players with full inventories).
pub const MAX_RAW_LINE: usize = 1 << 20;
const ROTATE_BYTES: u64 = 16 << 20;
const KEEP_ROTATED: usize = 10;

#[derive(Clone, Debug, Serialize)]
pub struct Line {
    pub seq: u64,
    pub ts: i64,
    /// "out", "err", "cmd" (command sent by a user), "panel" (supervisor messages)
    pub stream: &'static str,
    pub text: String,
    /// Output of the panel's own `tick query` probe (hidden by default in the UI).
    pub probe: bool,
}

struct Inner {
    lines: VecDeque<Line>,
    next_seq: u64,
}

pub struct Console {
    inner: Mutex<Inner>,
    pub tx: broadcast::Sender<Line>,
    log: Mutex<Option<(File, u64)>>,
    dir: PathBuf,
}

impl Console {
    pub fn new(dir: PathBuf) -> Console {
        let _ = std::fs::create_dir_all(&dir);
        Console {
            inner: Mutex::new(Inner { lines: VecDeque::with_capacity(RING_LINES), next_seq: 1 }),
            tx: broadcast::channel(2048).0,
            log: Mutex::new(None),
            dir,
        }
    }

    pub fn log_dir(&self) -> &Path {
        &self.dir
    }

    pub fn push(&self, stream: &'static str, text: &str, probe: bool) -> Line {
        let mut text: String = text.trim_end_matches(['\r', '\n']).to_string();
        if text.len() > MAX_LINE {
            let mut cut = MAX_LINE;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            text.push_str(" …[truncated]");
        }
        // Strip terminal control sequences except plain text (ANSI colours from some launchers).
        let text = strip_ansi(&text);
        let line = {
            let mut g = self.inner.lock();
            let line = Line { seq: g.next_seq, ts: now_ms(), stream, text, probe };
            g.next_seq += 1;
            if g.lines.len() >= RING_LINES {
                g.lines.pop_front();
            }
            g.lines.push_back(line.clone());
            line
        };
        self.persist(&line);
        let _ = self.tx.send(line.clone());
        line
    }

    pub fn backlog(&self, after_seq: u64, limit: usize) -> Vec<Line> {
        let g = self.inner.lock();
        let v: Vec<Line> = g.lines.iter().filter(|l| l.seq > after_seq).cloned().collect();
        let skip = v.len().saturating_sub(limit);
        v.into_iter().skip(skip).collect()
    }

    pub fn tail_text(&self, n: usize) -> Vec<String> {
        let g = self.inner.lock();
        g.lines.iter().rev().take(n).map(|l| l.text.clone()).collect::<Vec<_>>().into_iter().rev().collect()
    }

    fn persist(&self, line: &Line) {
        let mut g = self.log.lock();
        if g.is_none() {
            let p = self.dir.join("console.log");
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&p) {
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                *g = Some((f, len));
            }
        }
        let Some((f, len)) = g.as_mut() else { return };
        let ts = chrono::DateTime::from_timestamp_millis(line.ts)
            .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S%.3f").to_string())
            .unwrap_or_default();
        let s = format!("{ts} [{}] {}\n", line.stream, line.text);
        if f.write_all(s.as_bytes()).is_ok() {
            *len += s.len() as u64;
        }
        if *len >= ROTATE_BYTES {
            *g = None;
            self.rotate();
        }
    }

    fn rotate(&self) {
        let src = self.dir.join("console.log");
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let dst = self.dir.join(format!("console-{stamp}.log"));
        if std::fs::rename(&src, &dst).is_err() {
            return;
        }
        let dir = self.dir.clone();
        std::thread::spawn(move || {
            if let Ok(data) = std::fs::read(&dst) {
                let gz_path = dst.with_extension("log.gz");
                if let Ok(f) = File::create(&gz_path) {
                    let mut enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
                    if enc.write_all(&data).and_then(|_| enc.finish().map(|_| ())).is_ok() {
                        let _ = std::fs::remove_file(&dst);
                    }
                }
            }
            let mut old: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map(|it| it.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(".log.gz")).collect())
                .unwrap_or_default();
            old.sort();
            while old.len() > KEEP_ROTATED {
                let _ = std::fs::remove_file(old.remove(0));
            }
        });
    }
}

pub fn strip_ansi(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                for d in it.by_ref() {
                    if ('@'..='~').contains(&d) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The log message part of a vanilla log4j console line (`[12:00:00] [Thread/INFO]: msg`).
pub fn message_part(line: &str) -> &str {
    if line.starts_with('[')
        && let Some(i) = line.find("]: ") {
            return &line[i + 3..];
        }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_and_backlog() {
        let d = tempfile::tempdir().unwrap();
        let c = Console::new(d.path().to_path_buf());
        for i in 0..(RING_LINES + 10) {
            c.push("out", &format!("line {i}"), false);
        }
        let all = c.backlog(0, usize::MAX);
        assert_eq!(all.len(), RING_LINES);
        assert_eq!(all.last().unwrap().text, format!("line {}", RING_LINES + 9));
        let after = c.backlog(all[all.len() - 3].seq, 100);
        assert_eq!(after.len(), 2);
        assert!(std::fs::read_to_string(d.path().join("console.log")).unwrap().contains("[out] line 0"));
    }

    #[test]
    fn ansi_and_message() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m"), "red");
        assert_eq!(message_part("[23:19:40] [Server thread/INFO]: Done (1.2s)!"), "Done (1.2s)!");
        assert_eq!(message_part("plain"), "plain");
    }
}
