//! Command storage (vanilla `CommandStorage`: `/data … storage <id>`, loot `storage` providers),
//! saved per namespace in `data/minecraft/command_storage_<namespace>.dat` as
//! `{contents: {<path>: {...}}}`.
//!
//! OWNERSHIP: agent C.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mc_nbt::{Compound, Tag};
use parking_lot::Mutex;

#[derive(Default)]
struct State {
    /// namespace → path → data
    by_ns: BTreeMap<String, BTreeMap<String, Compound>>,
    dirty: std::collections::BTreeSet<String>,
    dir: Option<PathBuf>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn split(id: &str) -> (String, String) {
    let q = mc_registry::qualified(id);
    let (ns, path) = q.split_once(':').unwrap_or(("minecraft", &q));
    (ns.to_owned(), path.to_owned())
}

/// vanilla `CommandStorage.get(id)` (empty compound if absent)
pub fn get(id: &str) -> Option<Compound> {
    let (ns, path) = split(id);
    let g = STATE.lock();
    Some(g.as_ref().and_then(|s| s.by_ns.get(&ns)).and_then(|m| m.get(&path)).cloned().unwrap_or_default())
}

/// vanilla `CommandStorage.set(id, tag)` (an empty tag removes the entry)
pub fn set(id: &str, data: Compound) {
    let (ns, path) = split(id);
    let mut g = STATE.lock();
    let st = g.get_or_insert_with(State::default);
    let m = st.by_ns.entry(ns.clone()).or_default();
    if data.is_empty() {
        m.remove(&path);
    } else {
        m.insert(path, data);
    }
    st.dirty.insert(ns);
}

/// All storage ids (for suggestions).
pub fn keys() -> Vec<String> {
    let g = STATE.lock();
    g.as_ref().map(|s| s.by_ns.iter().flat_map(|(ns, m)| m.keys().map(move |p| format!("{ns}:{p}"))).collect()).unwrap_or_default()
}

pub fn load(world: &Path) {
    let dir = world.join("data").join("minecraft");
    let mut st = State { dir: Some(dir.clone()), ..Default::default() };
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(ns) = name.strip_prefix("command_storage_").and_then(|n| n.strip_suffix(".dat")) else { continue };
            match mc_anvil::read_gzip_nbt(e.path()) {
                Ok(c) => {
                    let contents =
                        c.get("data").and_then(|d| d.as_compound()).and_then(|d| d.get("contents")).and_then(|c| c.as_compound());
                    let mut m = BTreeMap::new();
                    for (k, v) in contents.into_iter().flatten() {
                        if let Tag::Compound(v) = v {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                    st.by_ns.insert(ns.to_owned(), m);
                }
                Err(err) => tracing::error!("could not read {}: {err} (file kept)", e.path().display()),
            }
        }
    }
    *STATE.lock() = Some(st);
}

pub fn save(sync: bool) {
    let mut g = STATE.lock();
    let Some(st) = g.as_mut() else { return };
    let Some(dir) = st.dir.clone() else { return };
    let dirty: Vec<String> = std::mem::take(&mut st.dirty).into_iter().collect();
    for ns in dirty {
        let mut contents = Compound::new();
        if let Some(m) = st.by_ns.get(&ns) {
            for (k, v) in m {
                contents.insert(k.clone(), Tag::Compound(v.clone()));
            }
        }
        let mut data = Compound::new();
        data.insert("contents".into(), Tag::Compound(contents));
        let mut root = Compound::new();
        root.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
        root.insert("data".into(), Tag::Compound(data));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join(format!("command_storage_{ns}.dat"));
        if let Err(e) = mc_anvil::write_gzip_nbt(&f, &root, sync, true) {
            tracing::error!("could not save {}: {e}", f.display());
            st.dirty.insert(ns);
        }
    }
}
