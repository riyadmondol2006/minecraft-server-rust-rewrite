//! The panel's own log: stderr + `<data-dir>/logs/panel.log`, rotated by size to
//! `panel-1.log.gz` … `panel-5.log.gz` (10 MiB each). docs/logging.md.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;

pub const MAX_BYTES: u64 = 10 << 20;
pub const MAX_FILES: u32 = 5;
pub const COMMIT: &str = env!("MCRS_PANEL_COMMIT");

struct Rotating {
    dir: PathBuf,
    file: Option<File>,
    size: u64,
}

impl Rotating {
    fn rotate(&mut self) {
        self.file = None;
        let n = |i: u32| self.dir.join(format!("panel-{i}.log.gz"));
        let _ = std::fs::remove_file(n(MAX_FILES));
        for i in (1..MAX_FILES).rev() {
            let _ = std::fs::rename(n(i), n(i + 1));
        }
        let cur = self.dir.join("panel.log");
        let rolled = self.dir.join("panel.log.rolling");
        if std::fs::rename(&cur, &rolled).is_ok() {
            let dst = n(1);
            // small file (10 MiB): compress inline on a helper thread
            std::thread::spawn(move || {
                if gzip(&rolled, &dst).is_ok() {
                    let _ = std::fs::remove_file(&rolled);
                }
            });
        }
        self.file = OpenOptions::new().create(true).append(true).open(&cur).ok();
        self.size = 0;
    }
}

fn gzip(src: &Path, dst: &Path) -> io::Result<()> {
    let mut i = File::open(src)?;
    let mut e = flate2::write::GzEncoder::new(File::create(dst)?, flate2::Compression::default());
    io::copy(&mut i, &mut e)?;
    e.finish()?;
    Ok(())
}

#[derive(Clone)]
pub struct PanelLogWriter {
    inner: Arc<Mutex<Rotating>>,
}

impl PanelLogWriter {
    pub fn open(dir: &Path) -> io::Result<PanelLogWriter> {
        std::fs::create_dir_all(dir)?;
        let p = dir.join("panel.log");
        let f = OpenOptions::new().create(true).append(true).open(&p)?;
        let size = f.metadata()?.len();
        Ok(PanelLogWriter { inner: Arc::new(Mutex::new(Rotating { dir: dir.to_path_buf(), file: Some(f), size })) })
    }
}

pub struct Guard<'a>(parking_lot::MutexGuard<'a, Rotating>);

impl Write for Guard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.size > 0 && self.0.size + buf.len() as u64 > MAX_BYTES {
            self.0.rotate();
        }
        if let Some(f) = self.0.file.as_mut() {
            f.write_all(buf)?;
        }
        self.0.size += buf.len() as u64;
        // mirror to stderr (the terminal / journal)
        let _ = io::stderr().write_all(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for PanelLogWriter {
    type Writer = Guard<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        Guard(self.inner.lock())
    }
}

/// Install the panel's subscriber. With a data dir, also log to `<data-dir>/logs/panel.log`.
pub fn init(data_dir: Option<&Path>) -> Option<PathBuf> {
    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mcrs_panel=info,mc_panel=info,warn".into())
    };
    if let Some(d) = data_dir {
        let dir = d.join("logs");
        match PanelLogWriter::open(&dir) {
            Ok(w) => {
                let _ = tracing_subscriber::fmt()
                    .with_env_filter(filter())
                    .with_ansi(false)
                    .with_thread_names(true)
                    .with_writer(w)
                    .try_init();
                tracing::info!("mcrs-panel {} (commit {COMMIT}) logging to {}", env!("CARGO_PKG_VERSION"), dir.join("panel.log").display());
                return Some(dir.join("panel.log"));
            }
            Err(e) => eprintln!("mcrs-panel: WARNING: cannot open {}: {e}; logging to stderr only", dir.join("panel.log").display()),
        }
    }
    let _ = tracing_subscriber::fmt().with_env_filter(filter()).try_init();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_by_size() {
        let d = tempfile::tempdir().unwrap();
        let w = PanelLogWriter::open(d.path()).unwrap();
        {
            let mut r = w.inner.lock();
            r.size = MAX_BYTES - 5;
        }
        use tracing_subscriber::fmt::MakeWriter;
        w.make_writer().write_all(b"0123456789\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(d.path().join("panel-1.log.gz").exists());
        assert_eq!(std::fs::read_to_string(d.path().join("panel.log")).unwrap(), "0123456789\n");
    }
}
