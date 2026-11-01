use crate::{Error, Limits, Result, VersionStatus, atomic_write, check_version, decode_nbt_with, encode_nbt, invalid, version_status};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use mc_nbt::{Compound, List, Tag};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
/// Read a gzip NBT file (level.dat, player data, saved data) with the default [`Limits`].
pub fn read_gzip_nbt(path: impl AsRef<Path>) -> Result<Compound> {
    read_gzip_nbt_with(path, &Limits::default())
}
/// vanilla: `NbtIo.readCompressed` (trailing bytes after the root are ignored like vanilla).
pub fn read_gzip_nbt_with(path: impl AsRef<Path>, limits: &Limits) -> Result<Compound> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    GzDecoder::new(file).take((limits.max_bytes as u64).saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > limits.max_bytes {
        return Err(Error::TooLarge(format!("gzip NBT exceeds {} bytes", limits.max_bytes)));
    }
    decode_nbt_with(&bytes, limits, true)
}
pub fn write_gzip_nbt(path: impl AsRef<Path>, c: &Compound, sync: bool, backup: bool) -> Result<()> {
    let b = encode_nbt(c);
    if b.len() > crate::MAX_NBT_BYTES {
        return Err(Error::TooLarge("NBT exceeds limit".into()));
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&b)?;
    atomic_write(path.as_ref(), &encoder.finish()?, sync, backup)
}

/// `FileNameDateFormatter` (`yyyy-MM-dd_HH-mm-ss`, local time) for `_corrupted_` backups.
pub(crate) fn file_name_date() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    #[cfg(unix)]
    {
        let t: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return format!(
                "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
                tm.tm_year + 1900,
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min,
                tm.tm_sec
            );
        }
    }
    // UTC fallback (civil-from-days)
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}_{:02}-{:02}-{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The entire root is retained, including fields introduced by new 26.3 storage codecs.
#[derive(Clone, Debug)]
pub struct LevelData {
    pub root: Compound,
}
/// Which file [`LevelData::load`] used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LevelSource {
    Primary,
    /// `level.dat` was missing or unreadable; `level.dat_old` was used and copied back to
    /// `level.dat`. A damaged `level.dat` was moved to `corrupted` first.
    Backup {
        primary_error: String,
        corrupted: Option<PathBuf>,
    },
}
#[derive(Clone, Debug)]
pub struct LevelLoad {
    pub level: LevelData,
    /// DataVersion of `Data` (older/newer worlds are returned untouched, never rewritten here).
    pub version: VersionStatus,
    pub source: LevelSource,
}
impl LevelData {
    /// Strict, read-only: `level.dat` only, DataVersion must be 5023. See [`LevelData::load`].
    pub fn read(world: impl AsRef<Path>) -> Result<Self> {
        let root = read_gzip_nbt(world.as_ref().join("level.dat"))?;
        let out = Self { root };
        check_version(out.data()?)?;
        Ok(out)
    }
    /// vanilla: `LevelStorageAccess.getUnfixedDataTagWithFallback` + `restoreLevelDataFromOld`:
    /// read `level.dat`; if it is missing or unreadable, read `level.dat_old`, move the damaged
    /// file to `level.dat_corrupted_<date>` and restore `level.dat` from the backup (the backup is
    /// copied, not moved). Any DataVersion is accepted and reported in [`LevelLoad::version`].
    /// Mutates the world folder on fallback: hold the session lock.
    pub fn load(world: impl AsRef<Path>) -> Result<LevelLoad> {
        let world = world.as_ref();
        let primary = world.join("level.dat");
        let parse = |p: &Path| -> Result<LevelData> {
            let l = LevelData { root: read_gzip_nbt_with(p, &Limits { max_bytes: 100 * 1024 * 1024, ..Limits::default() })? };
            l.data()?;
            Ok(l)
        };
        let (level, source) = match parse(&primary) {
            Ok(l) => (l, LevelSource::Primary),
            Err(e) => {
                let old = world.join("level.dat_old");
                let level = parse(&old).map_err(|e2| match (&e, &e2) {
                    (Error::Io(a), Error::Io(b))
                        if a.kind() == std::io::ErrorKind::NotFound && b.kind() == std::io::ErrorKind::NotFound =>
                    {
                        e2
                    }
                    _ => invalid(format!("level.dat: {e}; level.dat_old: {e2}")),
                })?;
                let mut corrupted = None;
                if primary.exists() {
                    let c = world.join(format!("level.dat_corrupted_{}", file_name_date()));
                    std::fs::rename(&primary, &c)?;
                    corrupted = Some(c);
                }
                atomic_write(&primary, &std::fs::read(&old)?, true, false)?;
                (level, LevelSource::Backup { primary_error: e.to_string(), corrupted })
            }
        };
        let version = version_status(level.data()?);
        Ok(LevelLoad { level, version, source })
    }
    pub fn data(&self) -> Result<&Compound> {
        match self.root.get("Data") {
            Some(Tag::Compound(c)) => Ok(c),
            _ => Err(invalid("level.dat has no Data compound")),
        }
    }
    pub fn data_mut(&mut self) -> Result<&mut Compound> {
        match self.root.get_mut("Data") {
            Some(Tag::Compound(c)) => Ok(c),
            _ => Err(invalid("level.dat has no Data compound")),
        }
    }
    /// Write `level.dat` (backup copy to `level.dat_old` first). Only 5023 data is written.
    pub fn write(&self, world: impl AsRef<Path>, sync: bool) -> Result<()> {
        check_version(self.data()?)?;
        write_gzip_nbt(world.as_ref().join("level.dat"), &self.root, sync, true)
    }
    pub fn enabled_packs(&self) -> Result<Vec<String>> {
        self.packs("Enabled")
    }
    pub fn disabled_packs(&self) -> Result<Vec<String>> {
        self.packs("Disabled")
    }
    fn packs(&self, key: &str) -> Result<Vec<String>> {
        match self.data()?.get("DataPacks") {
            Some(Tag::Compound(c)) => match c.get(key) {
                Some(Tag::List(List::String(v))) => Ok(v.clone()),
                Some(Tag::List(List::Empty)) => Ok(vec![]),
                _ => Err(invalid(format!("missing DataPacks.{key}"))),
            },
            _ => Err(invalid("missing DataPacks")),
        }
    }
}
/// An advisory OS lock; dropping releases it. Never delete session.lock while held.
pub struct SessionLock {
    file: File,
    path: PathBuf,
    removed_temps: Vec<PathBuf>,
}
impl SessionLock {
    /// Lock the world (interoperates with vanilla's `FileChannel.tryLock`), then delete temporary
    /// files that crashed mcrs processes left in the world (see [`crate::remove_stale_temp_files`]).
    pub fn acquire(world: impl AsRef<Path>) -> Result<Self> {
        std::fs::create_dir_all(world.as_ref())?;
        let path = world.as_ref().join("session.lock");
        let mut file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)?;
        fs2::FileExt::try_lock_exclusive(&file)?;
        java_lock(&file)?;
        file.set_len(0)?;
        file.write_all("☃".as_bytes())?;
        file.sync_all()?;
        // best effort: a leftover temp never blocks a save (names are unique), it only wastes space
        let removed_temps = crate::remove_stale_temp_files(world.as_ref(), 8).unwrap_or_default();
        Ok(Self { file, path, removed_temps })
    }
    /// vanilla: `LevelStorageAccess.checkLock`. Fails when `session.lock` was deleted or
    /// replaced since it was locked (the lock no longer protects the world).
    pub fn check(&self) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = self.file.metadata()?;
            match std::fs::metadata(&self.path) {
                Ok(m) if m.ino() == held.ino() && m.dev() == held.dev() => Ok(()),
                Ok(_) => Err(invalid(format!("{} was replaced; the world is no longer locked", self.path.display()))),
                Err(e) => Err(invalid(format!("{}: {e}; the world is no longer locked", self.path.display()))),
            }
        }
        #[cfg(not(unix))]
        {
            std::fs::metadata(&self.path).map(|_| ()).map_err(Into::into)
        }
    }
    /// Stale temporary files deleted when the lock was taken.
    pub fn removed_temp_files(&self) -> &[PathBuf] {
        &self.removed_temps
    }
}
impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}
/// Vanilla EntityStorage chunk wrapper; POI chunks instead retain their Sections compound raw.
pub fn entity_chunk(x: i32, z: i32, entities: Vec<Compound>) -> Compound {
    let mut c = Compound::new();
    c.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
    c.insert("Position".into(), Tag::IntArray(vec![x, z]));
    c.insert("Entities".into(), Tag::List(List::Compound(entities)));
    c
}

#[cfg(unix)]
fn java_lock(file: &File) -> Result<()> {
    use std::os::fd::AsRawFd;
    // Java FileChannel.tryLock uses POSIX record locks; flock alone does not interoperate.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    #[cfg(target_os = "linux")]
    let command = libc::F_OFD_SETLK;
    #[cfg(not(target_os = "linux"))]
    let command = libc::F_SETLK;
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &lock) } == -1 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(not(unix))]
fn java_lock(_file: &File) -> Result<()> {
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn level(time: i64) -> LevelData {
        let mut data = Compound::new();
        data.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
        data.insert("Time".into(), Tag::Long(time));
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        LevelData { root }
    }
    #[test]
    fn level_backup_and_lock() {
        let path = std::env::temp_dir().join(format!("mcrs-level-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let lock = SessionLock::acquire(&path).unwrap();
        assert!(SessionLock::acquire(&path).is_err());
        lock.check().unwrap();
        let mut level = level(1);
        level.write(&path, true).unwrap();
        let old = level.root.clone();
        level.data_mut().unwrap().insert("Time".into(), Tag::Long(42));
        level.write(&path, true).unwrap();
        assert_eq!(read_gzip_nbt(path.join("level.dat_old")).unwrap(), old);
        assert_eq!(LevelData::read(&path).unwrap().root, level.root);
        std::fs::remove_file(path.join("session.lock")).unwrap();
        assert!(lock.check().is_err(), "deleted lock file is detected");
        drop(lock);
        std::fs::remove_dir_all(path).unwrap();
    }
    /// Review m5: corrupt or missing level.dat falls back to level.dat_old like vanilla.
    #[test]
    fn level_dat_old_fallback() {
        let path = std::env::temp_dir().join(format!("mcrs-level-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        level(1).write(&path, true).unwrap();
        level(2).write(&path, true).unwrap();
        std::fs::write(path.join("level.dat"), b"\x1f\x8b garbage").unwrap();
        assert!(LevelData::read(&path).is_err(), "strict read stays strict");
        let l = LevelData::load(&path).unwrap();
        assert_eq!(l.level.root, level(1).root);
        assert_eq!(l.version, VersionStatus::Current);
        let LevelSource::Backup { corrupted: Some(c), .. } = &l.source else { panic!("{:?}", l.source) };
        assert_eq!(std::fs::read(c).unwrap(), b"\x1f\x8b garbage");
        assert!(c.file_name().unwrap().to_string_lossy().starts_with("level.dat_corrupted_"));
        assert_eq!(LevelData::read(&path).unwrap().root, level(1).root, "level.dat restored");
        std::fs::remove_file(path.join("level.dat")).unwrap();
        let l = LevelData::load(&path).unwrap();
        assert!(matches!(l.source, LevelSource::Backup { corrupted: None, .. }));
        assert!(path.join("level.dat").exists());
        std::fs::remove_dir_all(path).unwrap();
    }
}
