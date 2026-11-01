use std::path::{Path, PathBuf};

/// A read-only tree of data-pack resources, addressed by `data/<namespace>/<path>` relative paths
/// (e.g. `data/minecraft/worldgen/noise_settings/overworld.json`).
pub trait ResourceSource: Send + Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    /// All resource paths under `prefix` (recursive), sorted.
    fn list(&self, prefix: &str) -> Vec<String>;

    fn read_json(&self, path: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.read(path)?).ok()
    }
}

/// Resources from a directory containing `data/` (e.g. `reference/generated` or an extracted jar).
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        DirSource { root: root.into() }
    }
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(base, &p, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

impl ResourceSource for DirSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if path.contains("..") {
            return None;
        }
        std::fs::read(self.root.join(path)).ok()
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.root, &self.root.join(prefix), &mut out);
        out.sort();
        out
    }
}
