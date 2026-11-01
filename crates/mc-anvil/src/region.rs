use crate::{MAX_NBT_BYTES, Result, decode_nbt, encode_nbt, invalid};
use flate2::{
    Compression as Flate,
    read::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum Compression {
    Gzip = 1,
    Zlib = 2,
    None = 3,
    Lz4 = 4,
}
fn bounded(mut r: impl Read) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    r.by_ref()
        .take(MAX_NBT_BYTES as u64 + 1)
        .read_to_end(&mut v)?;
    if v.len() > MAX_NBT_BYTES {
        return Err(invalid("chunk exceeds byte limit"));
    }
    Ok(v)
}
fn decompress(id: u8, bytes: &[u8]) -> Result<Vec<u8>> {
    match id {
        1 => bounded(GzDecoder::new(bytes)),
        2 => bounded(ZlibDecoder::new(bytes)),
        3 => bounded(bytes),
        4 => lz4_decode(bytes),
        127 => Err(invalid(
            "unimplemented: custom compression 127 (vanilla also rejects it)",
        )),
        _ => Err(invalid(format!("unknown compression {id}"))),
    }
}
fn compress(c: Compression, bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_NBT_BYTES {
        return Err(invalid("chunk exceeds byte limit"));
    }
    Ok(match c {
        Compression::None => bytes.to_vec(),
        Compression::Gzip => {
            let mut e = GzEncoder::new(Vec::new(), Flate::default());
            e.write_all(bytes)?;
            e.finish()?
        }
        Compression::Zlib => {
            let mut e = ZlibEncoder::new(Vec::new(), Flate::default());
            e.write_all(bytes)?;
            e.finish()?
        }
        Compression::Lz4 => {
            let mut out = Vec::new();
            for b in bytes.chunks(65536) {
                let packed = lz4_flex::block::compress(b);
                let (method, data) = if packed.len() < b.len() {
                    (0x26, packed.as_slice())
                } else {
                    (0x16, b)
                };
                out.extend_from_slice(b"LZ4Block");
                out.push(method);
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                out.extend_from_slice(
                    &(xxhash_rust::xxh32::xxh32(b, 0x9747b28c) & 0x0fffffff).to_le_bytes(),
                );
                out.extend_from_slice(data);
            }
            out.extend_from_slice(b"LZ4Block\x16");
            out.extend_from_slice(&[0; 12]);
            out
        }
    })
}
// vanilla: RegionFileVersion uses lz4-java block streams, not LZ4 frame format.
fn lz4_decode(mut bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        if bytes.len() < 21 || &bytes[..8] != b"LZ4Block" {
            return Err(invalid("invalid LZ4Block header"));
        }
        let token = bytes[8];
        let n = u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[13..17].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(bytes[17..21].try_into().unwrap());
        bytes = &bytes[21..];
        if n == 0 && size == 0 {
            if checksum != 0 || !bytes.is_empty() {
                return Err(invalid("invalid LZ4 terminator"));
            }
            return Ok(out);
        }
        if n == 0
            || size == 0
            || size > (1usize << ((token & 15) as usize + 10))
            || out.len().saturating_add(size) > MAX_NBT_BYTES
            || n > bytes.len()
        {
            return Err(invalid("invalid LZ4 lengths"));
        }
        let block = match token & 0xf0 {
            0x10 if n == size => bytes[..n].to_vec(),
            0x20 => lz4_flex::block::decompress(&bytes[..n], size)
                .map_err(|e| invalid(e.to_string()))?,
            _ => return Err(invalid("invalid LZ4 method")),
        };
        if block.len() != size
            || xxhash_rust::xxh32::xxh32(&block, 0x9747b28c) & 0x0fffffff != checksum
        {
            return Err(invalid("LZ4 checksum mismatch"));
        }
        out.extend(block);
        bytes = &bytes[n..];
    }
}
/// One region handle. All mutations require exclusive access; use RegionStorage across threads.
pub struct RegionFile {
    file: File,
    path: PathBuf,
    locations: [u32; 1024],
    used: Vec<bool>,
    pub sync: bool,
}
impl RegionFile {
    pub fn open(path: impl AsRef<Path>, sync: bool) -> Result<Self> {
        Self::open_mode(path.as_ref(), sync, true)
    }
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_mode(path.as_ref(), false, false)
    }
    fn open_mode(path: &Path, sync: bool, create: bool) -> Result<Self> {
        let path = path.to_owned();
        if create && let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let existed = path.exists();
        let mut file = OpenOptions::new()
            .read(true)
            .write(create)
            .create(create)
            .truncate(false)
            .open(&path)?;
        let mut len = file.metadata()?.len();
        if create && len == 0 && !existed {
            file.set_len(8192)?;
            len = 8192;
        }
        if !(8192..=(1u64 << 36)).contains(&len) {
            return Err(invalid("invalid region length"));
        }
        let mut header = [0; 8192];
        file.read_exact(&mut header)?;
        let mut used = vec![false; len.div_ceil(4096) as usize];
        used[0] = true;
        used[1] = true;
        let mut locations = [0; 1024];
        for (i, loc) in locations.iter_mut().enumerate() {
            *loc = u32::from_be_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
            if *loc == 0 {
                continue;
            }
            let start = (*loc >> 8) as usize;
            let count = (*loc & 255) as usize;
            if start < 2
                || count == 0
                || start + count > used.len()
                || used[start..start + count].iter().any(|v| *v)
            {
                return Err(invalid(format!(
                    "invalid/overlapping sector location at slot {i}"
                )));
            }
            used[start..start + count].fill(true);
        }
        Ok(Self {
            file,
            path,
            locations,
            used,
            sync,
        })
    }
    fn index(x: i32, z: i32) -> usize {
        ((x & 31) + (z & 31) * 32) as usize
    }
    fn external(&self, x: i32, z: i32) -> PathBuf {
        self.path.with_file_name(format!("c.{x}.{z}.mcc"))
    }
    pub fn occupied_slots(&self) -> Vec<usize> {
        self.locations
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| (v != 0).then_some(i))
            .collect()
    }
    pub fn read(&mut self, x: i32, z: i32) -> Result<Option<Vec<u8>>> {
        let loc = self.locations[Self::index(x, z)];
        if loc == 0 {
            return Ok(None);
        }
        self.file.seek(SeekFrom::Start((loc >> 8) as u64 * 4096))?;
        let mut h = [0; 5];
        self.file.read_exact(&mut h)?;
        let n = u32::from_be_bytes(h[..4].try_into().unwrap()) as usize;
        if n == 0 || n + 4 > (loc & 255) as usize * 4096 {
            return Err(invalid("invalid chunk record length"));
        }
        let bytes = if h[4] & 128 != 0 {
            if n != 1 {
                return Err(invalid("external record has inline payload"));
            }
            bounded(File::open(self.external(x, z))?)?
        } else {
            let mut v = vec![0; n - 1];
            self.file.read_exact(&mut v)?;
            v
        };
        Ok(Some(decompress(h[4] & 127, &bytes)?))
    }
    pub fn read_nbt(&mut self, x: i32, z: i32) -> Result<Option<mc_nbt::Compound>> {
        self.read(x, z)?.map(|b| decode_nbt(&b)).transpose()
    }
    pub fn write_nbt(
        &mut self,
        x: i32,
        z: i32,
        c: &mc_nbt::Compound,
        compression: Compression,
    ) -> Result<()> {
        self.write(x, z, &encode_nbt(c), compression)
    }
    pub fn write(&mut self, x: i32, z: i32, bytes: &[u8], compression: Compression) -> Result<()> {
        let payload = compress(compression, bytes)?;
        let sectors = (payload.len() + 5).div_ceil(4096);
        let external = sectors >= 256;
        let count = if external { 1 } else { sectors };
        // Copy-on-write: do not overwrite sectors reachable through the old header.
        let start = (2..self.used.len())
            .find(|&i| i + count <= self.used.len() && self.used[i..i + count].iter().all(|v| !v))
            .unwrap_or(self.used.len());
        if start + count > 0x1000000 {
            return Err(invalid("region sector offset overflow"));
        }
        if self.used.len() < start + count {
            self.used.resize(start + count, false);
        }
        if external {
            crate::files::atomic_write(&self.external(x, z), &payload, self.sync, false)?;
        }
        let mut record = vec![0; count * 4096];
        let n = if external { 1 } else { payload.len() + 1 };
        record[..4].copy_from_slice(&(n as u32).to_be_bytes());
        record[4] = compression as u8 | if external { 128 } else { 0 };
        if !external {
            record[5..5 + payload.len()].copy_from_slice(&payload);
        }
        self.file.seek(SeekFrom::Start(start as u64 * 4096))?;
        self.file.write_all(&record)?;
        if self.sync {
            self.file.sync_data()?;
        }
        let index = Self::index(x, z);
        let old = self.locations[index];
        let loc = ((start as u32) << 8) | count as u32;
        self.file.seek(SeekFrom::Start(index as u64 * 4))?;
        self.file.write_all(&loc.to_be_bytes())?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        self.file.seek(SeekFrom::Start(4096 + index as u64 * 4))?;
        self.file.write_all(&timestamp.to_be_bytes())?;
        if self.sync {
            self.file.sync_all()?;
        }
        self.locations[index] = loc;
        self.used[start..start + count].fill(true);
        if old != 0 {
            let s = (old >> 8) as usize;
            self.used[s..s + (old & 255) as usize].fill(false);
        }
        if !external && old != 0 {
            match std::fs::remove_file(self.external(x, z)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}
struct Cache {
    files: BTreeMap<(i32, i32), (u64, RegionFile)>,
    clock: u64,
}
/// Serialized blocking I/O with a per-storage 256-handle LRU. Call on a dedicated I/O thread.
pub struct RegionStorage {
    directory: PathBuf,
    sync: bool,
    cache: Mutex<Cache>,
}
impl RegionStorage {
    pub fn new(directory: impl Into<PathBuf>, sync: bool) -> Self {
        Self {
            directory: directory.into(),
            sync,
            cache: Mutex::new(Cache {
                files: BTreeMap::new(),
                clock: 0,
            }),
        }
    }
    fn with<T>(&self, x: i32, z: i32, f: impl FnOnce(&mut RegionFile) -> Result<T>) -> Result<T> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| invalid("region cache mutex poisoned"))?;
        let key = (x >> 5, z >> 5);
        cache.clock = cache.clock.wrapping_add(1);
        let clock = cache.clock;
        if !cache.files.contains_key(&key) {
            if cache.files.len() >= 256
                && let Some(old) = cache.files.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k)
            {
                cache.files.remove(&old);
            }
            let file = RegionFile::open(
                self.directory.join(format!("r.{}.{}.mca", key.0, key.1)),
                self.sync,
            )?;
            cache.files.insert(key, (clock, file));
        }
        let entry = cache
            .files
            .get_mut(&key)
            .ok_or_else(|| invalid("missing cache entry"))?;
        entry.0 = clock;
        f(&mut entry.1)
    }
    pub fn read(&self, x: i32, z: i32) -> Result<Option<mc_nbt::Compound>> {
        let p = self.directory.join(format!("r.{}.{}.mca", x >> 5, z >> 5));
        if !p.exists() {
            return Ok(None);
        }
        self.with(x, z, |r| r.read_nbt(x, z))
    }
    pub fn write(&self, x: i32, z: i32, c: &mc_nbt::Compound) -> Result<()> {
        self.with(x, z, |r| r.write_nbt(x, z, c, Compression::Zlib))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codecs() {
        let bytes: Vec<_> = (0..100000).map(|i| (i % 251) as u8).collect();
        for c in [
            Compression::Gzip,
            Compression::Zlib,
            Compression::None,
            Compression::Lz4,
        ] {
            assert_eq!(
                decompress(c as u8, &compress(c, &bytes).unwrap()).unwrap(),
                bytes
            );
        }
        assert!(decompress(127, b"").is_err());
    }
    #[test]
    fn regions() {
        let dir = std::env::temp_dir().join(format!("mcrs-region-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("r.-1.0.mca");
        {
            let mut r = RegionFile::open(&p, true).unwrap();
            for c in [
                Compression::Gzip,
                Compression::Zlib,
                Compression::None,
                Compression::Lz4,
            ] {
                r.write(-1, 3, b"hello", c).unwrap();
                assert_eq!(r.read(-1, 3).unwrap().unwrap(), b"hello");
            }
            let large = vec![42; 1045000];
            r.write(-1, 3, &large, Compression::None).unwrap();
            assert!(dir.join("c.-1.3.mcc").exists());
            assert_eq!(r.read(-1, 3).unwrap().unwrap(), large);
            r.write(-1, 3, b"back", Compression::Zlib).unwrap();
        }
        assert_eq!(
            RegionFile::open(&p, false)
                .unwrap()
                .read(-1, 3)
                .unwrap()
                .unwrap(),
            b"back"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
