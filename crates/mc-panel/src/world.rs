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
fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// BMP code points where a Unicode `Nd` run of ten digits starts (Character.digit(c, 10)).
const ND_ZEROS: &[u32] = &[
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66, 0x0DE6,
    0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40,
    0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
];

fn java_digit(unit: u16) -> Option<i64> {
    let u = unit as u32;
    ND_ZEROS.iter().find(|&&z| u >= z && u < z + 10).map(|&z| (u - z) as i64)
}

/// `Long.parseLong(s)` (radix 10), operating on UTF-16 code units like Java.
pub fn java_parse_long(s: &str) -> Option<i64> {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.is_empty() {
        return None;
    }
    let (neg, start) = match units[0] {
        0x2D => (true, 1),
        0x2B => (false, 1),
        _ => (false, 0),
    };
    if start == units.len() {
        return None;
    }
    // Accumulate negatively like Java to cover Long.MIN_VALUE.
    let mut acc: i64 = 0;
    for &u in &units[start..] {
        let d = java_digit(u)?;
        acc = acc.checked_mul(10)?.checked_sub(d)?;
    }
    if neg { Some(acc) } else { acc.checked_neg() }
}

/// `String.hashCode()` over UTF-16 code units.
pub fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16().fold(0i32, |h, u| h.wrapping_mul(31).wrapping_add(u as i32))
}

/// vanilla: WorldOptions.parseSeed — empty → None (random), number → itself, text → hashCode.
pub fn parse_seed(s: &str) -> Option<i64> {
    let t = java_trim(s);
    if t.is_empty() {
        return None;
    }
    Some(java_parse_long(t).unwrap_or_else(|| java_string_hash(t) as i64))
}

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
    let seed = data
        .get_compound("WorldGenSettings")
        .and_then(|w| w.get_i64("seed"))
        .or_else(|| {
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
        && crate::fsutil::normalize(ns).is_ok_and(|p| p.len() == 1) && crate::fsutil::normalize(name).is_ok_and(|p| p.len() == 1) {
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
    std::fs::read_dir(p)
        .map(|it| it.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".mca")).count())
        .unwrap_or(0)
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Validation {
    pub ok: bool,
    pub level: Option<LevelSummary>,
    /// "same", "older", "newer", "unknown"
    pub compatibility: String,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub region_files_checked: usize,
    pub region_files_bad: Vec<String>,
    pub dimensions: Vec<Dimension>,
    /// Honest note about what was not checked.
    pub deep_validation: String,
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

pub fn validate_world(world: &Path) -> Validation {
    let mut v = Validation {
        compatibility: "unknown".into(),
        deep_validation: "pending: chunk-level validation needs mc-anvil validate_world (not available yet); only level.dat and region headers were checked".into(),
        ..Default::default()
    };
    if !world.join("level.dat").is_file() {
        v.errors.push("level.dat not found".into());
        return v;
    }
    match summarize_level(world) {
        Ok(s) => {
            match s.data_version {
                Some(dv) if dv == DATA_VERSION => v.compatibility = "same".into(),
                Some(dv) if dv < DATA_VERSION => {
                    v.compatibility = "older".into();
                    v.warnings.push(format!(
                        "world DataVersion {dv} is older than {DATA_VERSION} ({VERSION_NAME}); the server will upgrade it on start — keep a backup"
                    ));
                }
                Some(dv) => {
                    v.compatibility = "newer".into();
                    v.errors.push(format!("world DataVersion {dv} is newer than {DATA_VERSION} ({VERSION_NAME}); it cannot be loaded"));
                }
                None => v.warnings.push("level.dat has no DataVersion (pre-1.9 world?)".into()),
            }
            if s.was_modded == Some(true) {
                v.warnings.push("world was opened by a modded server".into());
            }
            v.level = Some(s);
        }
        Err(e) => v.errors.push(format!("level.dat unreadable: {e}")),
    }
    for e in walkdir::WalkDir::new(world).follow_links(false).max_depth(6).into_iter().filter_map(Result::ok) {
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
        v.warnings.push(format!("{} region files look corrupted", v.region_files_bad.len()));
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
    if enable { enabled.push(pack_id.to_string()) } else { disabled.push(pack_id.to_string()) }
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
        let v = validate_world(d.path());
        assert!(v.ok, "{v:?}");
        assert_eq!(v.compatibility, "same");
        set_datapack_enabled(d.path(), "file/x.zip", true).unwrap();
        assert_eq!(summarize_level(d.path()).unwrap().enabled_datapacks, ["file/x.zip"]);
        set_datapack_enabled(d.path(), "file/x.zip", false).unwrap();
        let s = summarize_level(d.path()).unwrap();
        assert!(s.enabled_datapacks.is_empty());
        assert_eq!(s.disabled_datapacks, ["file/x.zip"]);
    }
}
