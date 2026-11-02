//! Convert chunks saved by a server (Anvil region files) into the mc-worldgen-diff dump format
//! (tools/java-extractor/README.md) so they can be compared with vanilla kernel dumps.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use mc_nbt::{Compound, List, Tag};

#[derive(Debug, Default, serde::Serialize)]
pub struct DumpSummary {
    pub chunks: usize,
    pub missing: Vec<(i32, i32)>,
    /// Persisted `Status` values found → count.
    pub statuses: std::collections::BTreeMap<String, usize>,
    pub heightmaps_written: Vec<String>,
}

fn palette_names(raw: &Compound) -> Result<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    let Some(Tag::List(List::Compound(sections))) = raw.get("sections") else { bail!("chunk without sections list") };
    for s in sections {
        if let Some(Tag::Compound(b)) = s.get("biomes")
            && let Some(Tag::List(List::String(p))) = b.get("palette")
        {
            for n in p {
                if !names.contains(n) {
                    names.push(n.clone());
                }
            }
        }
    }
    if names.is_empty() {
        bail!("chunk has no biome palette");
    }
    Ok(names)
}

/// Dump chunks `x0..=x1, z0..=z1` from `region_dir` into `out`. Only heightmaps named in
/// `heightmaps` are written (the comparator requires identical heightmap sets on both sides).
pub fn dump(region_dir: &Path, x0: i32, z0: i32, x1: i32, z1: i32, out: &Path, heightmaps: &[String]) -> Result<DumpSummary> {
    if (x1 - x0 + 1) as i64 * (z1 - z0 + 1) as i64 > 4096 {
        bail!("at most 4096 chunks per dump (mc-worldgen-diff limit)");
    }
    std::fs::create_dir_all(out)?;
    let mut sum = DumpSummary { heightmaps_written: heightmaps.to_vec(), ..Default::default() };
    for z in z0..=z1 {
        for x in x0..=x1 {
            let path = region_dir.join(format!("r.{}.{}.mca", x >> 5, z >> 5));
            if !path.exists() {
                sum.missing.push((x, z));
                continue;
            }
            let mut rf = mc_anvil::RegionFile::open_read_only(&path).with_context(|| format!("opening {}", path.display()))?;
            let Some(raw) = rf.read_nbt(x, z).map_err(|e| anyhow!("chunk {x},{z}: {e}"))? else {
                sum.missing.push((x, z));
                continue;
            };
            let status = match raw.get("Status") {
                Some(Tag::String(s)) => s.clone(),
                _ => "?".into(),
            };
            *sum.statuses.entry(status.clone()).or_default() += 1;
            let names = palette_names(&raw)?;
            let data = mc_anvil::ChunkData::from_nbt(raw, -64, 384, &names).map_err(|e| anyhow!("chunk {x},{z}: {e}"))?;
            let chunk = &data.chunk;
            let mut root = Compound::new();
            root.insert("DataVersion".into(), Tag::Int(mc_data::WORLD_VERSION));
            root.insert("Status".into(), Tag::String(status));
            root.insert("xPos".into(), Tag::Int(x));
            root.insert("zPos".into(), Tag::Int(z));
            root.insert("biome_names".into(), Tag::List(List::String(names.clone())));
            let mut sections = Vec::new();
            for (i, s) in chunk.sections.iter().enumerate() {
                let mut c = Compound::new();
                c.insert("Y".into(), Tag::Byte((chunk.min_y.div_euclid(16) + i as i32) as i8));
                c.insert("block_states".into(), Tag::IntArray((0..4096).map(|j| i32::from(s.blocks.get_index(j))).collect()));
                c.insert("biomes".into(), Tag::IntArray((0..64).map(|j| i32::from(s.biomes.get_index(j))).collect()));
                sections.push(c);
            }
            root.insert("sections".into(), Tag::List(List::Compound(sections)));
            let mut maps = Compound::new();
            for hm in &chunk.heightmaps {
                if heightmaps.iter().any(|k| k == hm.kind.key()) {
                    maps.insert(hm.kind.key().into(), Tag::IntArray(hm.heights.iter().map(|&h| i32::from(h) + chunk.min_y).collect()));
                }
            }
            root.insert("heightmaps".into(), Tag::Compound(maps));
            let mut bytes = Vec::new();
            mc_nbt::write_named(&mut bytes, "", &Tag::Compound(root));
            std::fs::write(out.join(format!("c.{x}.{z}.nbt")), bytes)?;
            sum.chunks += 1;
        }
    }
    Ok(sum)
}

/// Remove heightmaps not listed in `keep` from every dump file in `dir` (used on the Java side so
/// both dumps carry the same heightmap set).
pub fn filter_heightmaps(dir: &Path, keep: &[String]) -> Result<usize> {
    let mut n = 0;
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.extension().and_then(|x| x.to_str()) != Some("nbt") {
            continue;
        }
        let bytes = std::fs::read(&p)?;
        let (name, tag, _) = mc_nbt::read_named(&bytes, mc_nbt::ReadLimits { max_depth: 512, max_bytes: 64 << 20 })
            .map_err(|e| anyhow!("{}: {e}", p.display()))?;
        let Tag::Compound(mut root) = tag else { bail!("{}: root is not a compound", p.display()) };
        if let Some(Tag::Compound(maps)) = root.get("heightmaps").cloned() {
            let mut kept = Compound::new();
            for (k, v) in maps.iter() {
                if keep.iter().any(|x| x == k) {
                    kept.insert(k.clone(), v.clone());
                }
            }
            root.insert("heightmaps".into(), Tag::Compound(kept));
        }
        let mut out = Vec::new();
        mc_nbt::write_named(&mut out, &name, &Tag::Compound(root));
        std::fs::write(&p, out)?;
        n += 1;
    }
    Ok(n)
}

/// Heightmap keys present in one dump file.
pub fn heightmap_keys(file: &Path) -> Result<Vec<String>> {
    let bytes = std::fs::read(file)?;
    let (_, tag, _) = mc_nbt::read_named(&bytes, mc_nbt::ReadLimits { max_depth: 512, max_bytes: 64 << 20 })
        .map_err(|e| anyhow!("{}: {e}", file.display()))?;
    let Tag::Compound(root) = tag else { bail!("root is not a compound") };
    Ok(match root.get("heightmaps") {
        Some(Tag::Compound(m)) => m.iter().map(|(k, _)| k.clone()).collect(),
        _ => vec![],
    })
}
