use crate::ResourceSource;
use std::{
    collections::BTreeMap,
    io::{self, Cursor, Read},
    path::Path,
};
const MAX_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_TOTAL: u64 = 768 * 1024 * 1024;
fn invalid(e: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}
/// In-memory ZIP resources. Supports both the official bundler and ordinary pack ZIPs.
pub struct JarSource {
    files: BTreeMap<String, Vec<u8>>,
    /// True for the official server jar (contains `data/minecraft/...` resources and a
    /// `version.json`), false for ordinary data-pack ZIPs.
    is_vanilla: bool,
}
impl JarSource {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let f = std::fs::File::open(path)?;
        let mut zip = zip::ZipArchive::new(f).map_err(invalid)?;
        let nested = (0..zip.len()).find_map(|i| {
            let f = zip.by_index(i).ok()?;
            (f.name().starts_with("META-INF/versions/") && f.name().ends_with(".jar"))
                .then(|| f.name().to_owned())
        });
        if let Some(name) = nested {
            let mut bytes = Vec::new();
            let f = zip.by_name(&name).map_err(invalid)?;
            if f.size() > MAX_ENTRY {
                return Err(invalid("nested jar too large"));
            }
            f.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
            Self::load(zip::ZipArchive::new(Cursor::new(bytes)).map_err(invalid)?)
        } else {
            Self::load(zip)
        }
    }
    fn load<R: Read + std::io::Seek>(mut zip: zip::ZipArchive<R>) -> io::Result<Self> {
        let mut files = BTreeMap::new();
        let mut total = 0;
        let zip_has_version_json = zip.file_names().any(|n| n == "version.json");
        if zip.len() > 200_000 {
            return Err(invalid("too many ZIP entries"));
        }
        for i in 0..zip.len() {
            let f = zip.by_index(i).map_err(invalid)?;
            let name = f.name().to_owned();
            if f.is_dir()
                || !(name.starts_with("data/")
                    || name.contains("/data/")
                    || name == "pack.mcmeta"
                    || name.ends_with("/pack.mcmeta"))
            {
                continue;
            }
            total += f.size();
            if f.size() > MAX_ENTRY || total > MAX_TOTAL {
                return Err(invalid("pack exceeds resource limits"));
            }
            let mut bytes = Vec::new();
            f.take(MAX_ENTRY + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_ENTRY {
                return Err(invalid("ZIP entry exceeds limit"));
            }
            files.insert(name, bytes);
        }
        let is_vanilla = zip_has_version_json;
        Ok(Self { files, is_vanilla })
    }
}
impl ResourceSource for JarSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.get(path).cloned()
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        self.files
            .keys()
            .filter(|p| p.starts_with(prefix))
            .cloned()
            .collect()
    }
    /// A server jar / bundler is the vanilla `minecraft:core` pack.
    fn known_pack(&self, path: &str) -> Option<crate::KnownPack> {
        (self.is_vanilla && self.files.contains_key(path)).then_some(crate::CORE_PACK)
    }
}
