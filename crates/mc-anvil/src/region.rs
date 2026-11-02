use crate::{Error, Limits, Result, VersionStatus, decode_nbt_with, encode_nbt, invalid, version_status};
use flate2::{
    Compression as Flate,
    read::{GzDecoder, ZlibDecoder},
    write::{GzEncoder, ZlibEncoder},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Compression {
    Gzip = 1,
    Zlib = 2,
    None = 3,
    Lz4 = 4,
}
impl Compression {
    /// `region-file-compression` server property (`RegionFileVersion.getCompressionFormat`).
    pub fn from_property(name: &str) -> Option<Self> {
        match name {
            "deflate" => Some(Compression::Zlib),
            "lz4" => Some(Compression::Lz4),
            "none" => Some(Compression::None),
            _ => None,
        }
    }
}
fn bounded(r: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    r.take((limit as u64).saturating_add(1)).read_to_end(&mut v)?;
    if v.len() > limit {
        return Err(Error::TooLarge(format!("chunk exceeds {limit} decompressed bytes")));
    }
    Ok(v)
}
fn decompress(id: u8, bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    match id {
        1 => bounded(GzDecoder::new(bytes), limit),
        2 => bounded(ZlibDecoder::new(bytes), limit),
        3 => bounded(bytes, limit),
        4 => lz4_decode(bytes, limit),
        127 => Err(invalid("unimplemented: custom compression 127 (vanilla also rejects it)")),
        _ => Err(invalid(format!("unknown compression {id}"))),
    }
}
/// Compress an NBT-encoded record body as [`RegionFile::write`] does (`level`: deflate level for
/// gzip/zlib, `None` = 6). For [`RegionFile::write_batch`] / [`RegionStorage::write_batch`].
pub fn compress_record(c: Compression, level: Option<u32>, bytes: &[u8]) -> Result<Vec<u8>> {
    compress(c, level, bytes)
}
fn compress(c: Compression, level: Option<u32>, bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > crate::MAX_NBT_BYTES {
        return Err(Error::TooLarge("chunk exceeds byte limit".into()));
    }
    let level = level.map(|l| Flate::new(l.min(9))).unwrap_or_default();
    Ok(match c {
        Compression::None => bytes.to_vec(),
        Compression::Gzip => {
            let mut e = GzEncoder::new(Vec::new(), level);
            e.write_all(bytes)?;
            e.finish()?
        }
        Compression::Zlib => {
            let mut e = ZlibEncoder::new(Vec::new(), level);
            e.write_all(bytes)?;
            e.finish()?
        }
        Compression::Lz4 => {
            let mut out = Vec::new();
            for b in bytes.chunks(65536) {
                let packed = lz4_flex::block::compress(b);
                let (method, data) = if packed.len() < b.len() { (0x26, packed.as_slice()) } else { (0x16, b) };
                out.extend_from_slice(b"LZ4Block");
                out.push(method);
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                out.extend_from_slice(&(xxhash_rust::xxh32::xxh32(b, 0x9747b28c) & 0x0fffffff).to_le_bytes());
                out.extend_from_slice(data);
            }
            out.extend_from_slice(b"LZ4Block\x16");
            out.extend_from_slice(&[0; 12]);
            out
        }
    })
}
// vanilla: RegionFileVersion uses lz4-java block streams, not LZ4 frame format. The NBT reader
// stops at the end of the root tag, so a missing terminator or bytes after it are tolerated.
fn lz4_decode(mut bytes: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        if bytes.is_empty() && !out.is_empty() {
            return Ok(out);
        }
        if bytes.len() < 21 || &bytes[..8] != b"LZ4Block" {
            if !out.is_empty() {
                return Ok(out);
            }
            return Err(invalid("invalid LZ4Block header"));
        }
        let token = bytes[8];
        let n = u32::from_le_bytes(bytes[9..13].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(bytes[13..17].try_into().unwrap()) as usize;
        let checksum = u32::from_le_bytes(bytes[17..21].try_into().unwrap());
        bytes = &bytes[21..];
        if n == 0 && size == 0 {
            if checksum != 0 {
                return Err(invalid("invalid LZ4 terminator"));
            }
            return Ok(out);
        }
        if out.len().saturating_add(size) > limit {
            return Err(Error::TooLarge(format!("chunk exceeds {limit} decompressed bytes")));
        }
        if n == 0 || size == 0 || size > (1usize << ((token & 15) as usize + 10)) || n > bytes.len() {
            return Err(invalid("invalid LZ4 lengths"));
        }
        let block = match token & 0xf0 {
            0x10 if n == size => bytes[..n].to_vec(),
            0x20 => lz4_flex::block::decompress(&bytes[..n], size).map_err(|e| invalid(e.to_string()))?,
            _ => return Err(invalid("invalid LZ4 method")),
        };
        if block.len() != size || xxhash_rust::xxh32::xxh32(&block, 0x9747b28c) & 0x0fffffff != checksum {
            return Err(invalid("LZ4 checksum mismatch"));
        }
        out.extend(block);
        bytes = &bytes[n..];
    }
}
/// `r.<x>.<z>.mca` -> region coordinates.
pub fn parse_region_name(path: &Path) -> Option<(i32, i32)> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix("r.")?.strip_suffix(".mca")?;
    let (x, z) = rest.split_once('.')?;
    Some((x.parse().ok()?, z.parse().ok()?))
}
const MAX_SECTORS: usize = 1 << 24;
/// One region handle. All mutations require exclusive access; use RegionStorage across threads.
///
/// Opening follows vanilla `RegionFile.<init>`: a missing, empty or short header reads as zeros;
/// an entry that starts inside the header, has 0 sectors or starts past the end of the file is
/// dropped (reported by [`RegionFile::repairs`]; reading that slot is `Error::Corrupt`); overlapping
/// entries are kept. Repaired entries are written back with the next header update, like vanilla.
pub struct RegionFile {
    file: File,
    path: PathBuf,
    region: Option<(i32, i32)>,
    locations: [u32; 1024],
    /// Header entries dropped at open: slot -> reason.
    dropped: BTreeMap<usize, String>,
    warnings: Vec<String>,
    /// Number of live header entries covering each sector (0 and 1 are the header).
    refs: Vec<u16>,
    file_len: u64,
    writable: bool,
    /// The in-memory location table differs from the disk header (repaired entries).
    header_dirty: bool,
    /// Writes since the last fsync (only with `sync == false`).
    unsynced: bool,
    pub sync: bool,
    pub limits: Limits,
    /// Deflate level for gzip/zlib writes (`None` = default 6, like `java.util.zip.Deflater`).
    pub compression_level: Option<u32>,
}
impl RegionFile {
    /// Open or create (read-write). With `sync`, every write is fsynced (data, then header).
    pub fn open(path: impl AsRef<Path>, sync: bool) -> Result<Self> {
        Self::open_mode(path.as_ref(), sync, true)
    }
    /// Never creates or modifies the file.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_mode(path.as_ref(), false, false)
    }
    fn open_mode(path: &Path, sync: bool, writable: bool) -> Result<Self> {
        let path = path.to_owned();
        if writable && let Some(p) = path.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut file = OpenOptions::new().read(true).write(writable).create(writable).truncate(false).open(&path)?;
        let file_len = file.metadata()?.len();
        let mut header = [0u8; 8192];
        let mut got = 0;
        while got < header.len() {
            match file.read(&mut header[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut warnings = Vec::new();
        if got > 0 && got < header.len() {
            warnings.push(format!("truncated header: {got} bytes"));
        }
        let sectors = (file_len.div_ceil(4096) as usize).min(MAX_SECTORS);
        let mut refs = vec![0u16; sectors.max(2)];
        refs[0] = 1;
        refs[1] = 1;
        let mut locations = [0u32; 1024];
        let mut dropped = BTreeMap::new();
        for (i, loc) in locations.iter_mut().enumerate() {
            let v = u32::from_be_bytes(header[i * 4..i * 4 + 4].try_into().unwrap());
            if v == 0 {
                continue;
            }
            let start = (v >> 8) as usize;
            let count = (v & 255) as usize;
            let reason = if start < 2 {
                Some(format!("sector {start} overlaps with header"))
            } else if count == 0 {
                Some("size has to be > 0".to_string())
            } else if start as u64 * 4096 > file_len {
                Some(format!("sector {start} is out of bounds"))
            } else {
                None
            };
            if let Some(r) = reason {
                warnings.push(format!("invalid sector at index {i}: {r}"));
                dropped.insert(i, r);
                continue;
            }
            if refs.len() < start + count {
                refs.resize(start + count, 0);
            }
            if refs[start..start + count].iter().any(|&r| r > 0) {
                warnings.push(format!("entry at index {i} overlaps another entry"));
            }
            for r in &mut refs[start..start + count] {
                *r = r.saturating_add(1);
            }
            *loc = v;
        }
        Ok(Self {
            file,
            region: parse_region_name(&path),
            path,
            locations,
            header_dirty: !dropped.is_empty(),
            dropped,
            warnings,
            refs,
            file_len,
            writable,
            unsynced: false,
            sync,
            limits: Limits::default(),
            compression_level: None,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Region coordinates parsed from the file name (`r.<x>.<z>.mca`).
    pub fn region(&self) -> Option<(i32, i32)> {
        self.region
    }
    /// Header entries that were dropped at open (slot, reason).
    pub fn repairs(&self) -> Vec<(usize, &str)> {
        self.dropped.iter().map(|(k, v)| (*k, v.as_str())).collect()
    }
    /// Everything vanilla would have logged while opening (truncated header, invalid or
    /// overlapping entries).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    fn index(x: i32, z: i32) -> usize {
        ((x & 31) + (z & 31) * 32) as usize
    }
    /// Chunk coordinates must be absolute and inside this region (they also name `.mcc` files).
    fn check_coords(&self, x: i32, z: i32) -> Result<()> {
        if let Some((rx, rz)) = self.region
            && (x >> 5 != rx || z >> 5 != rz)
        {
            return Err(invalid(format!("chunk ({x},{z}) is not in region r.{rx}.{rz}.mca (absolute chunk coordinates required)")));
        }
        Ok(())
    }
    fn external(&self, x: i32, z: i32) -> PathBuf {
        self.path.with_file_name(format!("c.{x}.{z}.mcc"))
    }
    /// Slots that have a header entry on disk, including entries dropped as invalid (reading
    /// those returns `Error::Corrupt`).
    pub fn occupied_slots(&self) -> Vec<usize> {
        (0..1024).filter(|&i| self.locations[i] != 0 || self.dropped.contains_key(&i)).collect()
    }
    /// vanilla: `RegionFile.hasChunk`.
    pub fn has_chunk(&self, x: i32, z: i32) -> bool {
        self.locations[Self::index(x, z)] != 0
    }
    /// Raw decompressed record. `Ok(None)` only for a slot without a header entry; damaged
    /// records (vanilla logs and treats them as missing) are `Error::Corrupt`.
    pub fn read(&mut self, x: i32, z: i32) -> Result<Option<Vec<u8>>> {
        self.check_coords(x, z)?;
        let index = Self::index(x, z);
        let loc = self.locations[index];
        if loc == 0 {
            if let Some(r) = self.dropped.get(&index) {
                return Err(Error::Corrupt(format!("{} chunk ({x},{z}): header entry invalid: {r}", self.path.display())));
            }
            return Ok(None);
        }
        let corrupt = |s: String| Error::Corrupt(format!("{} chunk ({x},{z}): {s}", self.path.display()));
        let start = (loc >> 8) as u64 * 4096;
        let len = (loc & 255) as usize * 4096;
        let mut buf = vec![0u8; len];
        self.file.seek(SeekFrom::Start(start))?;
        let mut got = 0;
        while got < len {
            match self.file.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        if got < 5 {
            return Err(corrupt(format!("header is truncated: expected {len} but read {got}")));
        }
        let n = i32::from_be_bytes(buf[..4].try_into().unwrap());
        let version = buf[4];
        if n == 0 {
            return Err(corrupt("is allocated, but stream is missing".into()));
        }
        let bytes = if version & 128 != 0 {
            // vanilla warns "Chunk has both internal and external streams" and uses the file
            let ext = self.external(x, z);
            if !ext.is_file() {
                return Err(corrupt(format!("external chunk path {} is not a file", ext.display())));
            }
            bounded(File::open(ext)?, self.limits.max_bytes)?
        } else {
            if n < 0 {
                return Err(corrupt(format!("declared size {n} is negative")));
            }
            let stream = n as usize - 1;
            if stream > got - 5 {
                return Err(corrupt(format!("stream is truncated: expected {stream} but read {}", got - 5)));
            }
            buf.truncate(5 + stream);
            buf.drain(..5);
            buf
        };
        Ok(Some(decompress(version & 127, &bytes, self.limits.max_bytes)?))
    }
    pub fn read_nbt(&mut self, x: i32, z: i32) -> Result<Option<mc_nbt::Compound>> {
        let limits = self.limits;
        self.read(x, z)?.map(|b| decode_nbt_with(&b, &limits, true)).transpose()
    }
    pub fn write_nbt(&mut self, x: i32, z: i32, c: &mc_nbt::Compound, compression: Compression) -> Result<()> {
        self.write(x, z, &encode_nbt(c), compression)
    }
    fn ensure_writable(&self) -> Result<()> {
        if self.writable { Ok(()) } else { Err(invalid("region file opened read-only")) }
    }
    /// First fit, like `RegionBitmap.allocate`; sectors past the end are free.
    fn allocate(&self, count: usize) -> usize {
        let mut i = 2;
        while i < self.refs.len() {
            if self.refs[i] != 0 {
                i += 1;
                continue;
            }
            let run = self.refs[i..].iter().take(count).take_while(|&&r| r == 0).count();
            if run >= count || i + run == self.refs.len() {
                return i;
            }
            i += run;
        }
        self.refs.len()
    }
    fn reserve(&mut self, start: usize, count: usize) {
        if self.refs.len() < start + count {
            self.refs.resize(start + count, 0);
        }
        for r in &mut self.refs[start..start + count] {
            *r = r.saturating_add(1);
        }
    }
    fn release(&mut self, loc: u32) {
        let (s, n) = ((loc >> 8) as usize, (loc & 255) as usize);
        for r in self.refs.iter_mut().skip(s).take(n) {
            *r = r.saturating_sub(1);
        }
    }
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(bytes)?;
        self.file_len = self.file_len.max(offset + bytes.len() as u64);
        Ok(())
    }
    /// Publish slot `index` (and, after repairs or on a short file, the whole header).
    fn write_header(&mut self, index: usize) -> Result<()> {
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
        if self.header_dirty || self.file_len < 8192 {
            let mut header = vec![0u8; 8192];
            if self.file_len > 0 {
                self.file.seek(SeekFrom::Start(0))?;
                let mut got = 0;
                while got < 8192 {
                    match self.file.read(&mut header[got..]) {
                        Ok(0) => break,
                        Ok(n) => got += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            for (i, loc) in self.locations.iter().enumerate() {
                header[i * 4..i * 4 + 4].copy_from_slice(&loc.to_be_bytes());
            }
            header[4096 + index * 4..4096 + index * 4 + 4].copy_from_slice(&timestamp.to_be_bytes());
            self.write_at(0, &header)?;
            self.header_dirty = false;
        } else {
            let loc = self.locations[index];
            self.write_at(index as u64 * 4, &loc.to_be_bytes())?;
            self.write_at(4096 + index as u64 * 4, &timestamp.to_be_bytes())?;
        }
        Ok(())
    }
    pub fn write(&mut self, x: i32, z: i32, bytes: &[u8], compression: Compression) -> Result<()> {
        self.ensure_writable()?;
        self.check_coords(x, z)?;
        let payload = compress(compression, self.compression_level, bytes)?;
        let sectors = (payload.len() + 5).div_ceil(4096);
        let external = sectors >= 256;
        let count = if external { 1 } else { sectors };
        // Copy-on-write: never overwrite sectors reachable through the current header.
        let start = self.allocate(count);
        if start + count > MAX_SECTORS {
            return Err(invalid("region sector offset overflow"));
        }
        if external {
            crate::atomic_write(&self.external(x, z), &payload, self.sync, false)?;
        }
        let mut record = vec![0; count * 4096];
        let n = if external { 1 } else { payload.len() + 1 };
        record[..4].copy_from_slice(&(n as u32).to_be_bytes());
        record[4] = compression as u8 | if external { 128 } else { 0 };
        if !external {
            record[5..5 + payload.len()].copy_from_slice(&payload);
        }
        let index = Self::index(x, z);
        let old = self.locations[index];
        // From here on the new sectors may be referenced by the disk header even if a later step
        // fails, so they stay reserved for the lifetime of this handle in every outcome.
        self.reserve(start, count);
        self.write_at(start as u64 * 4096, &record)?;
        if self.sync {
            self.file.sync_data()?;
        }
        self.locations[index] = ((start as u32) << 8) | count as u32;
        if let Err(e) = self.write_header(index) {
            // keep both the old and the new sectors reserved; the disk header may hold either
            self.locations[index] = old;
            self.header_dirty = true;
            return Err(e);
        }
        if self.sync {
            self.file.sync_all()?;
        } else {
            self.unsynced = true;
        }
        self.dropped.remove(&index);
        if old != 0 {
            self.release(old);
        }
        if !external {
            // vanilla commitOp: Files.deleteIfExists(external path)
            match std::fs::remove_file(self.external(x, z)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    /// Write and clear several chunks of this region with **one data fsync and one header
    /// fsync** (with `sync`) instead of two per chunk. Crash safety is that of [`Self::write`]:
    /// records go to fresh sectors (copy-on-write), the data is synced before the header publishes
    /// the batch, and replaced sectors are released only after the header is durable (never reused
    /// inside the batch), so a crash at any point leaves every chunk at its old or its new record.
    /// `ops[i]` = `(x, z, Some(body))` with a body from [`compress_record`] (written as
    /// `compression`), or `(x, z, None)` to clear. One result per op; a failed header update fails
    /// every op of the batch (their sectors stay reserved, like a failed single write).
    pub fn write_batch(&mut self, ops: &[(i32, i32, Option<&[u8]>)], compression: Compression) -> Vec<Result<()>> {
        let mut results: Vec<Result<()>> = Vec::with_capacity(ops.len());
        if self.ensure_writable().is_err() {
            return ops.iter().map(|_| Err(invalid("region file opened read-only"))).collect();
        }
        // per slot: (op, new location, index into ops of the external-file decision)
        let mut staged: BTreeMap<usize, (usize, u32, bool)> = BTreeMap::new();
        // sectors of records superseded inside the batch (same slot twice): released at the end
        let mut superseded: Vec<u32> = Vec::new();
        let mut staged_ops: Vec<usize> = Vec::new();
        for (i, (x, z, body)) in ops.iter().enumerate() {
            let r = (|| -> Result<Option<(usize, u32, bool)>> {
                self.check_coords(*x, *z)?;
                let index = Self::index(*x, *z);
                let Some(payload) = body else {
                    let known = self.locations[index] != 0 || self.dropped.contains_key(&index) || staged.contains_key(&index);
                    return Ok(known.then_some((index, 0, false)));
                };
                let sectors = (payload.len() + 5).div_ceil(4096);
                let external = sectors >= 256;
                let count = if external { 1 } else { sectors };
                let start = self.allocate(count);
                if start + count > MAX_SECTORS {
                    return Err(invalid("region sector offset overflow"));
                }
                if external {
                    crate::atomic_write(&self.external(*x, *z), payload, self.sync, false)?;
                }
                let mut record = vec![0; count * 4096];
                let n = if external { 1 } else { payload.len() + 1 };
                record[..4].copy_from_slice(&(n as u32).to_be_bytes());
                record[4] = compression as u8 | if external { 128 } else { 0 };
                if !external {
                    record[5..5 + payload.len()].copy_from_slice(payload);
                }
                // reserved for the lifetime of this handle in every outcome (see `write`)
                self.reserve(start, count);
                self.write_at(start as u64 * 4096, &record)?;
                Ok(Some((index, ((start as u32) << 8) | count as u32, external)))
            })();
            match r {
                Ok(Some((index, loc, external))) => {
                    staged_ops.push(i);
                    if let Some((_, prev, _)) = staged.insert(index, (i, loc, external))
                        && prev != 0
                    {
                        superseded.push(prev);
                    }
                    results.push(Ok(()));
                }
                Ok(None) => results.push(Ok(())),
                Err(e) => results.push(Err(e)),
            }
        }
        if staged.is_empty() {
            return results;
        }
        let fail_all = |results: &mut Vec<Result<()>>, staged_ops: &[usize], e: Error| {
            let msg = e.to_string();
            let mut first = Some(e);
            for &op in staged_ops {
                results[op] = Err(first.take().unwrap_or_else(|| invalid(msg.clone())));
            }
        };
        if self.sync
            && let Err(e) = self.file.sync_data()
        {
            fail_all(&mut results, &staged_ops, e.into());
            return results;
        }
        let old: Vec<(usize, u32)> = staged.keys().map(|&i| (i, self.locations[i])).collect();
        for (&index, &(_, loc, _)) in &staged {
            self.locations[index] = loc;
        }
        let indices: Vec<usize> = staged.keys().copied().collect();
        if let Err(e) = self.write_header_slots(&indices) {
            for &(i, l) in &old {
                self.locations[i] = l;
            }
            self.header_dirty = true;
            fail_all(&mut results, &staged_ops, e);
            return results;
        }
        if self.sync {
            if let Err(e) = self.file.sync_all() {
                fail_all(&mut results, &staged_ops, e.into());
                return results;
            }
        } else {
            self.unsynced = true;
        }
        for &(i, l) in &old {
            self.dropped.remove(&i);
            if l != 0 {
                self.release(l);
            }
        }
        for l in superseded {
            self.release(l);
        }
        for (op, _, external) in staged.values() {
            if !*external {
                // vanilla commitOp / clear: Files.deleteIfExists(external path)
                let (x, z, _) = ops[*op];
                match std::fs::remove_file(self.external(x, z)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => results[*op] = Err(e.into()),
                }
            }
        }
        results
    }
    /// Publish several slots (location + timestamp) with one header write.
    fn write_header_slots(&mut self, indices: &[usize]) -> Result<()> {
        match indices {
            [] => Ok(()),
            [one] => self.write_header(*one),
            _ => {
                let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
                let mut header = vec![0u8; 8192];
                if self.file_len > 0 {
                    self.file.seek(SeekFrom::Start(0))?;
                    let mut got = 0;
                    while got < 8192 {
                        match self.file.read(&mut header[got..]) {
                            Ok(0) => break,
                            Ok(n) => got += n,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                for (i, loc) in self.locations.iter().enumerate() {
                    header[i * 4..i * 4 + 4].copy_from_slice(&loc.to_be_bytes());
                }
                for &index in indices {
                    header[4096 + index * 4..4096 + index * 4 + 4].copy_from_slice(&timestamp.to_be_bytes());
                }
                self.write_at(0, &header)?;
                self.header_dirty = false;
                Ok(())
            }
        }
    }
    /// vanilla: `RegionFile.clear`: remove a chunk (header entry, timestamp, `.mcc`).
    pub fn clear(&mut self, x: i32, z: i32) -> Result<()> {
        self.ensure_writable()?;
        self.check_coords(x, z)?;
        let index = Self::index(x, z);
        let old = self.locations[index];
        if old == 0 && !self.dropped.contains_key(&index) {
            return Ok(());
        }
        self.locations[index] = 0;
        if let Err(e) = self.write_header(index) {
            self.locations[index] = old;
            self.header_dirty = true;
            return Err(e);
        }
        if self.sync {
            self.file.sync_all()?;
        } else {
            self.unsynced = true;
        }
        self.dropped.remove(&index);
        match std::fs::remove_file(self.external(x, z)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if old != 0 {
            self.release(old);
        }
        Ok(())
    }
    /// vanilla: `RegionFile.flush` (`force(true)`).
    pub fn flush(&mut self) -> Result<()> {
        if self.writable {
            self.file.sync_all()?;
            self.unsynced = false;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        if !self.writable {
            return Ok(());
        }
        // vanilla: padToFullSector
        let padded = self.file_len.div_ceil(4096) * 4096;
        if padded != self.file_len {
            self.write_at(padded - 1, &[0])?;
        }
        self.file.sync_all()?;
        self.unsynced = false;
        Ok(())
    }
    /// vanilla: `RegionFile.close`: pad to a full sector and fsync.
    pub fn close(mut self) -> Result<()> {
        let r = self.finish();
        self.writable = false; // Drop has nothing left to do
        r
    }
}
impl Drop for RegionFile {
    fn drop(&mut self) {
        if self.writable
            && self.unsynced
            && let Err(e) = self.finish()
        {
            tracing::error!("failed to flush region file {}: {e}", self.path.display());
        }
    }
}
/// Options of a [`RegionStorage`].
#[derive(Clone, Debug)]
pub struct RegionStorageOptions {
    /// fsync every write (`sync-chunk-writes`).
    pub sync: bool,
    /// `region-file-compression` (vanilla default deflate = zlib).
    pub compression: Compression,
    /// Deflate level 0-9 for gzip/zlib (`None` = 6, vanilla's default).
    pub compression_level: Option<u32>,
    /// Open region handles kept (vanilla `RegionFileStorage.MAX_CACHE_SIZE` = 256).
    pub cache_size: usize,
    pub limits: Limits,
}
impl Default for RegionStorageOptions {
    fn default() -> Self {
        Self { sync: true, compression: Compression::Zlib, compression_level: None, cache_size: 256, limits: Limits::default() }
    }
}
/// One operation of [`RegionStorage::write_batch`].
#[derive(Clone, Debug)]
pub struct BatchOp {
    pub x: i32,
    pub z: i32,
    /// Compressed record from [`RegionStorage::prepare`]; `None` clears the chunk.
    pub body: Option<Vec<u8>>,
    /// Write even if the chunk is write-protected (like [`RegionStorage::write_replacing`]).
    pub replacing: bool,
}
struct Cache {
    files: BTreeMap<(i32, i32), (u64, RegionFile)>,
    clock: u64,
    /// Chunks whose stored record could not be read or has another DataVersion.
    protected: BTreeSet<(i32, i32)>,
}
/// Serialized blocking I/O with a per-storage LRU of region handles. Call on a dedicated I/O
/// thread. Evicted handles are closed like vanilla (padded and fsynced); dropping the storage
/// fsyncs handles with unsynced writes. Call [`RegionStorage::flush_all`] for `save-all flush`
/// and [`RegionStorage::close_all`] at shutdown to get errors reported.
///
/// Write protection: when [`RegionStorage::read`] fails for a chunk, or returns a record whose
/// DataVersion is not 5023, later [`RegionStorage::write`]s of that chunk are refused with
/// `Error::Protected`, so a caller that falls back to generating a chunk cannot destroy the
/// stored one. [`RegionStorage::write_replacing`] / [`RegionStorage::clear`] override this.
pub struct RegionStorage {
    directory: PathBuf,
    options: RegionStorageOptions,
    cache: Mutex<Cache>,
}
impl RegionStorage {
    pub fn new(directory: impl Into<PathBuf>, sync: bool) -> Self {
        Self::with_options(directory, RegionStorageOptions { sync, ..Default::default() })
    }
    pub fn with_options(directory: impl Into<PathBuf>, options: RegionStorageOptions) -> Self {
        Self {
            directory: directory.into(),
            options,
            cache: Mutex::new(Cache { files: BTreeMap::new(), clock: 0, protected: BTreeSet::new() }),
        }
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn options(&self) -> &RegionStorageOptions {
        &self.options
    }
    fn region_path(&self, x: i32, z: i32) -> PathBuf {
        self.directory.join(format!("r.{}.{}.mca", x >> 5, z >> 5))
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Cache>> {
        self.cache.lock().map_err(|_| invalid("region cache mutex poisoned"))
    }
    fn with<T>(&self, cache: &mut Cache, x: i32, z: i32, f: impl FnOnce(&mut RegionFile) -> Result<T>) -> Result<T> {
        let key = (x >> 5, z >> 5);
        cache.clock = cache.clock.wrapping_add(1);
        let clock = cache.clock;
        if !cache.files.contains_key(&key) {
            if cache.files.len() >= self.options.cache_size.max(1)
                && let Some(old) = cache.files.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| *k)
                && let Some((_, f)) = cache.files.remove(&old)
            {
                // vanilla: RegionFileStorage.cache -> evicted.close() (errors propagate)
                f.close()?;
            }
            let mut file = RegionFile::open(self.region_path(x, z), self.options.sync)?;
            file.limits = self.options.limits;
            file.compression_level = self.options.compression_level;
            cache.files.insert(key, (clock, file));
        }
        let entry = cache.files.get_mut(&key).ok_or_else(|| invalid("missing cache entry"))?;
        entry.0 = clock;
        f(&mut entry.1)
    }
    /// Read a chunk. `Ok(None)`: no region file or no entry. Errors (including `Corrupt`) mark the
    /// chunk write-protected, as do records whose DataVersion is not 5023.
    pub fn read(&self, x: i32, z: i32) -> Result<Option<mc_nbt::Compound>> {
        let mut cache = self.lock()?;
        if !self.region_path(x, z).exists() && !cache.files.contains_key(&(x >> 5, z >> 5)) {
            return Ok(None);
        }
        let r = self.with(&mut cache, x, z, |r| r.read_nbt(x, z));
        match &r {
            Err(_) => {
                cache.protected.insert((x, z));
            }
            Ok(Some(c)) if version_status(c) != VersionStatus::Current => {
                cache.protected.insert((x, z));
            }
            Ok(_) => {}
        }
        r
    }
    /// Write with the configured compression. Refused for write-protected chunks.
    pub fn write(&self, x: i32, z: i32, c: &mc_nbt::Compound) -> Result<()> {
        let mut cache = self.lock()?;
        if cache.protected.contains(&(x, z)) {
            return Err(Error::Protected(format!(
                "chunk ({x},{z}) in {}: the stored record could not be read or has another DataVersion",
                self.directory.display()
            )));
        }
        let compression = self.options.compression;
        self.with(&mut cache, x, z, |r| r.write_nbt(x, z, c, compression))
    }
    /// Write even if the chunk is write-protected (after an explicit upgrade or repair).
    pub fn write_replacing(&self, x: i32, z: i32, c: &mc_nbt::Compound) -> Result<()> {
        let mut cache = self.lock()?;
        let compression = self.options.compression;
        self.with(&mut cache, x, z, |r| r.write_nbt(x, z, c, compression))?;
        cache.protected.remove(&(x, z));
        Ok(())
    }
    /// vanilla: `RegionFileStorage.write(pos, null)` -> `RegionFile.clear`.
    pub fn clear(&self, x: i32, z: i32) -> Result<()> {
        let mut cache = self.lock()?;
        if !self.region_path(x, z).exists() && !cache.files.contains_key(&(x >> 5, z >> 5)) {
            cache.protected.remove(&(x, z));
            return Ok(());
        }
        self.with(&mut cache, x, z, |r| r.clear(x, z))?;
        cache.protected.remove(&(x, z));
        Ok(())
    }
    /// NBT-encode and compress a chunk record with this storage's settings. Needs no lock: run it
    /// on any thread and hand the result to [`Self::write_batch`].
    pub fn prepare(&self, c: &mc_nbt::Compound) -> Result<Vec<u8>> {
        compress(self.options.compression, self.options.compression_level, &encode_nbt(c))
    }
    /// Write / clear many chunks: grouped per region file and written with
    /// [`RegionFile::write_batch`] (one data and one header fsync per region with `sync`). Same
    /// rules per op as [`Self::write`] / [`Self::write_replacing`] / [`Self::clear`] (write
    /// protection included). One result per op.
    pub fn write_batch(&self, ops: &[BatchOp]) -> Vec<Result<()>> {
        let mut results: Vec<Result<()>> = ops.iter().map(|_| Ok(())).collect();
        let mut cache = match self.lock() {
            Ok(c) => c,
            Err(_) => return ops.iter().map(|_| Err(invalid("region cache mutex poisoned"))).collect(),
        };
        let mut groups: BTreeMap<(i32, i32), Vec<usize>> = BTreeMap::new();
        for (i, op) in ops.iter().enumerate() {
            if op.body.is_some() && !op.replacing && cache.protected.contains(&(op.x, op.z)) {
                results[i] = Err(Error::Protected(format!(
                    "chunk ({},{}) in {}: the stored record could not be read or has another DataVersion",
                    op.x,
                    op.z,
                    self.directory.display()
                )));
                continue;
            }
            if op.body.is_none() && !self.region_path(op.x, op.z).exists() && !cache.files.contains_key(&(op.x >> 5, op.z >> 5)) {
                cache.protected.remove(&(op.x, op.z));
                continue;
            }
            groups.entry((op.x >> 5, op.z >> 5)).or_default().push(i);
        }
        let compression = self.options.compression;
        for idx in groups.values() {
            let (x, z) = (ops[idx[0]].x, ops[idx[0]].z);
            let batch: Vec<(i32, i32, Option<&[u8]>)> = idx.iter().map(|&i| (ops[i].x, ops[i].z, ops[i].body.as_deref())).collect();
            match self.with(&mut cache, x, z, |r| Ok(r.write_batch(&batch, compression))) {
                Ok(rs) => {
                    for (&i, r) in idx.iter().zip(rs) {
                        if r.is_ok() && (ops[i].replacing || ops[i].body.is_none()) {
                            cache.protected.remove(&(ops[i].x, ops[i].z));
                        }
                        results[i] = r;
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    let mut first = Some(e);
                    for &i in idx {
                        results[i] = Err(first.take().unwrap_or_else(|| invalid(msg.clone())));
                    }
                }
            }
        }
        results
    }
    /// Chunks currently write-protected.
    pub fn protected_chunks(&self) -> Vec<(i32, i32)> {
        self.lock().map(|c| c.protected.iter().copied().collect()).unwrap_or_default()
    }
    /// vanilla: `RegionFileStorage.flush` (fsync every open region; `save-all flush`).
    pub fn flush_all(&self) -> Result<()> {
        let mut cache = self.lock()?;
        let mut first = None;
        for (_, f) in cache.files.values_mut() {
            if let Err(e) = f.flush() {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }
    /// vanilla: `RegionFileStorage.close`: pad, fsync and close every open region.
    pub fn close_all(&self) -> Result<()> {
        let mut cache = self.lock()?;
        let mut first = None;
        for (_, (_, f)) in std::mem::take(&mut cache.files) {
            if let Err(e) = f.close() {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-region-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn batch_writes_equal_single_writes() {
        use mc_nbt::{Compound, Tag};
        let chunk = |x: i32, z: i32, n: usize| {
            let mut c = Compound::new();
            c.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
            c.insert("xPos".into(), Tag::Int(x));
            c.insert("zPos".into(), Tag::Int(z));
            c.insert("pad".into(), Tag::ByteArray((0..n).map(|i| (i * 31 % 251) as i8).collect()));
            c
        };
        for sync in [true, false] {
            let d = tmp(&format!("batch-{sync}"));
            let storage = RegionStorage::new(&d, sync);
            // old records (some get replaced by larger ones), one external, then a batch
            for (x, z) in [(0, 0), (1, 0), (2, 0), (40, 3)] {
                storage.write(x, z, &chunk(x, z, 100)).unwrap();
            }
            let big = 1_200_000; // > 255 sectors compressed? random-ish bytes compress poorly
            let mut ops = Vec::new();
            for (x, z, n) in [(0, 0, 20_000), (1, 0, 50), (3, 0, 9000), (40, 3, 10), (33, 1, big)] {
                ops.push(BatchOp { x, z, body: Some(storage.prepare(&chunk(x, z, n)).unwrap()), replacing: false });
            }
            ops.push(BatchOp { x: 2, z: 0, body: None, replacing: false });
            ops.push(BatchOp { x: 5, z: 5, body: None, replacing: false }); // nothing stored
            ops.push(BatchOp { x: 0, z: 0, body: Some(storage.prepare(&chunk(0, 0, 7)).unwrap()), replacing: false }); // twice
            for r in storage.write_batch(&ops) {
                r.unwrap();
            }
            for (x, z, n) in [(0, 0, 7), (1, 0, 50), (3, 0, 9000), (40, 3, 10), (33, 1, big)] {
                assert_eq!(storage.read(x, z).unwrap(), Some(chunk(x, z, n)), "({x},{z})");
            }
            assert_eq!(storage.read(2, 0).unwrap(), None);
            storage.close_all().unwrap();
            // reopened from disk: same answers, no overlapping or dangling entries
            let storage = RegionStorage::new(&d, sync);
            for (x, z, n) in [(0, 0, 7), (1, 0, 50), (3, 0, 9000), (40, 3, 10), (33, 1, big)] {
                assert_eq!(storage.read(x, z).unwrap(), Some(chunk(x, z, n)), "reopened ({x},{z})");
            }
            let r = RegionFile::open_read_only(d.join("r.0.0.mca")).unwrap();
            assert!(r.warnings().is_empty(), "{:?}", r.warnings());
            assert_eq!(r.occupied_slots().len(), 3); // (0,0) (1,0) (3,0); (2,0) cleared
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    #[test]
    fn batch_respects_write_protection() {
        use mc_nbt::{Compound, Tag};
        let d = tmp("batch-protect");
        let storage = RegionStorage::new(&d, false);
        let mut old = Compound::new();
        old.insert("DataVersion".into(), Tag::Int(4000));
        storage.write_replacing(0, 0, &old).unwrap();
        assert!(storage.read(0, 0).unwrap().is_some()); // marks it protected (older version)
        let mut c = Compound::new();
        c.insert("DataVersion".into(), Tag::Int(crate::DATA_VERSION));
        let body = storage.prepare(&c).unwrap();
        let rs = storage.write_batch(&[
            BatchOp { x: 0, z: 0, body: Some(body.clone()), replacing: false },
            BatchOp { x: 1, z: 0, body: Some(body.clone()), replacing: false },
        ]);
        assert!(matches!(rs[0], Err(Error::Protected(_))));
        assert!(rs[1].is_ok());
        let rs = storage.write_batch(&[BatchOp { x: 0, z: 0, body: Some(body), replacing: true }]);
        assert!(rs[0].is_ok());
        assert!(storage.protected_chunks().is_empty());
        assert_eq!(storage.read(0, 0).unwrap(), Some(c));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn codecs() {
        let bytes: Vec<_> = (0..100000).map(|i| (i % 251) as u8).collect();
        for c in [Compression::Gzip, Compression::Zlib, Compression::None, Compression::Lz4] {
            assert_eq!(decompress(c as u8, &compress(c, None, &bytes).unwrap(), crate::MAX_NBT_BYTES).unwrap(), bytes);
        }
        assert!(decompress(127, b"", 10).is_err());
        // vanilla's reader stops at the end of the data: terminator/trailing bytes optional
        let lz = compress(Compression::Lz4, None, &bytes).unwrap();
        assert_eq!(lz4_decode(&lz[..lz.len() - 21], usize::MAX).unwrap(), bytes);
        let mut trailing = lz.clone();
        trailing.extend_from_slice(b"garbage");
        assert_eq!(lz4_decode(&trailing, usize::MAX).unwrap(), bytes);
        assert!(matches!(lz4_decode(&lz, 1000), Err(Error::TooLarge(_))));
        let fast = compress(Compression::Zlib, Some(1), &bytes).unwrap();
        assert_eq!(decompress(2, &fast, usize::MAX).unwrap(), bytes);
    }
    #[test]
    fn regions() {
        let dir = tmp("basic");
        let p = dir.join("r.-1.0.mca");
        {
            let mut r = RegionFile::open(&p, true).unwrap();
            for c in [Compression::Gzip, Compression::Zlib, Compression::None, Compression::Lz4] {
                r.write(-1, 3, b"hello", c).unwrap();
                assert_eq!(r.read(-1, 3).unwrap().unwrap(), b"hello");
            }
            let large = vec![42; 1045000];
            r.write(-1, 3, &large, Compression::None).unwrap();
            assert!(dir.join("c.-1.3.mcc").exists());
            assert_eq!(r.read(-1, 3).unwrap().unwrap(), large);
            r.write(-1, 3, b"back", Compression::Zlib).unwrap();
            assert!(!dir.join("c.-1.3.mcc").exists());
        }
        assert_eq!(RegionFile::open(&p, false).unwrap().read(-1, 3).unwrap().unwrap(), b"back");
        assert_eq!(std::fs::metadata(&p).unwrap().len() % 4096, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// Review M4: `.mcc` names use absolute coordinates; local coordinates of another region
    /// must not alias an external chunk of r.0.0.
    #[test]
    fn coordinates_must_belong_to_the_region() {
        let dir = tmp("coords");
        let big = |t: u8| -> Vec<u8> { (0..1_100_000u32).map(|i| ((i.wrapping_mul(2654435761) >> 11) as u8) ^ t).collect() };
        let mut a = RegionFile::open(dir.join("r.0.0.mca"), false).unwrap();
        let mut b = RegionFile::open(dir.join("r.1.0.mca"), false).unwrap();
        a.write(3, 3, &big(1), Compression::None).unwrap();
        assert!(b.write(3, 3, &big(2), Compression::None).is_err(), "local coordinates refused");
        assert!(b.read(3, 3).is_err());
        b.write(35, 3, &big(2), Compression::None).unwrap();
        assert_eq!(a.read(3, 3).unwrap().unwrap(), big(1));
        assert_eq!(b.read(35, 3).unwrap().unwrap(), big(2));
        assert!(dir.join("c.35.3.mcc").exists() && dir.join("c.3.3.mcc").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    fn sample_region(dir: &Path, n: usize) -> (PathBuf, Vec<Vec<u8>>) {
        let p = dir.join("r.0.0.mca");
        let mut r = RegionFile::open(&p, false).unwrap();
        let mut data = Vec::new();
        for i in 0..n {
            let v: Vec<u8> = (0..5000 + i * 300).map(|j| ((j * 7 + i * 13) % 256) as u8).collect();
            r.write((i % 32) as i32, (i / 32) as i32, &v, Compression::None).unwrap();
            data.push(v);
        }
        r.close().unwrap();
        (p, data)
    }
    /// Review M1: one bad header entry, a truncated tail or a short file must only affect the
    /// entries concerned (vanilla `RegionFile.<init>` per-entry checks).
    #[test]
    fn tolerant_open_like_vanilla() {
        let dir = tmp("tolerant");
        let (p, data) = sample_region(&dir, 40);
        let bytes = std::fs::read(&p).unwrap();
        let readable = |p: &Path| {
            let mut r = RegionFile::open_read_only(p).unwrap();
            (0..40).filter(|&i| r.read((i % 32) as i32, (i / 32) as i32).ok().flatten().as_ref() == Some(&data[i])).count()
        };
        // truncated tail: only the records that lose bytes are unreadable
        let last_start = (0..40).map(|i| u32::from_be_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) >> 8).max().unwrap() as usize;
        std::fs::write(&p, &bytes[..last_start * 4096 + 100]).unwrap();
        assert_eq!(readable(&p), 39);
        {
            let mut r = RegionFile::open(&p, false).unwrap();
            assert!(matches!(r.read(39 % 32, 39 / 32), Err(Error::Corrupt(_))));
            r.write(0, 5, b"new", Compression::None).unwrap();
        }
        // one entry pointing into the header, one with 0 sectors, one past EOF
        let mut b = bytes.clone();
        b[0..4].copy_from_slice(&((1u32 << 8) | 1).to_be_bytes());
        b[4..8].copy_from_slice(&(5u32 << 8).to_be_bytes());
        b[8..12].copy_from_slice(&((100_000u32 << 8) | 1).to_be_bytes());
        std::fs::write(&p, &b).unwrap();
        assert_eq!(readable(&p), 37);
        {
            let mut r = RegionFile::open(&p, false).unwrap();
            assert_eq!(r.repairs().len(), 3);
            assert!(matches!(r.read(0, 0), Err(Error::Corrupt(_))));
            // a write persists the repaired header (vanilla writes the whole header)
            r.write(10, 10, b"x", Compression::None).unwrap();
        }
        let r = RegionFile::open_read_only(&p).unwrap();
        assert!(r.repairs().is_empty(), "repairs were written back");
        assert!(!r.has_chunk(0, 0) && r.has_chunk(10, 10));
        drop(r);
        // 0-byte, 4096-byte and 8191-byte files open (read and write)
        for len in [0usize, 4096, 8191] {
            std::fs::write(&p, &bytes[..len]).unwrap();
            let mut r = RegionFile::open(&p, false).unwrap();
            if len == 8191 {
                // header complete except its last byte: the 40 entries remain, records past EOF dropped
                assert!(r.occupied_slots().len() == 40);
            }
            r.write(7, 7, b"fresh", Compression::Zlib).unwrap();
            r.close().unwrap();
            assert_eq!(RegionFile::open_read_only(&p).unwrap().read(7, 7).unwrap().unwrap(), b"fresh");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn overlapping_entries_never_reused() {
        let dir = tmp("overlap");
        let (p, data) = sample_region(&dir, 4);
        let mut b = std::fs::read(&p).unwrap();
        // slot 1 now aliases slot 0's sectors
        b.copy_within(0..4, 4);
        std::fs::write(&p, &b).unwrap();
        let mut r = RegionFile::open(&p, false).unwrap();
        assert!(!r.warnings().is_empty());
        r.write(1, 0, b"replaced", Compression::None).unwrap();
        // slot 0's sectors are still referenced by slot 0: a new write must not land there
        r.write(5, 5, &vec![9u8; 6000], Compression::None).unwrap();
        assert_eq!(r.read(0, 0).unwrap().unwrap(), data[0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn storage_protection_clear_flush() {
        let dir = tmp("storage");
        let s = RegionStorage::with_options(
            &dir,
            RegionStorageOptions { sync: false, compression: Compression::Lz4, cache_size: 1, ..Default::default() },
        );
        let mut c = mc_nbt::Compound::new();
        c.insert("DataVersion".into(), mc_nbt::Tag::Int(1000));
        s.write(1, 1, &c).unwrap();
        s.write(40, 40, &c).unwrap(); // evicts r.0.0 (closed + fsynced)
        assert!(s.read(1, 1).unwrap().is_some());
        assert!(matches!(s.write(1, 1, &c), Err(Error::Protected(_))), "older DataVersion is protected");
        assert_eq!(s.protected_chunks(), vec![(1, 1)]);
        let mut cur = mc_nbt::Compound::new();
        cur.insert("DataVersion".into(), mc_nbt::Tag::Int(crate::DATA_VERSION));
        s.write_replacing(1, 1, &cur).unwrap();
        s.write(1, 1, &cur).unwrap();
        s.flush_all().unwrap();
        s.clear(1, 1).unwrap();
        assert!(s.read(1, 1).unwrap().is_none());
        s.close_all().unwrap();
        let mut r = RegionFile::open_read_only(dir.join("r.1.1.mca")).unwrap();
        let raw = std::fs::read(dir.join("r.1.1.mca")).unwrap();
        let loc = u32::from_be_bytes(raw[(8 + 8 * 32) * 4..(8 + 8 * 32) * 4 + 4].try_into().unwrap());
        assert_eq!(raw[(loc >> 8) as usize * 4096 + 4], 4, "configured LZ4 compression");
        assert!(r.read_nbt(40, 40).unwrap().is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
