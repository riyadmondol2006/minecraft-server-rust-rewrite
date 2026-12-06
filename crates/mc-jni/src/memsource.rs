//! An in-memory `ResourceSource` filled from a blob the Java side builds by encoding the live
//! server registries (noise settings, density functions, noises, biomes, carvers, material
//! rules/conditions, dimension types, tags) back to their data-pack JSON form.

use std::collections::BTreeMap;

use mc_registry::ResourceSource;

/// Upper bounds for a blob (untrusted input crossing the FFI boundary).
pub const MAX_BLOB: usize = 512 * 1024 * 1024;
pub const MAX_ENTRY: usize = 64 * 1024 * 1024;
pub const MAX_PATH: usize = 1024;
pub const MAX_ENTRIES: usize = 1 << 20;

#[derive(Default, Debug)]
pub struct MemSource {
    files: BTreeMap<String, Vec<u8>>,
}

impl MemSource {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: impl Into<String>, data: Vec<u8>) {
        self.files.insert(path.into(), data);
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Parse `[u32 LE path length][path UTF-8][u32 LE data length][data]...`.
    pub fn from_blob(blob: &[u8]) -> Result<MemSource, String> {
        if blob.len() > MAX_BLOB {
            return Err(format!("resource blob too large ({} bytes)", blob.len()));
        }
        let mut src = MemSource::new();
        let mut i = 0usize;
        let read_u32 = |i: &mut usize| -> Result<usize, String> {
            let end = i.checked_add(4).filter(|&e| e <= blob.len()).ok_or("truncated resource blob")?;
            let v = u32::from_le_bytes([blob[*i], blob[*i + 1], blob[*i + 2], blob[*i + 3]]) as usize;
            *i = end;
            Ok(v)
        };
        while i < blob.len() {
            if src.files.len() >= MAX_ENTRIES {
                return Err("too many resources in blob".into());
            }
            let plen = read_u32(&mut i)?;
            if plen == 0 || plen > MAX_PATH {
                return Err(format!("bad resource path length {plen}"));
            }
            let pend = i.checked_add(plen).filter(|&e| e <= blob.len()).ok_or("truncated resource path")?;
            let path = std::str::from_utf8(&blob[i..pend]).map_err(|_| "resource path is not UTF-8")?.to_owned();
            i = pend;
            let dlen = read_u32(&mut i)?;
            if dlen > MAX_ENTRY {
                return Err(format!("resource {path} too large ({dlen} bytes)"));
            }
            let dend = i.checked_add(dlen).filter(|&e| e <= blob.len()).ok_or("truncated resource data")?;
            src.files.insert(path, blob[i..dend].to_vec());
            i = dend;
        }
        Ok(src)
    }

    /// Inverse of [`Self::from_blob`] (tests and tooling).
    pub fn to_blob(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (p, d) in &self.files {
            out.extend_from_slice(&(p.len() as u32).to_le_bytes());
            out.extend_from_slice(p.as_bytes());
            out.extend_from_slice(&(d.len() as u32).to_le_bytes());
            out.extend_from_slice(d);
        }
        out
    }
}

impl ResourceSource for MemSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }

    fn list(&self, prefix: &str) -> Vec<String> {
        self.files.range(prefix.to_owned()..).take_while(|(k, _)| k.starts_with(prefix)).map(|(k, _)| k.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_round_trip_and_listing() {
        let mut s = MemSource::new();
        s.insert("data/minecraft/worldgen/noise/a.json", b"{}".to_vec());
        s.insert("data/minecraft/worldgen/noise/b.json", b"[1]".to_vec());
        s.insert("data/minecraft/tags/block/x.json", Vec::new());
        let t = MemSource::from_blob(&s.to_blob()).unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t.read("data/minecraft/worldgen/noise/b.json").unwrap(), b"[1]");
        assert_eq!(t.list("data/minecraft/worldgen/noise/").len(), 2);
        assert!(t.read("data/minecraft/worldgen/noise/c.json").is_none());
    }

    #[test]
    fn truncated_or_hostile_blobs_are_rejected() {
        let mut s = MemSource::new();
        s.insert("data/a.json", b"0123456789".to_vec());
        let b = s.to_blob();
        for cut in 1..b.len() {
            assert!(MemSource::from_blob(&b[..cut]).is_err(), "cut {cut}");
        }
        // huge declared length
        let mut h = Vec::new();
        h.extend_from_slice(&4u32.to_le_bytes());
        h.extend_from_slice(b"a/b0");
        h.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(MemSource::from_blob(&h).is_err());
        // zero-length path
        assert!(MemSource::from_blob(&0u32.to_le_bytes()).is_err());
    }
}
