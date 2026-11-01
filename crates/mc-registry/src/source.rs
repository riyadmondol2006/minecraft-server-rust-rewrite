use std::path::{Path, PathBuf};

/// A read-only tree of data-pack resources, addressed by `data/<namespace>/<path>` relative paths
/// (e.g. `data/minecraft/worldgen/noise_settings/overworld.json`).
pub trait ResourceSource: Send + Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;
    /// All resource paths under `prefix` (recursive), sorted.
    fn list(&self, prefix: &str) -> Vec<String>;

    /// Resources in increasing pack priority (tags merge this stack).
    fn read_stack(&self, path: &str) -> Vec<Vec<u8>> {
        self.read(path).into_iter().collect()
    }

    fn read_json(&self, path: &str) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.read(path)?).ok()
    }

    /// The vanilla known pack (`KnownPack`) that provides `path`, if it comes from one. Registry
    /// entries from a known pack that the client also has are not sent with data
    /// (`RegistrySynchronization.packRegistry`). Sources of unknown origin return `None`, so
    /// their entries are always sent in full.
    fn known_pack(&self, _path: &str) -> Option<crate::KnownPack> {
        None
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

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 128 || out.len() >= 200_000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_type().map(|t| t.is_symlink()).unwrap_or(true) {
            continue;
        }
        if p.is_dir() {
            walk(base, &p, out, depth + 1);
        } else if let Ok(rel) = p.strip_prefix(base) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

impl ResourceSource for DirSource {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if !safe_path(path) {
            return None;
        }
        let root = self.root.canonicalize().ok()?;
        let path = self.root.join(path).canonicalize().ok()?;
        if !path.starts_with(root) || std::fs::metadata(&path).ok()?.len() > 64 * 1024 * 1024 {
            return None;
        }
        std::fs::read(path).ok()
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        if !safe_path(prefix) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let Ok(root) = self.root.canonicalize() else {
            return out;
        };
        let Ok(dir) = self.root.join(prefix).canonicalize() else {
            return out;
        };
        if !dir.starts_with(&root) {
            return out;
        }
        walk(&root, &dir, &mut out, 0);
        out.sort();
        out
    }
}

fn safe_path(path: &str) -> bool {
    !Path::new(path).is_absolute()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}
