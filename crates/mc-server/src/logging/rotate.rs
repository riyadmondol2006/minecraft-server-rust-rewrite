//! Log files and rotation.
//!
//! `latest.log` follows vanilla's log4j2 RollingRandomAccessFile (verified against the official
//! 26.3 server, see docs/logging.md): on startup a non-empty latest.log becomes
//! `YYYY-MM-DD-N.log.gz` where the date is the file's last-modified date and N = highest index
//! for that date + 1; at most 7 per date (DefaultRolloverStrategy max=7: the lowest index is
//! deleted and the rest shift down); an empty latest.log is just truncated. The same happens at
//! midnight while running (TimeBasedTriggeringPolicy, named after the day that ended).
//!
//! `debug.log` rotates by size to `debug-1.log.gz` (newest) … `debug-N.log.gz`, and on startup.
//! Compression after a runtime rotation runs on a background thread so the tick thread never
//! waits for gzip; leftovers of an interrupted compression (`*.rolling`) are finished on open.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;

use chrono::{Datelike, NaiveDate};

/// vanilla DefaultRolloverStrategy default `max`
pub const VANILLA_MAX_PER_DAY: u32 = 7;

type Job = Box<dyn FnOnce() + Send>;

fn compressor() -> &'static mpsc::Sender<Job> {
    static TX: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let _ = std::thread::Builder::new().name("Log compressor".into()).spawn(move || {
            for job in rx {
                job();
            }
        });
        tx
    })
}

fn background(job: impl FnOnce() + Send + 'static) {
    if let Err(e) = compressor().send(Box::new(job)) {
        // the compressor thread is gone: do it here
        (e.0)();
    }
}

/// Block until every queued background compression has finished (tests, shutdown).
pub fn wait_idle() {
    let (tx, rx) = mpsc::channel();
    background(move || {
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(std::time::Duration::from_secs(60));
}

/// gzip `src` into `dst` (via `dst.tmp` + rename) and remove `src`.
pub fn gzip_file(src: &Path, dst: &Path) -> io::Result<()> {
    let tmp = dst.with_extension("gz.tmp");
    {
        let mut input = File::open(src)?;
        let out = File::create(&tmp)?;
        let mut enc = flate2::write::GzEncoder::new(io::BufWriter::new(out), flate2::Compression::default());
        io::copy(&mut input, &mut enc)?;
        let w = enc.finish()?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    }
    std::fs::rename(&tmp, dst)?;
    std::fs::remove_file(src)
}

fn local_date_of(t: std::time::SystemTime) -> NaiveDate {
    chrono::DateTime::<chrono::Local>::from(t).date_naive()
}

fn date_prefix(d: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}-", d.year(), d.month(), d.day())
}

/// Indices of existing `YYYY-MM-DD-N.log.gz` archives for `date`, ascending.
fn indices_for(dir: &Path, date: NaiveDate) -> Vec<u32> {
    let prefix = date_prefix(date);
    let mut v: Vec<u32> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    let rest = n.strip_prefix(&prefix)?;
                    let idx = rest.strip_suffix(".log.gz").or_else(|| rest.strip_suffix(".log.rolling"))?;
                    idx.parse::<u32>().ok().filter(|i| *i > 0)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v.dedup();
    v
}

fn archive_name(dir: &Path, date: NaiveDate, idx: u32) -> PathBuf {
    dir.join(format!("{}{idx}.log.gz", date_prefix(date)))
}

/// Reserve the archive path for `date` the way log4j does (highest + 1, max 7 per date: drop
/// the lowest and shift the others down).
pub fn next_archive(dir: &Path, date: NaiveDate) -> io::Result<PathBuf> {
    let idx = indices_for(dir, date);
    let highest = idx.last().copied().unwrap_or(0);
    if highest < VANILLA_MAX_PER_DAY {
        return Ok(archive_name(dir, date, highest + 1));
    }
    let lowest = idx[0];
    let _ = std::fs::remove_file(archive_name(dir, date, lowest));
    for &i in &idx[1..] {
        let from = archive_name(dir, date, i);
        if from.exists() {
            std::fs::rename(&from, archive_name(dir, date, i - 1))?;
        }
    }
    Ok(archive_name(dir, date, highest))
}

/// All `YYYY-MM-DD-N.log.gz` archives, oldest first.
pub fn list_archives(dir: &Path) -> Vec<(NaiveDate, u32, PathBuf)> {
    let mut v: Vec<(NaiveDate, u32, PathBuf)> = std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    let stem = n.strip_suffix(".log.gz")?;
                    if stem.len() < 12 {
                        return None;
                    }
                    let date = NaiveDate::parse_from_str(&stem[..10], "%Y-%m-%d").ok()?;
                    let idx = stem[10..].strip_prefix('-')?.parse::<u32>().ok()?;
                    Some((date, idx, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Keep only the newest `keep` archives (0 = keep all, like vanilla).
pub fn prune_archives(dir: &Path, keep: u32) {
    if keep == 0 {
        return;
    }
    let v = list_archives(dir);
    let excess = v.len().saturating_sub(keep as usize);
    for (_, _, p) in v.into_iter().take(excess) {
        let _ = std::fs::remove_file(p);
    }
}

/// Finish compressions interrupted by a crash (`*.log.rolling` → `*.log.gz`).
fn finish_leftovers(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if let Some(stem) = n.strip_suffix(".log.rolling") {
            let dst = dir.join(format!("{stem}.log.gz"));
            if !dst.exists() {
                let _ = gzip_file(&e.path(), &dst);
            }
        }
    }
}

fn open_append(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

/// `logs/latest.log` with vanilla startup + daily rotation.
pub struct DailyFile {
    dir: PathBuf,
    path: PathBuf,
    file: File,
    date: NaiveDate,
    archive_max: u32,
}

impl DailyFile {
    /// Rotate a previous non-empty latest.log, then start a new one. Returns the archive that
    /// was written, if any.
    pub fn open(dir: &Path, archive_max: u32) -> io::Result<(DailyFile, Option<PathBuf>)> {
        std::fs::create_dir_all(dir)?;
        finish_leftovers(dir);
        let path = dir.join("latest.log");
        let mut rotated = None;
        if let Ok(m) = std::fs::metadata(&path)
            && m.len() > 0
        {
            let date = local_date_of(m.modified()?);
            let dst = next_archive(dir, date)?;
            gzip_file(&path, &dst)?;
            rotated = Some(dst);
            prune_archives(dir, archive_max);
        }
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(&path)?;
        let date = chrono::Local::now().date_naive();
        Ok((DailyFile { dir: dir.to_path_buf(), path, file, date, archive_max }, rotated))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, now: &chrono::DateTime<chrono::Local>, line: &[u8]) {
        let today = now.date_naive();
        if today != self.date {
            self.roll(today);
        }
        let _ = self.file.write_all(line);
    }

    /// Midnight rollover: archive under the day that ended, compress in the background.
    fn roll(&mut self, today: NaiveDate) {
        let ended = self.date;
        self.date = today;
        if std::fs::metadata(&self.path).map(|m| m.len() == 0).unwrap_or(true) {
            return;
        }
        let Ok(dst) = next_archive(&self.dir, ended) else { return };
        let rolling = dst.with_extension("rolling");
        if std::fs::rename(&self.path, &rolling).is_err() {
            return;
        }
        match OpenOptions::new().create(true).write(true).truncate(true).open(&self.path) {
            Ok(f) => self.file = f,
            Err(_) => return,
        }
        let (dir, keep) = (self.dir.clone(), self.archive_max);
        background(move || {
            let _ = gzip_file(&rolling, &dst);
            prune_archives(&dir, keep);
        });
    }

    pub fn sync(&mut self) {
        let _ = self.file.sync_data();
    }
}

/// A file rotated by size: `<base>.log` → `<base>-1.log.gz` … `<base>-N.log.gz`.
pub struct SizeFile {
    dir: PathBuf,
    base: String,
    path: PathBuf,
    file: File,
    size: u64,
    max_bytes: u64,
    max_files: u32,
    seq: u64,
}

impl SizeFile {
    pub fn open(dir: &Path, base: &str, max_bytes: u64, max_files: u32) -> io::Result<SizeFile> {
        std::fs::create_dir_all(dir)?;
        finish_leftovers(dir);
        let path = dir.join(format!("{base}.log"));
        if std::fs::metadata(&path).map(|m| m.len() > 0).unwrap_or(false) {
            shift_numbered(dir, base, max_files);
            gzip_file(&path, &numbered(dir, base, 1))?;
        }
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(&path)?;
        Ok(SizeFile {
            dir: dir.to_path_buf(),
            base: base.to_owned(),
            path,
            file,
            size: 0,
            max_bytes: max_bytes.max(1024),
            max_files: max_files.max(1),
            seq: 0,
        })
    }

    /// Re-open an existing file for appending (no startup rotation; the panel's own log).
    pub fn open_append(dir: &Path, base: &str, max_bytes: u64, max_files: u32) -> io::Result<SizeFile> {
        std::fs::create_dir_all(dir)?;
        finish_leftovers(dir);
        let path = dir.join(format!("{base}.log"));
        let file = open_append(&path)?;
        let size = file.metadata()?.len();
        Ok(SizeFile {
            dir: dir.to_path_buf(),
            base: base.to_owned(),
            path,
            file,
            size,
            max_bytes: max_bytes.max(1024),
            max_files: max_files.max(1),
            seq: 0,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&mut self, line: &[u8]) {
        if self.size > 0 && self.size + line.len() as u64 > self.max_bytes {
            self.rotate();
        }
        if self.file.write_all(line).is_ok() {
            self.size += line.len() as u64;
        }
    }

    fn rotate(&mut self) {
        self.seq += 1;
        let rolling = self.dir.join(format!("{}.{}-{}.log.rolling", self.base, std::process::id(), self.seq));
        if std::fs::rename(&self.path, &rolling).is_err() {
            return;
        }
        match OpenOptions::new().create(true).write(true).truncate(true).open(&self.path) {
            Ok(f) => {
                self.file = f;
                self.size = 0;
            }
            Err(_) => return,
        }
        let (dir, base, max) = (self.dir.clone(), self.base.clone(), self.max_files);
        background(move || {
            shift_numbered(&dir, &base, max);
            let _ = gzip_file(&rolling, &numbered(&dir, &base, 1));
        });
    }

    pub fn sync(&mut self) {
        let _ = self.file.sync_data();
    }
}

fn numbered(dir: &Path, base: &str, i: u32) -> PathBuf {
    dir.join(format!("{base}-{i}.log.gz"))
}

/// Make room for a new `<base>-1.log.gz`: drop the oldest, shift the others up.
fn shift_numbered(dir: &Path, base: &str, max_files: u32) {
    let max = max_files.max(1);
    let _ = std::fs::remove_file(numbered(dir, base, max));
    for i in (1..max).rev() {
        let from = numbered(dir, base, i);
        if from.exists() {
            let _ = std::fs::rename(&from, numbered(dir, base, i + 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn gunzip(p: &Path) -> String {
        let mut s = String::new();
        flate2::read::GzDecoder::new(File::open(p).unwrap()).read_to_string(&mut s).unwrap();
        s
    }

    fn set_mtime(p: &Path, date: &str) {
        let t = chrono::NaiveDateTime::parse_from_str(&format!("{date} 12:00:00"), "%Y-%m-%d %H:%M:%S")
            .unwrap()
            .and_local_timezone(chrono::Local)
            .unwrap();
        let st = std::time::SystemTime::from(t);
        File::options().write(true).open(p).unwrap().set_modified(st).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// The four cases checked against the official server (docs/logging.md).
    #[test]
    fn vanilla_startup_rotation() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path();
        // A: archive date = mtime of latest.log
        std::fs::write(logs.join("latest.log"), "old content\n").unwrap();
        set_mtime(&logs.join("latest.log"), "2026-10-01");
        let (mut f, rotated) = DailyFile::open(logs, 0).unwrap();
        assert_eq!(rotated.unwrap().file_name().unwrap(), "2026-10-01-1.log.gz");
        assert_eq!(gunzip(&logs.join("2026-10-01-1.log.gz")), "old content\n");
        f.write(&chrono::Local::now(), b"new\n");
        assert_eq!(std::fs::read_to_string(logs.join("latest.log")).unwrap(), "new\n");
        drop(f);
        // C: gaps → highest + 1
        set_mtime(&logs.join("latest.log"), "2026-10-02");
        for i in [1, 3] {
            std::fs::write(archive_name(logs, NaiveDate::from_ymd_opt(2026, 10, 2).unwrap(), i), b"x").unwrap();
        }
        let (_f, r) = DailyFile::open(logs, 0).unwrap();
        assert_eq!(r.unwrap().file_name().unwrap(), "2026-10-02-4.log.gz");
        // D: empty latest.log is not archived
        let before = names(logs);
        drop(_f);
        let (_f, r) = DailyFile::open(logs, 0).unwrap();
        assert!(r.is_none());
        assert_eq!(names(logs), before);
    }

    #[test]
    fn vanilla_max_seven_per_day() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path();
        let day = NaiveDate::from_ymd_opt(2026, 11, 2).unwrap();
        for i in 1..=7 {
            let mut e = flate2::write::GzEncoder::new(File::create(archive_name(logs, day, i)).unwrap(), flate2::Compression::default());
            e.write_all(format!("fake {i}").as_bytes()).unwrap();
            e.finish().unwrap();
        }
        std::fs::write(logs.join("latest.log"), "previous run\n").unwrap();
        set_mtime(&logs.join("latest.log"), "2026-11-02");
        let (_f, r) = DailyFile::open(logs, 0).unwrap();
        assert_eq!(r.unwrap().file_name().unwrap(), "2026-11-02-7.log.gz");
        // exactly what the official server did: fake 1 gone, 2..7 → 1..6, new = 7
        for i in 1..=6 {
            assert_eq!(gunzip(&archive_name(logs, day, i)), format!("fake {}", i + 1));
        }
        assert_eq!(gunzip(&archive_name(logs, day, 7)), "previous run\n");
    }

    #[test]
    fn daily_rollover_and_pruning() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path();
        let (mut f, _) = DailyFile::open(logs, 2).unwrap();
        let yesterday = f.date.pred_opt().unwrap();
        f.date = yesterday;
        f.write(&chrono::Local::now(), b"before midnight\n");
        // still yesterday's file? no: the write above happened "today", so it rolled first
        wait_idle();
        assert!(!logs.join(format!("{}1.log.gz", date_prefix(yesterday))).exists(), "empty file is not archived");
        f.date = yesterday;
        f.write(&chrono::Local::now(), b"after midnight\n");
        wait_idle();
        assert_eq!(gunzip(&logs.join(format!("{}1.log.gz", date_prefix(yesterday)))), "before midnight\n");
        assert_eq!(std::fs::read_to_string(logs.join("latest.log")).unwrap(), "after midnight\n");
        // archive-max-files = 2 keeps the two newest
        for day in ["2020-01-01", "2020-01-02", "2020-01-03"] {
            std::fs::write(logs.join(format!("{day}-1.log.gz")), b"x").unwrap();
        }
        prune_archives(logs, 2);
        let left: Vec<_> = list_archives(logs).into_iter().map(|x| x.0).collect();
        assert_eq!(left.len(), 2);
        assert_eq!(left[1], yesterday);
    }

    #[test]
    fn size_rotation_keeps_n() {
        let d = tempfile::tempdir().unwrap();
        let logs = d.path();
        std::fs::write(logs.join("debug.log"), "previous run\n").unwrap();
        let mut f = SizeFile::open(logs, "debug", 1024, 3).unwrap();
        assert_eq!(gunzip(&logs.join("debug-1.log.gz")), "previous run\n", "rotated on startup");
        let line = [b'x'; 100];
        for i in 0..60u32 {
            let mut l = line.to_vec();
            l.extend_from_slice(format!(" {i}\n").as_bytes());
            f.write(&l);
        }
        wait_idle();
        let n = names(logs);
        assert_eq!(n, vec!["debug-1.log.gz", "debug-2.log.gz", "debug-3.log.gz", "debug.log"], "{n:?}");
        assert!(std::fs::metadata(logs.join("debug.log")).unwrap().len() <= 1024);
        // newest archive holds the lines just before the current file
        let cur = std::fs::read_to_string(logs.join("debug.log")).unwrap();
        let first_cur: u32 = cur.lines().next().unwrap().rsplit(' ').next().unwrap().parse().unwrap();
        let newest = gunzip(&logs.join("debug-1.log.gz"));
        let last_arch: u32 = newest.lines().last().unwrap().rsplit(' ').next().unwrap().parse().unwrap();
        assert_eq!(last_arch + 1, first_cur);
    }

    #[test]
    fn interrupted_compression_is_finished() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("2026-01-05-2.log.rolling"), "crashed mid-gzip\n").unwrap();
        let _ = DailyFile::open(d.path(), 0).unwrap();
        assert_eq!(gunzip(&d.path().join("2026-01-05-2.log.gz")), "crashed mid-gzip\n");
        assert!(!d.path().join("2026-01-05-2.log.rolling").exists());
    }
}
