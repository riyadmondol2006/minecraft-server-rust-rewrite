//! User-data differential harness: cargo run -p mc-anvil --example roundtrip -- WORLD
use mc_anvil::*;
use mc_nbt::{Compound, List, Tag};
use mc_registry::{DataRegistries, DirSource};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};
fn semantic(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Compound(a), Tag::Compound(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|w| semantic(v, w)))
        }
        (Tag::List(a), Tag::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(v, w)| semantic(&v, &w))
        }
        _ => a == b,
    }
}
fn compare(original: &Compound, out: &Compound) {
    // Palettes may reorder/compact; empty list types and explicit false light flag normalize.
    let mut a = original.clone();
    let mut b = out.clone();
    for c in [&mut a, &mut b] {
        c.shift_remove("sections");
        if c.get("isLightOn") == Some(&Tag::Byte(0)) {
            c.shift_remove("isLightOn");
        }
        for key in ["block_entities", "block_ticks", "fluid_ticks"] {
            if let Some(Tag::List(v)) = c.get(key)
                && v.is_empty()
            {
                c.insert(key.into(), Tag::List(List::Empty));
            }
        }
    }
    assert!(
        semantic(&Tag::Compound(a), &Tag::Compound(b)),
        "non-section fields changed"
    );
    let sections = |c: &Compound| match c.get("sections") {
        Some(Tag::List(List::Compound(v))) => v.clone(),
        _ => vec![],
    };
    let a = sections(original);
    let b = sections(out);
    assert_eq!(a.len(), b.len());
    for s in a {
        let target = b.iter().find(|b| b.get("Y") == s.get("Y")).unwrap();
        let mut x = s.clone();
        let mut y = target.clone();
        for key in ["block_states", "biomes"] {
            x.shift_remove(key);
            y.shift_remove(key);
        }
        assert!(
            semantic(&Tag::Compound(x), &Tag::Compound(y)),
            "extra section data changed"
        );
    }
}
fn walk(p: &Path, files: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(p).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            walk(&p, files)
        } else if p.extension().is_some_and(|e| e == "mca") {
            files.push(p)
        }
    }
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let world = PathBuf::from(std::env::args().nth(1).expect("WORLD path"));
    let _lock = SessionLock::acquire(&world)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let db = DataRegistries::load(&DirSource::new(root.join("reference/generated")))?;
    let biomes: Vec<_> = db.registries["minecraft:worldgen/biome"]
        .keys()
        .cloned()
        .collect();
    let level = LevelData::read(&world)?;
    level.write(&world, true)?;
    assert!(semantic(
        &Tag::Compound(level.root.clone()),
        &Tag::Compound(LevelData::read(&world)?.root)
    ));
    let mut files = vec![];
    walk(&world, &mut files);
    let start = Instant::now();
    let mut count = 0;
    let mut converted = 0;
    let mut bytes = 0;
    let mut reads = std::time::Duration::ZERO;
    let mut writes = reads;
    for p in files {
        let is_terrain = p
            .parent()
            .unwrap()
            .file_name()
            .is_some_and(|v| v == "region");
        let nether = p
            .components()
            .any(|v| v.as_os_str() == "DIM-1" || v.as_os_str() == "the_nether");
        let end = p
            .components()
            .any(|v| v.as_os_str() == "DIM1" || v.as_os_str() == "the_end");
        let (min_y, height) = if nether || end { (0, 256) } else { (-64, 384) };
        let name = p.file_stem().unwrap().to_str().unwrap();
        let parts: Vec<_> = name.split('.').collect();
        let rx = parts[1].parse::<i32>()?;
        let rz = parts[2].parse::<i32>()?;
        let mut r = RegionFile::open(&p, true)?;
        let slots = r.occupied_slots();
        println!("{}: {} records", p.display(), slots.len());
        for i in slots {
            let x = rx * 32 + (i % 32) as i32;
            let z = rz * 32 + (i / 32) as i32;
            let t = Instant::now();
            let raw = r.read_nbt(x, z)?.unwrap();
            reads += t.elapsed();
            check_version(&raw)?;
            let out = if is_terrain {
                converted += 1;
                let c = ChunkData::from_nbt(raw.clone(), min_y, height, &biomes)?;
                let out = c.to_nbt(&biomes)?;
                let back = ChunkData::from_nbt(out.clone(), min_y, height, &biomes)?;
                for (a, b) in c.chunk.sections.iter().zip(&back.chunk.sections) {
                    assert_eq!(a.blocks.to_values(), b.blocks.to_values());
                    assert_eq!(a.biomes.to_values(), b.biomes.to_values());
                }
                compare(&raw, &out);
                out
            } else {
                raw.clone()
            };
            bytes += encode_nbt(&out).len();
            let t = Instant::now();
            r.write_nbt(x, z, &out, Compression::Zlib)?;
            writes += t.elapsed();
            assert!(semantic(
                &Tag::Compound(out),
                &Tag::Compound(r.read_nbt(x, z)?.unwrap())
            ));
            count += 1;
        }
    }
    let report = validate_world(&world);
    assert!(report.is_valid(), "{report:?}");
    println!(
        "{count} records, {converted} typed chunk conversions, {bytes} raw bytes, total {:?}, read {:?}, write+fsync {:?}; validation {report:?}",
        start.elapsed(),
        reads,
        writes
    );
    Ok(())
}
