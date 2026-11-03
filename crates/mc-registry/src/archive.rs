use crate::ResourceSource;
use std::{
    collections::BTreeMap,
    io::{self, Cursor, Read},
    path::Path,
};
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 768 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
/// Entries that inflate more than this ratio (above 1 MiB) are treated as zip bombs; real
/// JSON/NBT data packs stay far below it (deflate's own maximum is ~1032:1).
const MAX_RATIO: u64 = 400;
fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}
/// In-memory ZIP resources. Supports both the official bundler and ordinary pack ZIPs.
///
/// Limits are enforced on the bytes actually decompressed (declared sizes in the archive are
/// untrusted): 256 MiB per entry, 768 MiB in total, 200,000 entries, and a 400:1 ratio cap.
pub struct JarSource {
    files: BTreeMap<String, Vec<u8>>,
    /// True for the official server jar (contains `data/minecraft/...` resources and a
    /// `version.json`), false for ordinary data-pack ZIPs.
    is_vanilla: bool,
}
/// The bundled server jar named by `META-INF/versions.list` (`<sha256>\t<id>\t<path>`), only
/// present in the official bundler.
fn bundled_jar<R: Read + io::Seek>(zip: &mut zip::ZipArchive<R>) -> io::Result<Option<String>> {
    let Ok(f) = zip.by_name("META-INF/versions.list") else { return Ok(None) };
    let mut list = String::new();
    f.take(64 * 1024).read_to_string(&mut list)?;
    let Some(path) = list.lines().next().and_then(|l| l.split('\t').nth(2)) else { return Ok(None) };
    let name = format!("META-INF/versions/{}", path.trim());
    Ok((name.ends_with(".jar") && zip.by_name(&name).is_ok()).then_some(name))
}
/// Read one entry, counting the bytes actually inflated against `budget` (streaming, so a bomb
/// is stopped after at most one chunk past a limit).
fn read_entry(name: &str, compressed: u64, mut f: impl Read, budget: &mut u64) -> io::Result<Vec<u8>> {
    let cap = MAX_ENTRY.min(*budget);
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; 1 << 20];
    loop {
        let k = match f.read(&mut chunk) {
            Ok(0) => break,
            Ok(k) => k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        bytes.extend_from_slice(&chunk[..k]);
        let n = bytes.len() as u64;
        if n > cap {
            return Err(invalid(if cap == MAX_ENTRY {
                format!("ZIP entry {name} exceeds {MAX_ENTRY} bytes")
            } else {
                format!("archive exceeds {MAX_TOTAL} decompressed bytes")
            }));
        }
        if n > 1024 * 1024 && n / compressed.max(1) > MAX_RATIO {
            return Err(invalid(format!("ZIP entry {name} inflates over {n} bytes from {compressed} (zip bomb?)")));
        }
    }
    *budget -= bytes.len() as u64;
    Ok(bytes)
}
fn read_zip_entry<R: Read>(f: zip::read::ZipFile<'_, R>, budget: &mut u64) -> io::Result<Vec<u8>> {
    let (name, compressed) = (f.name().map_err(invalid)?.into_owned(), f.compressed_size());
    read_entry(&name, compressed, f, budget)
}
impl JarSource {
    /// Open the official bundler (its nested server jar is used), the inner server jar, or a
    /// data-pack ZIP. Only the bundler's `META-INF/versions.list` triggers the nested-jar swap.
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let f = std::fs::File::open(path)?;
        let mut zip = zip::ZipArchive::new(f).map_err(invalid)?;
        if let Some(name) = bundled_jar(&mut zip)? {
            let mut budget = MAX_TOTAL;
            let bytes = read_zip_entry(zip.by_name(&name).map_err(invalid)?, &mut budget)?;
            Self::load(zip::ZipArchive::new(Cursor::new(bytes)).map_err(invalid)?)
        } else {
            Self::load(zip)
        }
    }
    fn load<R: Read + io::Seek>(mut zip: zip::ZipArchive<R>) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut budget = MAX_TOTAL;
        let zip_has_version_json = zip.file_names().any(|n| n.is_ok_and(|n| n == "version.json"));
        if zip.len() > MAX_ENTRIES {
            return Err(invalid("too many ZIP entries"));
        }
        for i in 0..zip.len() {
            let f = zip.by_index(i).map_err(invalid)?;
            let name = f.name().map_err(invalid)?.into_owned();
            if f.is_dir()
                || !(name.starts_with("data/") || name.contains("/data/") || name == "pack.mcmeta" || name.ends_with("/pack.mcmeta"))
            {
                continue;
            }
            let bytes = read_zip_entry(f, &mut budget)?;
            files.insert(name, bytes);
        }
        Ok(Self { files, is_vanilla: zip_has_version_json })
    }
}
impl ResourceSource for JarSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        self.files.keys().filter(|p| p.starts_with(prefix)).cloned().collect()
    }
    /// A server jar / bundler is the vanilla `minecraft:core` pack.
    fn known_pack(&self, path: &str) -> Option<crate::KnownPack> {
        (self.is_vanilla && self.files.contains_key(path)).then_some(crate::CORE_PACK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("mcrs-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    /// Patch the declared uncompressed size of matching entries to 0 (local + central headers).
    fn lie_about_sizes(b: &mut [u8], needle: &str) {
        let mut i = 0;
        while i + 46 < b.len() {
            if b[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] {
                let n = u16::from_le_bytes([b[i + 28], b[i + 29]]) as usize;
                if String::from_utf8_lossy(&b[i + 46..i + 46 + n]).contains(needle) {
                    b[i + 24..i + 28].copy_from_slice(&0u32.to_le_bytes());
                }
                i += 46;
            } else if b[i..i + 4] == [0x50, 0x4b, 0x03, 0x04] {
                let n = u16::from_le_bytes([b[i + 26], b[i + 27]]) as usize;
                if String::from_utf8_lossy(&b[i + 30..i + 30 + n]).contains(needle) {
                    b[i + 22..i + 26].copy_from_slice(&0u32.to_le_bytes());
                }
                i += 30;
            } else {
                i += 1;
            }
        }
    }
    /// Review M5: limits apply to the bytes actually inflated, not to declared sizes.
    #[test]
    fn zip_bomb_with_lying_sizes_is_rejected() {
        let d = tmp("bomb");
        let p = d.join("bomb.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("pack.mcmeta", opt).unwrap();
        z.write_all(br#"{"pack":{"description":"x","min_format":121,"max_format":121}}"#).unwrap();
        z.start_file("data/minecraft/tags/item/bomb.json", opt).unwrap();
        let chunk = vec![0u8; 1 << 20];
        for _ in 0..64 {
            z.write_all(&chunk).unwrap();
        }
        z.finish().unwrap();
        let mut b = std::fs::read(&p).unwrap();
        lie_about_sizes(&mut b, "bomb");
        std::fs::write(&p, &b).unwrap();
        let e = JarSource::new(&p).err().expect("refused");
        // zip >= 9 stops at the declared size itself; older versions reach our ratio check
        let m = e.to_string();
        assert!(m.contains("zip bomb") || m.contains("larger than its declared uncompressed size"), "{m}");
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn total_budget_counts_inflated_bytes() {
        let mut budget = 10;
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        w.start_file("a", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(&[1u8; 20]).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(w.finish().unwrap().into_inner())).unwrap();
        assert!(read_zip_entry(z.by_index(0).unwrap(), &mut budget).is_err());
        let mut budget = 30;
        assert_eq!(read_zip_entry(z.by_index(0).unwrap(), &mut budget).unwrap().len(), 20);
        assert_eq!(budget, 10);
        // the ratio cap stops a stream early
        let mut budget = MAX_TOTAL;
        let e = read_entry("x", 1000, std::io::repeat(0).take(64 << 20), &mut budget).unwrap_err();
        assert!(e.to_string().contains("zip bomb"));
        assert_eq!(budget, MAX_TOTAL);
    }
    /// Review m6: only the bundler (META-INF/versions.list) swaps in a nested jar.
    #[test]
    fn nested_jar_in_a_data_pack_is_ignored() {
        let d = tmp("nested");
        let inner = {
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            z.start_file("data/minecraft/tags/item/x.json", zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(br#"{"values":["minecraft:dirt"]}"#).unwrap();
            z.finish().unwrap().into_inner()
        };
        let p = d.join("pack.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        z.start_file("pack.mcmeta", opt).unwrap();
        z.write_all(br#"{"pack":{"description":"x","min_format":121,"max_format":121}}"#).unwrap();
        z.start_file("data/minecraft/tags/item/x.json", opt).unwrap();
        z.write_all(br#"{"values":["minecraft:stone"]}"#).unwrap();
        z.start_file("META-INF/versions/lib.jar", opt).unwrap();
        z.write_all(&inner).unwrap();
        z.finish().unwrap();
        let s = JarSource::new(&p).unwrap();
        assert!(s.read("pack.mcmeta").is_some());
        assert_eq!(s.read("data/minecraft/tags/item/x.json").unwrap(), br#"{"values":["minecraft:stone"]}"#);
        // with a versions.list it is a bundler
        let p2 = d.join("bundler.jar");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p2).unwrap());
        z.start_file("META-INF/versions.list", opt).unwrap();
        z.write_all(b"00\t26.3\t26.3/server-26.3.jar").unwrap();
        z.start_file("META-INF/versions/26.3/server-26.3.jar", opt).unwrap();
        z.write_all(&inner).unwrap();
        z.finish().unwrap();
        let s = JarSource::new(&p2).unwrap();
        assert_eq!(s.read("data/minecraft/tags/item/x.json").unwrap(), br#"{"values":["minecraft:dirt"]}"#);
        std::fs::remove_dir_all(d).unwrap();
    }
}
