//! World inspection: vanilla seed parsing, `level.dat` summary, structural validation, dimension
//! folders (26.3 layout `dimensions/<ns>/<id>/` and legacy `region/`, `DIM-1/`, `DIM1/`).

use std::io::Read;
use std::path::{Path, PathBuf};

use mc_nbt::{Compound, CompoundExt, ReadLimits, Tag};
use serde::Serialize;

/// 26.3 world data version.
pub const DATA_VERSION: i32 = 5023;
pub const VERSION_NAME: &str = "26.3";

/// Java `String.trim()`: strips chars <= U+0020 from both ends.
// Seed parsing has exactly one implementation (vanilla `WorldOptions.parseSeed`), in mc-anvil.
pub use mc_anvil::seed::{java_parse_long, java_string_hash, parse_seed};

pub fn read_nbt_file(p: &Path, max: u64) -> anyhow::Result<Compound> {
    let raw = std::fs::read(p)?;
    let data = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..]).take(max + 1).read_to_end(&mut out)?;
        anyhow::ensure!((out.len() as u64) <= max, "decompressed NBT larger than {max} bytes");
        out
    } else {
        raw
    };
    let (_, tag, _) = mc_nbt::read_named(&data, ReadLimits { max_depth: 512, max_bytes: max as usize })?;
    match tag {
        Tag::Compound(c) => Ok(c),
        _ => anyhow::bail!("root tag is not a compound"),
    }
}

pub fn write_nbt_file_gz(p: &Path, root: &Compound) -> anyhow::Result<()> {
    use std::io::Write;
    let mut raw = Vec::new();
    mc_nbt::write_named(&mut raw, "", &Tag::Compound(root.clone()));
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&raw)?;
    crate::fsutil::write_atomic(p, &gz.finish()?)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct LevelSummary {
    pub level_name: Option<String>,
    pub data_version: Option<i32>,
    pub version_name: Option<String>,
    pub snapshot: Option<bool>,
    pub hardcore: Option<bool>,
    pub difficulty: Option<String>,
    pub game_type: Option<i32>,
    pub last_played: Option<i64>,
    pub seed: Option<String>,
    pub enabled_datapacks: Vec<String>,
    pub disabled_datapacks: Vec<String>,
    pub was_modded: Option<bool>,
    pub brands: Vec<String>,
}

fn string_list(c: &Compound, k: &str) -> Vec<String> {
    match c.get(k) {
        Some(Tag::List(l)) => l.iter().filter_map(|t| t.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

pub fn summarize_level(world: &Path) -> anyhow::Result<LevelSummary> {
    let root = read_nbt_file(&world.join("level.dat"), 64 << 20)?;
    let data = root.get_compound("Data").ok_or_else(|| anyhow::anyhow!("level.dat has no Data compound"))?;
    let mut s = LevelSummary {
        level_name: data.get_str("LevelName").map(str::to_string),
        data_version: data.get_i32("DataVersion"),
        last_played: data.get_i64("LastPlayed"),
        game_type: data.get_i32("GameType"),
        was_modded: data.get_bool("WasModded"),
        brands: string_list(data, "ServerBrands"),
        ..Default::default()
    };
    if let Some(v) = data.get_compound("Version") {
        s.version_name = v.get_str("Name").map(str::to_string);
        s.snapshot = v.get_bool("Snapshot");
    }
    // 26.x: difficulty_settings{difficulty:"easy", hardcore}; older: Difficulty byte + hardcore.
    if let Some(d) = data.get_compound("difficulty_settings") {
        s.difficulty = d.get_str("difficulty").map(str::to_string);
        s.hardcore = d.get_bool("hardcore");
    } else {
        s.difficulty = data.get_i32("Difficulty").and_then(|i| crate::props_schema::DIFFICULTIES.get(i as usize)).map(|x| x.to_string());
        s.hardcore = data.get_bool("hardcore");
    }
    if let Some(dp) = data.get_compound("DataPacks") {
        s.enabled_datapacks = string_list(dp, "Enabled");
        s.disabled_datapacks = string_list(dp, "Disabled");
    }
    // Seed: legacy Data.WorldGenSettings.seed, 26.x data/minecraft/world_gen_settings.dat.
    let seed = data.get_compound("WorldGenSettings").and_then(|w| w.get_i64("seed")).or_else(|| {
        let wgs = read_nbt_file(&world.join("data/minecraft/world_gen_settings.dat"), 16 << 20).ok()?;
        let d = wgs.get_compound("data").unwrap_or(&wgs);
        d.get_i64("seed").or_else(|| d.get_compound("WorldGenSettings").and_then(|w| w.get_i64("seed")))
    });
    s.seed = seed.map(|v| v.to_string());
    Ok(s)
}

#[derive(Clone, Debug, Serialize)]
pub struct Dimension {
    pub id: String,
    pub path: String,
    pub layout: &'static str,
    pub region_files: usize,
    pub bytes: u64,
}

/// Folders holding per-dimension data, relative to the world dir.
pub fn dimensions(world: &Path) -> Vec<Dimension> {
    let mut out = Vec::new();
    let dims = world.join("dimensions");
    if let Ok(nss) = std::fs::read_dir(&dims) {
        for ns in nss.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            if let Ok(ids) = std::fs::read_dir(ns.path()) {
                for id in ids.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
                    let p = id.path();
                    out.push(Dimension {
                        id: format!("{}:{}", ns.file_name().to_string_lossy(), id.file_name().to_string_lossy()),
                        path: format!("dimensions/{}/{}", ns.file_name().to_string_lossy(), id.file_name().to_string_lossy()),
                        layout: "26.x",
                        region_files: count_mca(&p.join("region")),
                        bytes: crate::fsutil::dir_size(&p),
                    });
                }
            }
        }
    }
    for (id, rel) in [("minecraft:overworld", ""), ("minecraft:the_nether", "DIM-1"), ("minecraft:the_end", "DIM1")] {
        let p = world.join(rel);
        if p.join("region").is_dir() {
            out.push(Dimension {
                id: id.into(),
                path: rel.into(),
                layout: "legacy",
                region_files: count_mca(&p.join("region")),
                bytes: if rel.is_empty() {
                    ["region", "entities", "poi"].iter().map(|d| crate::fsutil::dir_size(&p.join(d))).sum()
                } else {
                    crate::fsutil::dir_size(&p)
                },
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Paths to delete to reset one dimension (it regenerates on next start).
pub fn dimension_reset_paths(world: &Path, id: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some((ns, name)) = id.split_once(':')
        && crate::fsutil::normalize(ns).is_ok_and(|p| p.len() == 1)
        && crate::fsutil::normalize(name).is_ok_and(|p| p.len() == 1)
    {
        let p = world.join("dimensions").join(ns).join(name);
        if p.is_dir() {
            v.push(p);
        }
    }
    match id {
        "minecraft:overworld" => {
            for d in ["region", "entities", "poi"] {
                if world.join(d).is_dir() {
                    v.push(world.join(d));
                }
            }
        }
        "minecraft:the_nether" if world.join("DIM-1").is_dir() => v.push(world.join("DIM-1")),
        "minecraft:the_end" if world.join("DIM1").is_dir() => v.push(world.join("DIM1")),
        _ => {}
    }
    v
}

fn count_mca(p: &Path) -> usize {
    std::fs::read_dir(p).map(|it| it.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".mca")).count()).unwrap_or(0)
}

/// Which server will load the world (their compatibility rules differ).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerKind {
    /// The official server: vanilla DataFixerUpper upgrades any older world on start.
    Java,
    /// mcrs: mc-datafix upgrades records of DataVersion 2852+ (1.18+), but only in the 26.1+
    /// folder layout (mcrs has no FileFixerUpper, see `mc_server::game::world::check_layout`).
    Mcrs,
}

/// First DataVersion of the 26.1 folder layout (vanilla FileFixerUpper fixes at 4772).
pub const LAYOUT_26_1: i32 = 4772;
/// Oldest record mc-datafix can upgrade (late 1.18 development; 1.18 release = 2860).
pub const DATAFIX_MIN: i32 = 2852;
/// Pre-26.1 folders at the world root (mcrs refuses to start on any of them).
pub const LEGACY_DIRS: [&str; 6] = ["region", "DIM-1", "DIM1", "playerdata", "entities", "poi"];

/// Region-file record statistics of one deep scan (read-only; nothing is repaired).
#[derive(Clone, Debug, Serialize, Default)]
pub struct DeepScan {
    pub region_files: usize,
    pub records: usize,
    pub current: usize,
    /// Older than 26.3 but upgradable by mc-datafix (>= 2852).
    pub older: usize,
    /// Older than 2852 (pre-1.18): only the official server can upgrade them.
    pub too_old: usize,
    pub newer: usize,
    pub missing_version: usize,
    /// Damaged records/headers (unreadable chunk data, invalid header entries).
    pub corrupt: usize,
    pub oldest_version: Option<i32>,
    /// Up to 200 problem descriptions.
    pub issues: Vec<String>,
    pub issue_count: usize,
}

impl DeepScan {
    fn issue(&mut self, s: String) {
        self.issue_count += 1;
        if self.issues.len() < 200 {
            self.issues.push(s);
        }
    }
}

fn region_coords(p: &Path) -> Option<(i32, i32)> {
    let stem = p.file_stem()?.to_str()?;
    let mut it = stem.split('.');
    if it.next()? != "r" {
        return None;
    }
    let (x, z) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    it.next().is_none().then_some((x, z))
}

/// Read every record of every region file (`region/`, `entities/`, `poi/` of all dimensions)
/// read-only and classify it by DataVersion; damage is reported, never fixed.
pub fn deep_scan(world: &Path) -> DeepScan {
    let mut s = DeepScan::default();
    for e in walkdir::WalkDir::new(world).follow_links(false).max_depth(8).into_iter().filter_map(Result::ok) {
        if !e.file_type().is_file() || e.path().extension().and_then(|x| x.to_str()) != Some("mca") {
            continue;
        }
        let p = e.path();
        let rel = p.strip_prefix(world).unwrap_or(p).display().to_string();
        s.region_files += 1;
        let Some((rx, rz)) = region_coords(p) else {
            s.issue(format!("{rel}: not a region file name (r.<x>.<z>.mca)"));
            continue;
        };
        let mut r = match mc_anvil::RegionFile::open_read_only(p) {
            Ok(r) => r,
            Err(e) => {
                s.corrupt += 1;
                s.issue(format!("{rel}: {e}"));
                continue;
            }
        };
        for w in r.warnings().to_vec() {
            s.corrupt += 1;
            s.issue(format!("{rel}: {w}"));
        }
        for slot in r.occupied_slots() {
            let (x, z) = (rx.wrapping_mul(32).wrapping_add((slot % 32) as i32), rz.wrapping_mul(32).wrapping_add((slot / 32) as i32));
            match r.read_nbt(x, z) {
                Ok(Some(c)) => {
                    s.records += 1;
                    match mc_anvil::data_version(&c) {
                        Some(DATA_VERSION) => s.current += 1,
                        Some(v) if v > DATA_VERSION => {
                            s.newer += 1;
                            s.issue(format!("{rel} chunk ({x},{z}): DataVersion {v} is newer than {DATA_VERSION}"));
                        }
                        Some(v) => {
                            if v < DATAFIX_MIN {
                                s.too_old += 1
                            } else {
                                s.older += 1
                            }
                            s.oldest_version = Some(s.oldest_version.map_or(v, |o| o.min(v)));
                        }
                        None => {
                            s.missing_version += 1;
                            s.issue(format!("{rel} chunk ({x},{z}): no DataVersion"));
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    s.corrupt += 1;
                    s.issue(format!("{rel} chunk ({x},{z}): {e}"));
                }
            }
        }
    }
    s
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Validation {
    pub ok: bool,
    pub level: Option<LevelSummary>,
    /// "same", "older", "newer", "unknown"
    pub compatibility: String,
    /// Server the verdict is for.
    pub server: Option<ServerKind>,
    /// "26.x" (dimensions/), "legacy" (region/, DIM-1/, playerdata/ ...), "mixed", "empty".
    pub layout: String,
    /// What happens on the next start (upgrade path), or why it cannot load.
    pub upgrade: Option<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub region_files_checked: usize,
    pub region_files_bad: Vec<String>,
    pub dimensions: Vec<Dimension>,
    /// Honest note about what was not checked.
    pub deep_validation: String,
    /// Record-level scan (`deep=true`), else `None`.
    pub deep: Option<DeepScan>,
    /// Damaged data found (headers or records); nothing was repaired.
    pub corrupted: bool,
}

/// Header-level sanity check of one region file. Returns a problem description.
pub fn check_region_file(p: &Path) -> Option<String> {
    let len = match std::fs::metadata(p) {
        Ok(m) => m.len(),
        Err(e) => return Some(e.to_string()),
    };
    if len == 0 {
        return None; // vanilla may leave empty region files
    }
    if len < 8192 {
        return Some(format!("{len} bytes: shorter than the 8 KiB header"));
    }
    let mut header = vec![0u8; 4096];
    if let Err(e) = std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut header)) {
        return Some(e.to_string());
    }
    let sectors = len.div_ceil(4096);
    let mut bad = 0;
    for i in 0..1024 {
        let e = &header[i * 4..i * 4 + 4];
        let offset = u32::from_be_bytes([0, e[0], e[1], e[2]]) as u64;
        let count = e[3] as u64;
        if offset == 0 && count == 0 {
            continue;
        }
        if offset < 2 || count == 0 || offset + count > sectors {
            bad += 1;
        }
    }
    (bad > 0).then(|| format!("{bad} chunk entries point outside the file"))
}

pub fn legacy_dirs(world: &Path) -> Vec<&'static str> {
    LEGACY_DIRS.into_iter().filter(|d| world.join(d).is_dir()).collect()
}

/// Structural validation for `server`. With `deep`, every region record is read (read-only).
pub fn validate_world(world: &Path, server: ServerKind, deep: bool) -> Validation {
    let mut v = Validation { compatibility: "unknown".into(), server: Some(server), layout: "empty".into(), ..Default::default() };
    if !world.join("level.dat").is_file() {
        v.errors.push("level.dat not found".into());
        return v;
    }
    let legacy = legacy_dirs(world);
    let modern = world.join("dimensions").is_dir() || world.join("players").is_dir();
    v.layout = match (legacy.is_empty(), modern) {
        (true, true) => "26.x",
        (false, false) => "legacy",
        (false, true) => "mixed",
        (true, false) => "empty",
    }
    .into();
    let dv = match summarize_level(world) {
        Ok(s) => {
            if s.was_modded == Some(true) {
                v.warnings.push("world was opened by a modded server".into());
            }
            let dv = s.data_version;
            v.level = Some(s);
            dv
        }
        Err(e) => {
            v.errors.push(format!("level.dat unreadable: {e}"));
            None
        }
    };
    match dv {
        Some(d) if d == DATA_VERSION => v.compatibility = "same".into(),
        Some(d) if d < DATA_VERSION => v.compatibility = "older".into(),
        Some(_) => v.compatibility = "newer".into(),
        None => {}
    }
    for e in walkdir::WalkDir::new(world).follow_links(false).max_depth(8).into_iter().filter_map(Result::ok) {
        if e.file_type().is_symlink() {
            v.errors.push(format!("symlink in world: {}", e.path().strip_prefix(world).unwrap_or(e.path()).display()));
        }
        if e.file_type().is_file() && e.file_name().to_string_lossy().ends_with(".mca") {
            v.region_files_checked += 1;
            if let Some(problem) = check_region_file(e.path()) {
                v.region_files_bad.push(format!("{}: {problem}", e.path().strip_prefix(world).unwrap_or(e.path()).display()));
            }
        }
    }
    if !v.region_files_bad.is_empty() {
        v.corrupted = true;
        v.warnings
            .push(format!("{} region files have damaged headers (see region_files_bad); nothing was repaired", v.region_files_bad.len()));
    }
    if deep {
        let s = deep_scan(world);
        v.deep_validation = format!(
            "read {} records in {} region files: {} at {DATA_VERSION}, {} older, {} newer, {} damaged",
            s.records,
            s.region_files,
            s.current,
            s.older + s.too_old,
            s.newer,
            s.corrupt
        );
        if s.corrupt > 0 {
            v.corrupted = true;
            v.warnings.push(format!(
                "{} damaged chunk records/header entries (listed below). Nothing was repaired: the official server would treat them as missing and regenerate those chunks; mcrs refuses to load or overwrite them",
                s.corrupt
            ));
        }
        if s.newer > 0 {
            v.errors.push(format!("{} chunk records are newer than {VERSION_NAME} (DataVersion > {DATA_VERSION})", s.newer));
        }
        v.deep = Some(s);
    } else {
        v.deep_validation = "not run (deep=true reads every chunk record)".into();
    }
    let too_old_records = v.deep.as_ref().map_or(0, |s| s.too_old);
    let fix_hint = "Open it once with the official 26.3 server (for example a Java instance in this panel) started with --forceUpgrade, which converts the folder layout and upgrades every chunk, then import that copy";
    match (server, dv) {
        (_, Some(d)) if d > DATA_VERSION => {
            v.errors.push(format!(
                "world DataVersion {d} is newer than {DATA_VERSION} ({VERSION_NAME}); it cannot be loaded (downgrades are not supported)"
            ));
        }
        (ServerKind::Java, Some(d)) if d < DATA_VERSION => {
            v.upgrade = Some(format!(
                "the official server upgrades this world from DataVersion {d} with vanilla DataFixerUpper on start (chunks are upgraded as they load; --forceUpgrade upgrades all at once). Keep a backup: the upgrade cannot be undone"
            ));
            v.warnings.push(v.upgrade.clone().unwrap_or_default());
        }
        (ServerKind::Java, None) => {
            v.warnings.push(
                "level.dat has no DataVersion (a world from before 1.9); the official server will try to upgrade it — keep a backup".into(),
            );
        }
        (ServerKind::Mcrs, None) => {
            v.errors.push(format!("level.dat has no DataVersion (a world from before 1.9): mcrs cannot load it. {fix_hint}."));
        }
        (ServerKind::Mcrs, Some(d)) => {
            if !legacy.is_empty() || d < LAYOUT_26_1 {
                let what = if d < DATAFIX_MIN {
                    format!("DataVersion {d} is from before 1.18 (mcrs upgrades records from 1.18 / DataVersion {DATAFIX_MIN} on)")
                } else {
                    format!("DataVersion {d} is from before 26.1")
                };
                let folders = if legacy.is_empty() {
                    String::new()
                } else {
                    format!(" and it uses the pre-26.1 folder layout ({})", legacy.join(", "))
                };
                v.errors.push(format!(
                    "mcrs cannot load this world: {what}{folders}. mcrs does not implement vanilla's world-layout conversion (FileFixerUpper) and refuses to start on it rather than create a fresh world next to it. {fix_hint}."
                ));
                v.upgrade = Some("needs conversion by the official 26.3 server first".into());
            } else if d < DATA_VERSION {
                v.upgrade = Some(format!(
                    "mcrs upgrades this world from DataVersion {d} with mc-datafix (a port of vanilla DataFixerUpper): level.dat on start, chunks as they load. Keep a backup: the upgrade cannot be undone"
                ));
                v.warnings.push(v.upgrade.clone().unwrap_or_default());
            }
            if too_old_records > 0 && v.errors.is_empty() {
                v.errors.push(format!(
                    "{too_old_records} chunk records are older than 1.18 (DataVersion < {DATAFIX_MIN}); mcrs cannot upgrade them and would refuse those chunks. {fix_hint}."
                ));
            }
        }
        _ => {}
    }
    v.dimensions = dimensions(world);
    v.ok = v.errors.is_empty();
    v
}

/// Find the world root (folder containing level.dat) in an extracted archive: the root itself
/// or exactly one level down.
pub fn find_world_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("level.dat").is_file() {
        return Some(dir.to_path_buf());
    }
    let mut found = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if e.file_type().ok()?.is_dir() && e.path().join("level.dat").is_file() {
            if found.is_some() {
                return None; // ambiguous: several worlds
            }
            found = Some(e.path());
        }
    }
    found
}

/// Set enabled/disabled data packs in level.dat (server must be stopped).
pub fn set_datapack_enabled(world: &Path, pack_id: &str, enable: bool) -> anyhow::Result<()> {
    let p = world.join("level.dat");
    let mut root = read_nbt_file(&p, 64 << 20)?;
    let data = root.get_mut("Data").and_then(Tag::as_compound_mut).ok_or_else(|| anyhow::anyhow!("no Data"))?;
    let dp = data.entry("DataPacks".to_string()).or_insert_with(|| Tag::Compound(Compound::new()));
    let dp = dp.as_compound_mut().ok_or_else(|| anyhow::anyhow!("DataPacks is not a compound"))?;
    let mut enabled = string_list(dp, "Enabled");
    let mut disabled = string_list(dp, "Disabled");
    enabled.retain(|x| x != pack_id);
    disabled.retain(|x| x != pack_id);
    if enable {
        enabled.push(pack_id.to_string())
    } else {
        disabled.push(pack_id.to_string())
    }
    dp.insert("Enabled".into(), Tag::List(mc_nbt::List::String(enabled)));
    dp.insert("Disabled".into(), Tag::List(mc_nbt::List::String(disabled)));
    // Keep the previous file like vanilla does.
    let _ = std::fs::copy(&p, world.join("level.dat_old"));
    write_nbt_file_gz(&p, &root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_match_vanilla() {
        assert_eq!(parse_seed(""), None);
        assert_eq!(parse_seed("   "), None);
        assert_eq!(parse_seed("12345"), Some(12345));
        assert_eq!(parse_seed(" -42 "), Some(-42));
        assert_eq!(parse_seed("+7"), Some(7));
        assert_eq!(parse_seed("9223372036854775807"), Some(i64::MAX));
        assert_eq!(parse_seed("-9223372036854775808"), Some(i64::MIN));
        // Overflow falls back to hashCode like Java.
        assert_eq!(parse_seed("9223372036854775808"), Some(java_string_hash("9223372036854775808") as i64));
        // Expected values computed with Java String.hashCode semantics (31*h + utf16 unit).
        assert_eq!(java_string_hash("hello"), 99162322);
        assert_eq!(parse_seed("hello"), Some(99162322));
        assert_eq!(parse_seed("minecraft"), Some(695073197));
        assert_eq!(parse_seed("Glacier"), Some(1772835215));
        // Non-ASCII decimal digits are digits for Long.parseLong.
        assert_eq!(parse_seed("\u{0661}\u{0662}"), Some(12));
        // Surrogate pairs hash per UTF-16 unit.
        assert_eq!(java_string_hash("😀"), 0xD83D * 31 + 0xDE00);
        assert_eq!(parse_seed("-"), Some(java_string_hash("-") as i64));
    }

    #[test]
    fn region_header_check() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("r.0.0.mca");
        let mut data = vec![0u8; 8192 + 4096];
        data[0..4].copy_from_slice(&[0, 0, 2, 1]);
        std::fs::write(&p, &data).unwrap();
        assert_eq!(check_region_file(&p), None);
        data[4..8].copy_from_slice(&[0, 0, 9, 1]);
        std::fs::write(&p, &data).unwrap();
        assert!(check_region_file(&p).is_some());
        std::fs::write(&p, [1u8; 100]).unwrap();
        assert!(check_region_file(&p).is_some());
    }

    #[test]
    fn level_dat_roundtrip_and_datapacks() {
        let d = tempfile::tempdir().unwrap();
        let mut data = Compound::new();
        data.insert("DataVersion".into(), Tag::Int(DATA_VERSION));
        data.insert("LevelName".into(), Tag::String("w".into()));
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        write_nbt_file_gz(&d.path().join("level.dat"), &root).unwrap();
        let v = validate_world(d.path(), ServerKind::Java, true);
        assert!(v.ok, "{v:?}");
        assert_eq!(v.compatibility, "same");
        set_datapack_enabled(d.path(), "file/x.zip", true).unwrap();
        assert_eq!(summarize_level(d.path()).unwrap().enabled_datapacks, ["file/x.zip"]);
        set_datapack_enabled(d.path(), "file/x.zip", false).unwrap();
        let s = summarize_level(d.path()).unwrap();
        assert!(s.enabled_datapacks.is_empty());
        assert_eq!(s.disabled_datapacks, ["file/x.zip"]);
    }

    fn level(dir: &Path, dv: i32) {
        let mut data = Compound::new();
        data.insert("DataVersion".into(), Tag::Int(dv));
        let mut root = Compound::new();
        root.insert("Data".into(), Tag::Compound(data));
        write_nbt_file_gz(&dir.join("level.dat"), &root).unwrap();
    }

    #[test]
    fn compatibility_depends_on_the_server() {
        // 1.21.11 world in the pre-26.1 layout: Java upgrades it, mcrs refuses with a fix hint
        let d = tempfile::tempdir().unwrap();
        level(d.path(), 4671);
        std::fs::create_dir_all(d.path().join("region")).unwrap();
        let j = validate_world(d.path(), ServerKind::Java, false);
        assert!(j.ok && j.compatibility == "older" && j.layout == "legacy", "{j:?}");
        let m = validate_world(d.path(), ServerKind::Mcrs, false);
        assert!(!m.ok);
        assert!(m.errors[0].contains("mcrs cannot load this world") && m.errors[0].contains("--forceUpgrade"), "{m:?}");
        // pre-1.18 data
        level(d.path(), 2730);
        let m = validate_world(d.path(), ServerKind::Mcrs, false);
        assert!(m.errors[0].contains("before 1.18"), "{m:?}");
        // a 26.2 world in the 26.x layout: both upgrade it
        let d = tempfile::tempdir().unwrap();
        level(d.path(), 4790);
        std::fs::create_dir_all(d.path().join("dimensions/minecraft/overworld/region")).unwrap();
        let m = validate_world(d.path(), ServerKind::Mcrs, false);
        assert!(m.ok && m.upgrade.as_deref().unwrap_or("").contains("mc-datafix"), "{m:?}");
        // newer: refused by both
        level(d.path(), DATA_VERSION + 1);
        assert!(!validate_world(d.path(), ServerKind::Java, false).ok);
        assert!(!validate_world(d.path(), ServerKind::Mcrs, false).ok);
    }

    #[test]
    fn deep_scan_reports_damage_without_repairing() {
        let d = tempfile::tempdir().unwrap();
        level(d.path(), DATA_VERSION);
        let reg = d.path().join("dimensions/minecraft/overworld/region");
        std::fs::create_dir_all(&reg).unwrap();
        let p = reg.join("r.0.0.mca");
        let mut r = mc_anvil::RegionFile::open(&p, false).unwrap();
        for x in 0..2 {
            let mut c = Compound::new();
            c.insert("DataVersion".into(), Tag::Int(if x == 0 { DATA_VERSION } else { 3000 }));
            r.write_nbt(x, 0, &c, mc_anvil::Compression::Zlib).unwrap();
        }
        drop(r);
        let ok = validate_world(d.path(), ServerKind::Mcrs, true);
        let s = ok.deep.as_ref().unwrap();
        assert_eq!((s.records, s.current, s.older, s.corrupt), (2, 1, 1, 0), "{ok:?}");
        assert!(!ok.corrupted);
        // point chunk (1,0) past the end of the file
        let mut data = std::fs::read(&p).unwrap();
        data[4..8].copy_from_slice(&[0x7f, 0, 0, 1]);
        std::fs::write(&p, &data).unwrap();
        let v = validate_world(d.path(), ServerKind::Mcrs, true);
        assert!(v.corrupted && v.deep.as_ref().unwrap().corrupt >= 1, "{v:?}");
        assert_eq!(std::fs::read(&p).unwrap(), data, "never repaired");
    }
}
