use crate::{MAX_NBT_BYTES, Result, check_version, decode_nbt, encode_nbt, invalid};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use mc_nbt::{Compound, List, Tag};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
/// Replace only after the temporary file is fully written. Caller serializes writes to a path.
pub fn atomic_write(path: &Path, bytes: &[u8], sync: bool, backup: bool) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let temp = path.with_file_name(format!(
        "{}.mcrs-tmp",
        path.file_name()
            .ok_or_else(|| invalid("missing file name"))?
            .to_string_lossy()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        if sync {
            file.sync_all()?;
        }
        drop(file);
        if backup && path.exists() {
            let old = path.with_file_name(format!(
                "{}_old",
                path.file_name().unwrap().to_string_lossy()
            ));
            std::fs::copy(path, &old)?;
            if sync {
                File::open(old)?.sync_all()?;
            }
        }
        std::fs::rename(&temp, path)?;
        if sync && let Some(p) = path.parent() {
            File::open(p)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
pub fn read_gzip_nbt(path: impl AsRef<Path>) -> Result<Compound> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    GzDecoder::new(file)
        .take(MAX_NBT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_NBT_BYTES {
        return Err(invalid("gzip NBT exceeds limit"));
    }
    decode_nbt(&bytes)
}
pub fn write_gzip_nbt(
    path: impl AsRef<Path>,
    c: &Compound,
    sync: bool,
    backup: bool,
) -> Result<()> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    let b = encode_nbt(c);
    if b.len() > MAX_NBT_BYTES {
        return Err(invalid("NBT exceeds limit"));
    }
    encoder.write_all(&b)?;
    atomic_write(path.as_ref(), &encoder.finish()?, sync, backup)
}
/// The entire root is retained, including fields introduced by new 26.3 storage codecs.
#[derive(Clone, Debug)]
pub struct LevelData {
    pub root: Compound,
}
impl LevelData {
    pub fn read(world: impl AsRef<Path>) -> Result<Self> {
        let root = read_gzip_nbt(world.as_ref().join("level.dat"))?;
        let out = Self { root };
        check_version(out.data()?)?;
        Ok(out)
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
                _ => Err(invalid(format!("missing DataPacks.{key}"))),
            },
            _ => Err(invalid("missing DataPacks")),
        }
    }
}
/// An advisory OS lock; dropping releases it. Never delete session.lock while held.
pub struct SessionLock {
    file: File,
}
impl SessionLock {
    pub fn acquire(world: impl AsRef<Path>) -> Result<Self> {
        std::fs::create_dir_all(world.as_ref())?;
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(world.as_ref().join("session.lock"))?;
        fs2::FileExt::try_lock_exclusive(&file)?;
        java_lock(&file)?;
        file.set_len(0)?;
        file.write_all("☃".as_bytes())?;
        file.sync_all()?;
        Ok(Self { file })
    }
}
impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.file);
    }
}
#[derive(Clone, Debug)]
pub struct PlayerData {
    pub raw: Compound,
}
fn uuid_path(world: &Path, uuid: &str) -> Result<PathBuf> {
    if uuid.len() != 36
        || !uuid.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(invalid("invalid player UUID"));
    }
    Ok(world.join("playerdata").join(format!("{uuid}.dat")))
}
impl PlayerData {
    pub fn read(world: &Path, uuid: &str) -> Result<Self> {
        let raw = read_gzip_nbt(uuid_path(world, uuid)?)?;
        check_version(&raw)?;
        Ok(Self { raw })
    }
    pub fn write(&self, world: &Path, uuid: &str, sync: bool) -> Result<()> {
        check_version(&self.raw)?;
        write_gzip_nbt(uuid_path(world, uuid)?, &self.raw, sync, true)
    }
    pub fn position(&self) -> Option<[f64; 3]> {
        match self.raw.get("Pos")? {
            Tag::List(List::Double(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
            _ => None,
        }
    }
    pub fn dimension(&self) -> Option<&str> {
        match self.raw.get("Dimension")? {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn game_mode(&self) -> Option<i32> {
        match self.raw.get("playerGameType")? {
            Tag::Int(v) => Some(*v),
            _ => None,
        }
    }
    pub fn inventory(&self) -> Option<&[Compound]> {
        match self.raw.get("Inventory")? {
            Tag::List(List::Compound(v)) => Some(v),
            _ => None,
        }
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
    #[test]
    fn level_backup_and_lock() {
        let path = std::env::temp_dir().join(format!("mcrs-level-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let lock = SessionLock::acquire(&path).unwrap();
        assert!(SessionLock::acquire(&path).is_err());
        let mut data = Compound::new();
        data.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        let mut level = LevelData { root };
        level.write(&path, true).unwrap();
        let old = level.root.clone();
        level
            .data_mut()
            .unwrap()
            .insert("Time".into(), Tag::Long(42));
        level.write(&path, true).unwrap();
        assert_eq!(read_gzip_nbt(path.join("level.dat_old")).unwrap(), old);
        assert_eq!(LevelData::read(&path).unwrap().root, level.root);
        drop(lock);
        std::fs::remove_dir_all(path).unwrap();
    }
}
