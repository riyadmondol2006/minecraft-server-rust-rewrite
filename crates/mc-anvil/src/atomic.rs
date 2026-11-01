//! Crash-safe file replacement with unique temporary names.
//!
//! vanilla: `Files.createTempFile(dir, prefix, suffix)` + `Util.safeReplaceFile`. Temporary files
//! live in the target's directory (so the final rename is atomic) and are named
//! `<file>.<pid>-<counter>-<nanos>.mcrs-tmp`, so a file left behind by a crash never collides
//! with a later save. [`remove_stale_temp_files`] deletes leftovers of dead processes.
use crate::{Result, invalid};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

/// Suffix of every temporary file this crate creates.
pub const TEMP_SUFFIX: &str = ".mcrs-tmp";
static COUNTER: AtomicU64 = AtomicU64::new(0);

fn file_name(path: &Path) -> Result<String> {
    Ok(path.file_name().ok_or_else(|| invalid("missing file name"))?.to_string_lossy().into_owned())
}

/// Create a new, unique temporary file next to `path`.
pub(crate) fn create_temp(path: &Path) -> Result<(File, PathBuf)> {
    let name = file_name(path)?;
    let mut last = None;
    for _ in 0..32 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as u64 ^ d.as_secs().rotate_left(29))
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!("{name}.{}-{n}-{nanos:x}{TEMP_SUFFIX}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(f) => return Ok((f, temp)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e.into()),
        }
    }
    Err(last.map(Into::into).unwrap_or_else(|| invalid("could not create a temporary file")))
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    if let Some(p) = path.parent() {
        let p = if p.as_os_str().is_empty() { Path::new(".") } else { p };
        File::open(p)?.sync_all()?;
    }
    Ok(())
}

/// Replace `path` only after a uniquely named temporary file is fully written. With `backup`, the
/// previous file is first copied to `<name>_old` (also via a temporary file), so `path` itself
/// always exists. Caller serializes writes to the same path.
pub fn atomic_write(path: &Path, bytes: &[u8], sync: bool, backup: bool) -> Result<()> {
    if let Some(p) = path.parent()
        && !p.as_os_str().is_empty()
    {
        std::fs::create_dir_all(p)?;
    }
    let (mut file, temp) = create_temp(path)?;
    let mut backup_temp = None;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        if sync {
            file.sync_all()?;
        }
        drop(file);
        if backup && path.is_file() {
            let old = path.with_file_name(format!("{}_old", file_name(path)?));
            let (f, t) = create_temp(&old)?;
            drop(f);
            backup_temp = Some(t.clone());
            std::fs::copy(path, &t)?;
            if sync {
                File::open(&t)?.sync_all()?;
            }
            std::fs::rename(&t, &old)?;
            backup_temp = None;
        }
        std::fs::rename(&temp, path)?;
        if sync {
            sync_dir(path)?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        if let Some(t) = backup_temp {
            let _ = std::fs::remove_file(t);
        }
    }
    result
}

/// The pid embedded in a temp file name, `Some(None)` for a legacy fixed-name temp
/// (`<file>.mcrs-tmp`, written by older mcrs builds), `None` if `name` is not an mcrs temp.
fn temp_owner(name: &str) -> Option<Option<u32>> {
    let stem = name.strip_suffix(TEMP_SUFFIX)?;
    let tag = stem.rsplit_once('.').map(|(_, t)| t).unwrap_or("");
    let mut parts = tag.split('-');
    let pid = parts.next().and_then(|p| p.parse::<u32>().ok());
    let unique = parts.next().is_some_and(|c| c.parse::<u64>().is_ok())
        && parts.next().is_some_and(|n| u64::from_str_radix(n, 16).is_ok())
        && parts.next().is_none();
    Some(if unique { pid } else { None })
}

fn process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
        // kill(pid, 0): 0 = exists, EPERM = exists but not ours, ESRCH = gone.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Delete temporary files left by crashed mcrs processes under `dir` (recursively, at most
/// `max_depth` levels, symlinks not followed). Files of live processes are kept. Call while
/// holding the world's `session.lock`. Returns the removed paths.
pub fn remove_stale_temp_files(dir: &Path, max_depth: usize) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<()> {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                if depth > 0 {
                    walk(&p, depth - 1, out)?;
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let stale = match temp_owner(&name) {
                None => false,
                Some(None) => true,
                Some(Some(pid)) => !process_alive(pid),
            };
            if stale {
                match std::fs::remove_file(&p) {
                    Ok(()) => out.push(p),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, max_depth, &mut out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-atomic-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn owner_parsing() {
        assert_eq!(temp_owner("level.dat.123-4-ab12.mcrs-tmp"), Some(Some(123)));
        assert_eq!(temp_owner("level.dat.mcrs-tmp"), Some(None));
        assert_eq!(temp_owner("c.1.1.mcc.mcrs-tmp"), Some(None));
        assert_eq!(temp_owner("level.dat"), None);
        assert_eq!(temp_owner("r.0.0.mca"), None);
    }
    /// Review C2: a temp file left by a crash must not block later saves.
    #[test]
    fn stale_temps_never_block_and_are_cleaned() {
        let d = tmp("stale");
        let p = d.join("level.dat");
        atomic_write(&p, b"one", true, true).unwrap();
        // the fixed name older builds used, and a unique name of a dead process
        std::fs::write(d.join("level.dat.mcrs-tmp"), b"partial").unwrap();
        let dead = d.join(format!("level.dat.{}-0-0{TEMP_SUFFIX}", u32::MAX - 7));
        std::fs::write(&dead, b"partial").unwrap();
        for i in 0..3u8 {
            atomic_write(&p, &[i], true, true).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), [i]);
        }
        assert_eq!(std::fs::read(d.join("level.dat_old")).unwrap(), [1]);
        let mine = d.join(format!("level.dat.{}-9-9{TEMP_SUFFIX}", std::process::id()));
        std::fs::write(&mine, b"in flight").unwrap();
        let mut removed = remove_stale_temp_files(&d, 4).unwrap();
        removed.sort();
        let mut want = vec![d.join("level.dat.mcrs-tmp"), dead];
        want.sort();
        assert_eq!(removed, want);
        assert!(mine.exists(), "temp files of live processes are kept");
        std::fs::remove_dir_all(d).unwrap();
    }
}
